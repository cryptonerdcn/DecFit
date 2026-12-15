//! Microsoft CPU ONNX Runtime from the complete DecFit package.
use super::RuntimeInfo;
use crate::diagnostics::{self, Fault};
use crate::safe_fs::PackageInput;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

const PROFILE: &str = "runtimes/onnx";
const MANIFEST: &[u8] = include_bytes!("../../assets/onnx/runtime-manifest.json");

#[derive(Deserialize)]
struct Identity {
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Target {
    library: PathBuf,
    files: BTreeMap<String, Identity>,
    #[serde(default)]
    minimum_glibc: Option<String>,
    #[serde(default)]
    minimum_macos: Option<String>,
    #[serde(default)]
    minimum_windows: Option<String>,
}

#[derive(Deserialize)]
struct Distribution {
    schema_version: u32,
    version: String,
    source: String,
    source_revision: String,
    c_api: u32,
    targets: BTreeMap<String, Target>,
}

fn distribution() -> Result<&'static Distribution> {
    static FIXED: LazyLock<Result<Distribution, String>> = LazyLock::new(|| {
        (|| -> Result<Distribution> {
            let fixed: Distribution = serde_json::from_slice(MANIFEST)?;
            ensure!(
                fixed.schema_version == 1 && fixed.c_api == ort::MINOR_VERSION,
                "bundled ONNX manifest does not match this Rust C API"
            );
            ensure!(
                fixed.source_revision.len() == 40
                    && fixed.source_revision.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid bundled ONNX source revision"
            );
            for target in fixed.targets.values() {
                ensure!(
                    target
                        .files
                        .contains_key(target.library.to_str().context("invalid library path")?)
                        && target.library.parent() == Some(Path::new("lib")),
                    "ONNX manifest has no fixed library"
                );
                for (name, identity) in &target.files {
                    let path = Path::new(name);
                    ensure!(
                        identity.size > 0 && super::safe_archive_path(path)? == path,
                        "invalid fixed ONNX package file"
                    );
                    crate::security_policy::check_digest(&identity.sha256)?;
                }
            }
            Ok(fixed)
        })()
        .map_err(|error| format!("{error:#}"))
    });
    FIXED
        .as_ref()
        .map_err(|error| anyhow::anyhow!(error.clone()))
}

fn host_target() -> Result<&'static Target> {
    let host = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    distribution()?
        .targets
        .get(&host)
        .with_context(|| format!("no fixed ONNX CPU runtime for {host}"))
}

fn require_preload_telemetry_opt_out(value: Option<&OsStr>) -> Result<()> {
    if value != Some(OsStr::new("1")) {
        return Err(diagnostics::error(
            Fault::RuntimeIncompatible,
            "ONNX Runtime requires the managed pre-load telemetry opt-out",
        ));
    }
    Ok(())
}

fn package_directory(executable: &Path) -> Result<PathBuf> {
    Ok(executable
        .parent()
        .context("CLI has no directory")?
        .join(PROFILE))
}

fn verify_profile(root: &Path, target: &Target) -> Result<Vec<PackageInput>> {
    let mut files = Vec::with_capacity(target.files.len());
    for (name, identity) in &target.files {
        let path = root.join(name);
        let input = crate::safe_fs::open_package_input(&path).map_err(|error| {
            let fault = if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                Fault::RuntimeMissing
            } else {
                Fault::RuntimeIntegrity
            };
            error
                .context(format!(
                    "bundled ONNX file {name}; use the complete DecFit package"
                ))
                .context(fault)
        })?;
        if input.file.metadata()?.len() != identity.size
            || crate::integrity::reader_sha256(&input.file)? != identity.sha256
        {
            return Err(diagnostics::error(
                Fault::RuntimeIntegrity,
                format!("bundled ONNX file {name} differs from this CLI's fixed identity"),
            ));
        }
        files.push(input);
    }
    // Native dependencies may be searched next to the main library.
    for entry in fs::read_dir(root.join("lib"))? {
        let entry = entry?;
        let name = format!("lib/{}", entry.file_name().to_string_lossy());
        if !target.files.contains_key(&name) {
            return Err(diagnostics::error(
                Fault::RuntimeIntegrity,
                format!("unexpected file in the bundled ONNX library directory: {name}"),
            ));
        }
    }
    Ok(files)
}

pub struct OnnxRuntimeManager {
    root: PathBuf,
    target: &'static Target,
}

impl OnnxRuntimeManager {
    pub fn new() -> Result<Self> {
        Ok(Self {
            root: package_directory(&std::env::current_exe()?)?,
            target: host_target()?,
        })
    }

    pub fn directory(&self) -> &Path {
        &self.root
    }

    pub fn library(&self) -> PathBuf {
        self.root.join(&self.target.library)
    }

    pub(crate) fn matches_library(&self, path: &Path) -> bool {
        let library = self.library();
        path == library
            || library
                .canonicalize()
                .ok()
                .zip(path.canonicalize().ok())
                .is_some_and(|(expected, actual)| expected == actual)
    }

    pub fn platform_check() -> Result<()> {
        let target = host_target()?;
        #[cfg(target_os = "linux")]
        {
            let (major, minor) = target
                .minimum_glibc
                .as_deref()
                .and_then(|v| v.split_once('.'))
                .context("missing fixed ONNX glibc requirement")?;
            crate::platform::linux::requirements((major.parse()?, minor.parse()?), false)?;
        }
        #[cfg(windows)]
        {
            let required = target
                .minimum_windows
                .as_deref()
                .context("missing fixed ONNX Windows requirement")?;
            if !crate::platform::windows::os_version()?.starts_with(required) {
                bail!("the fixed ONNX Runtime requires Windows {required} (Windows 10 or 11)");
            }
        }
        #[cfg(target_os = "macos")]
        {
            let minimum = target
                .minimum_macos
                .as_deref()
                .context("missing fixed ONNX macOS requirement")?;
            // The isolated worker cannot spawn sw_vers.
            let mut bytes = [0u8; 128];
            let mut size = bytes.len();
            if unsafe {
                libc::sysctlbyname(
                    c"kern.osproductversion".as_ptr(),
                    bytes.as_mut_ptr().cast(),
                    &mut size,
                    std::ptr::null_mut(),
                    0,
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
            let version =
                std::str::from_utf8(&bytes[..size.min(bytes.len())])?.trim_end_matches('\0');
            let major = |value: &str| value.split('.').next().and_then(|n| n.parse::<u32>().ok());
            if major(version).context("cannot detect macOS version")?
                < major(minimum).context("invalid fixed ONNX macOS version")?
            {
                bail!("the fixed ONNX Runtime requires macOS {minimum} or later");
            }
        }
        let _ = target;
        Ok(())
    }

    pub fn check(&self) -> Result<()> {
        Self::platform_check().map_err(|error| error.context(Fault::RuntimeIncompatible))?;
        verify_profile(&self.root, self.target).map(drop)
    }

    /// Directory views check whether the full package is available. Deployment
    /// and diagnostics still verify the bytes at their own trust boundary.
    pub fn check_presence(&self) -> Result<()> {
        Self::platform_check()?;
        for path in [self.root.clone(), self.root.join("lib")] {
            crate::cache::reject_symlink(&path)?;
        }
        for (name, identity) in &self.target.files {
            let path = self.root.join(name);
            let metadata = fs::symlink_metadata(path).ok();
            if !metadata.is_some_and(|m| m.is_file() && m.len() == identity.size) {
                bail!(
                    "bundled ONNX file {name} is missing or invalid; use the complete DecFit package"
                );
            }
        }
        Ok(())
    }

    pub fn package_budget(&self) -> serde_json::Value {
        let check = self.check();
        serde_json::json!({
            "kind": "fixed_onnx_runtime",
            "status": if check.is_ok() { "verified_bundled" } else { "complete_package_required" },
            "download_bytes": 0,
            "additional_disk_upper_bound_bytes": 0,
            "additional_install_bytes_upper_bound": 0,
            "additional_temporary_payload_bytes_upper_bound": 0,
            "bundled_file_bytes": self.target.files.values().map(|file| file.size).sum::<u64>(),
            "reason": check.err().map(|error| format!("{error:#}")),
            "scope": "The complete CLI package supplies ONNX Runtime. No runtime is downloaded or written to the model cache."
        })
    }

    pub fn status(&self) -> serde_json::Value {
        let fixed = distribution().expect("validated when locating the bundled profile");
        let platform = Self::platform_check();
        let platform_compatible = platform.is_ok();
        let check = platform.and_then(|_| verify_profile(&self.root, self.target));
        serde_json::json!({
            "source": fixed.source,
            "library": self.library(),
            "version": fixed.version,
            "c_api": fixed.c_api,
            "platform": std::env::consts::OS,
            "architecture": std::env::consts::ARCH,
            "minimum_glibc": self.target.minimum_glibc,
            "minimum_macos": self.target.minimum_macos,
            "minimum_windows": self.target.minimum_windows,
            "platform_compatible": platform_compatible,
            "integrity_verified": check.is_ok(),
            "error": check.err().map(|error| format!("{error:#}")),
            "provider": "CPUExecutionProvider"
        })
    }

    pub fn initialize(&self) -> Result<()> {
        require_preload_telemetry_opt_out(std::env::var_os("ORT_DISABLE_TELEMETRY").as_deref())?;
        Self::platform_check().map_err(|error| error.context(Fault::RuntimeIncompatible))?;
        // Hold verified Windows files and directory handles through the DLL load.
        let _files = verify_profile(&self.root, self.target)?;
        let path = self.library();
        #[cfg(windows)]
        {
            super::windows::bundle()?;
            static PRELOADED: std::sync::OnceLock<libloading::Library> = std::sync::OnceLock::new();
            if PRELOADED.get().is_none() {
                let _ = PRELOADED.set(crate::platform::windows::load_library(&path)?);
            }
        }
        ort::init_from(&path)
            .map_err(|error| anyhow::Error::from(error).context(Fault::RuntimeIncompatible))?
            .with_name("DecFit")
            .with_telemetry(false)
            .commit();
        let build = ort::info();
        let fixed = distribution()?;
        let revision = &fixed.source_revision[..7];
        if !build.contains(&format!("git-commit-id={revision}")) {
            return Err(diagnostics::error(
                Fault::RuntimeIncompatible,
                format!("loaded ONNX Runtime differs from the fixed build: {build}"),
            ));
        }
        ort::environment::Environment::current()
            .context("creating the bundled ONNX Runtime environment")?;
        Ok(())
    }

    pub fn info(&self) -> RuntimeInfo {
        let fixed = distribution().expect("validated when locating the bundled profile");
        RuntimeInfo {
            runtime: "ONNX Runtime / Rust ort".into(),
            source: fixed.source.clone(),
            version: Some(format!(
                "ORT {}; ort 2.0.0-rc.13; C API {}",
                fixed.version, fixed.c_api
            )),
            path: Some(self.library()),
            platform: std::env::consts::OS.into(),
            architecture: std::env::consts::ARCH.into(),
            backend: "cpu".into(),
            compatible: true,
            error: None,
        }
    }

    pub(crate) fn fixed_paths(&self) -> impl Iterator<Item = (&str, PathBuf)> {
        self.target
            .files
            .keys()
            .map(|name| (name.as_str(), self.root.join(name)))
    }
}
