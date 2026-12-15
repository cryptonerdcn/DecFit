pub mod community;
pub mod coreml;
pub mod decider;
pub(crate) mod distribution;
pub(crate) mod generation;
pub mod gutsy;
#[cfg(target_os = "linux")]
pub mod linux;
mod llama;
#[cfg(target_os = "macos")]
mod macos;
pub mod native_decider;
pub mod native_gutsy;
pub mod native_server;
pub mod offline;
pub mod onnx;
mod python;
#[cfg(windows)]
pub mod windows;

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tar::Archive;
use zip::ZipArchive;

use crate::config::{AppConfig, Device};
use crate::diagnostics::{self, Fault};

pub use llama::LlamaDecoder;
pub use llama::{EncoderOutput, LlamaEncoder, LlamaLibrary};

// Metadata for retained, unintegrated target options. Integrated archive facts
// come directly from their fixed platform manifests below.
const FALLBACK_VERSION: &str = "b12020";
const FALLBACK_COMMIT: &str = "0ec4027a2a0183de87c007069adddc06e665f7de";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeInfo {
    pub runtime: String,
    pub source: String,
    pub version: Option<String>,
    pub path: Option<PathBuf>,
    pub platform: String,
    pub architecture: String,
    pub backend: String,
    pub compatible: bool,
    pub error: Option<String>,
}

impl RuntimeInfo {
    pub(crate) fn native_read_root(&self) -> Result<PathBuf> {
        let directory = self
            .path
            .as_deref()
            .and_then(Path::parent)
            .context("native library has no directory")?;
        Ok(distribution_root(directory)?.canonicalize()?)
    }
}

fn admit_cpu_probe_output(
    stdout: &[u8],
    path: &Path,
    source: &str,
    requested: Device,
) -> Result<RuntimeInfo> {
    let value: serde_json::Value = serde_json::from_slice(stdout)
        .context("isolated native runtime probe returned invalid JSON")?;
    if value["probe_scope"] != LlamaLibrary::CPU_PROBE_SCOPE
        || value["backend"] != "cpu"
        || value["requested_device"] != requested.as_str()
    {
        bail!("isolated native runtime probe returned a missing or contradictory CPU scope")
    }
    let mut info: RuntimeInfo = serde_json::from_value(value)
        .context("isolated native runtime probe returned invalid identity")?;
    if !info.compatible
        || info.error.is_some()
        || info.runtime != "llama.cpp"
        || info.platform != std::env::consts::OS
        || info.architecture != std::env::consts::ARCH
        || info.version.as_deref() != Some(llama::ABI_VERSION)
        || info.path.as_ref().and_then(|p| p.canonicalize().ok()) != Some(path.canonicalize()?)
    {
        bail!("isolated native runtime probe returned a different identity")
    }
    info.source = format!(
        "{source}; CPU backend startup only; requested={}; model/Metal inference not tested",
        requested.as_str()
    );
    // Preserve the CPU evidence. Actual model loading later reports its
    // verified execution device; a probe cannot relabel itself as Metal.
    Ok(info)
}

const PROBE_DIAGNOSTIC_LIMIT: usize = 64 * 1024;
fn safe_probe_diagnostic(bytes: &[u8]) -> String {
    crate::diagnostics::bounded_worker_diagnostic(
        &String::from_utf8_lossy(bytes),
        PROBE_DIAGNOSTIC_LIMIT,
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RuntimeManifest {
    runtime: String,
    version: String,
    platform: String,
    architecture: String,
    backend: String,
    archive: String,
    sha256: String,
}

#[derive(Debug, Clone, Copy)]
enum ArchiveKind {
    TarGz,
    Zip,
}

#[derive(Debug, Clone)]
struct RuntimeAsset {
    version: &'static str,
    source_commit: &'static str,
    name: &'static str,
    sha256: &'static str,
    size: u64,
    kind: ArchiveKind,
    backend: &'static str,
}

impl RuntimeAsset {
    fn url(&self) -> String {
        format!(
            "https://github.com/ggml-org/llama.cpp/releases/download/{}/{}",
            self.version, self.name
        )
    }
}

#[derive(Deserialize)]
struct ArchiveIdentity<'a> {
    version: &'a str,
    source_commit: &'a str,
    platform: &'a str,
    architecture: &'a str,
    archive: &'a str,
    archive_size: u64,
    archive_sha256: &'a str,
    #[serde(default = "cpu_backend")]
    backend: &'a str,
}
fn cpu_backend() -> &'static str {
    "cpu"
}

fn archive_from_manifest(
    manifest: &'static str,
    kind: ArchiveKind,
    os: &str,
    architecture: &str,
) -> Result<RuntimeAsset> {
    let fixed: ArchiveIdentity<'static> = serde_json::from_str(manifest)?;
    anyhow::ensure!(
        fixed.platform == os && fixed.architecture == architecture,
        "fixed runtime manifest does not match the selected platform"
    );
    Ok(RuntimeAsset {
        version: fixed.version,
        source_commit: fixed.source_commit,
        name: fixed.archive,
        sha256: fixed.archive_sha256,
        size: fixed.archive_size,
        kind,
        backend: fixed.backend,
    })
}

fn cuda_dependency_asset() -> Result<RuntimeAsset> {
    #[derive(Deserialize)]
    struct Dependency<'a> {
        version: &'a str,
        source_commit: &'a str,
        dependency_archive: &'a str,
        dependency_archive_size: u64,
        dependency_archive_sha256: &'a str,
    }
    let fixed: Dependency<'static> = serde_json::from_str(include_str!(
        "../../assets/windows/llama-cuda-manifest.json"
    ))?;
    crate::security_policy::check_digest(fixed.dependency_archive_sha256)?;
    Ok(RuntimeAsset {
        version: fixed.version,
        source_commit: fixed.source_commit,
        name: fixed.dependency_archive,
        size: fixed.dependency_archive_size,
        sha256: fixed.dependency_archive_sha256,
        kind: ArchiveKind::Zip,
        backend: "cuda",
    })
}

pub struct RuntimeManager {
    isolation: crate::config::IsolationMode,
    model: String,
    cache_dir: PathBuf,
    explicit_home: Option<PathBuf>,
    client: Client,
}

impl RuntimeManager {
    pub(crate) fn offline_assets(&self, device: Device) -> Result<Vec<offline::Asset>> {
        let asset = runtime_asset(device)?;
        let cache = self
            .cache_dir
            .parent()
            .and_then(Path::parent)
            .context("runtime cache has no owner")?;
        let mut result = vec![offline::Asset::new(
            self.cached_archive(device)?.strip_prefix(cache)?.to_owned(),
            asset.url(),
            asset.size,
            asset.sha256,
        )];
        #[cfg(windows)]
        if device == Device::Cuda {
            let dependency = cuda_dependency_asset()?;
            result.push(offline::Asset::new(
                self.cached_archive(device)?
                    .parent()
                    .unwrap()
                    .join(dependency.name)
                    .strip_prefix(cache)?
                    .to_owned(),
                dependency.url(),
                dependency.size,
                dependency.sha256,
            ));
        }
        Ok(result)
    }

    pub(crate) fn cached_archive(&self, device: Device) -> Result<PathBuf> {
        let asset = runtime_asset(device)?;
        Ok(self
            .cache_dir
            .join("downloads")
            .join(asset.version)
            .join(asset.name))
    }

    pub fn new(config: &AppConfig) -> Self {
        Self {
            model: config.model.clone(),
            isolation: config.isolation,
            cache_dir: config.cache_dir.join("runtimes").join("llama.cpp"),
            explicit_home: config.llama_cpp_home.clone(),
            client: crate::download::client().expect("runtime HTTP client"),
        }
    }

    pub fn resolve_library_path_for(&self, device: Device) -> Result<(PathBuf, &'static str)> {
        if let Some(reason) = crate::catalog::binding_device_runtime_review_reason_for(
            std::env::consts::OS,
            &self.model,
            device.as_str(),
            self.isolation,
        ) {
            return Err(diagnostics::error(Fault::RuntimeIncompatible, reason));
        }
        if let Some(home) = &self.explicit_home {
            // A supplied search ancestor must not trigger recursive traversal of
            // unrelated files or become a worker read grant. Only the exact fixed
            // distribution directory (or its named libllama file) is accepted.
            let path =
                fixed_external_library(home).map_err(|e| e.context(Fault::RuntimeMissing))?;
            verify_external_library(&path)?;
            return Ok((path, "external"));
        }
        if let Some(value) = std::env::var_os("DECFIT_LLAMA_LIBRARY") {
            let path = PathBuf::from(value);
            if path.is_file() {
                verify_external_library(&path)?;
                return Ok((path, "external"));
            }
        }
        // Admission includes the originating archive even when only its
        // extracted files remain in an offline cache.
        runtime_asset(device)?;
        let managed_root = self.managed_root(device);
        if native_valid(&managed_root)?
            && let Some(path) = llama::find_cached_library(&managed_root)?
        {
            return Ok((path, "managed"));
        }
        Err(diagnostics::error(
            if managed_root.exists() {
                Fault::RuntimeIntegrity
            } else {
                Fault::RuntimeMissing
            },
            format!(
                "no verified pinned llama.cpp runtime found under {}",
                self.cache_dir.display()
            ),
        ))
    }

    pub fn load(&self, device: Device) -> Result<(LlamaLibrary, RuntimeInfo)> {
        let (path, source) = self.resolve_library_path_for(device)?;
        let library =
            LlamaLibrary::load(&path).map_err(|e| e.context(Fault::RuntimeIncompatible))?;
        let info = library.runtime_info(source.into(), device);
        Ok((library, info))
    }

    /// Resolve or provision a compatible llama.cpp runtime and return its isolated ABI result.
    pub async fn ensure(
        &self,
        device: Device,
        offline: bool,
    ) -> Result<(RuntimeInfo, &'static str)> {
        if let Some(reason) = crate::catalog::binding_device_runtime_review_reason_for(
            std::env::consts::OS,
            &self.model,
            device.as_str(),
            self.isolation,
        ) {
            return Err(diagnostics::error(Fault::RuntimeIncompatible, reason));
        }
        crate::cache::reject_symlink(self.cache_dir.parent().context("runtime has no parent")?)?;
        crate::cache::reject_symlink(&self.cache_dir)?;
        let configured = self.explicit_home.is_some()
            || std::env::var_os("DECFIT_LLAMA_LIBRARY")
                .is_some_and(|path| cfg!(windows) || Path::new(&path).is_file());
        let unresolved = match self.resolve_library_path_for(device) {
            Ok((path, source)) => match self.probe_library(&path, source, device) {
                Ok(info) => {
                    tracing::info!(
                        source,
                        path = %path.display(),
                        version = ?info.version,
                        "using isolated llama.cpp runtime probe"
                    );
                    return Ok((info, source));
                }
                Err(error) if source == "external" => {
                    return Err(error.context(Fault::RuntimeIncompatible)).context(format!(
                        "configured llama.cpp runtime is incompatible: {}",
                        path.display()
                    ));
                }
                Err(error) => {
                    tracing::warn!(
                        path = %path.display(),
                        error = %error,
                        "cached llama.cpp runtime is incompatible; refreshing managed runtime"
                    );
                    Fault::RuntimeIncompatible
                }
            },
            Err(error) if configured => return Err(error),
            Err(error) => {
                tracing::info!(
                    error = %error,
                    "no local llama.cpp runtime found; downloading managed runtime"
                );
                error
                    .downcast_ref::<Fault>()
                    .copied()
                    .unwrap_or(Fault::Unknown)
            }
        };

        let info = self
            .install_managed(device, offline)
            .await
            .map_err(|error| {
                if offline && error.downcast_ref::<Fault>() == Some(&Fault::CacheIncomplete) {
                    error.context(unresolved)
                } else {
                    error
                }
            })?;
        tracing::info!(source = "managed", path = ?info.path, version = ?info.version,
            "using isolated managed llama.cpp runtime probe");
        Ok((info, "managed"))
    }

    fn probe_library(&self, path: &Path, source: &str, device: Device) -> Result<RuntimeInfo> {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        let directory = path.parent().context("native library has no directory")?;
        native_decider::validate_libraries(directory)?;
        let read_root = distribution_root(directory)?;
        let mut command = Command::new(std::env::current_exe()?);
        crate::process_env::apply(&mut command);
        command
            .arg("--device")
            .arg(device.as_str())
            .arg("--isolation")
            .arg(self.isolation.as_str())
            .arg("llama-runtime-probe")
            .arg("--library")
            .arg(path);
        let (mut command, scope) = crate::worker_sandbox::wrap_for(
            self.isolation,
            command,
            &[read_root.to_path_buf()],
            None,
        )?;
        command
            .arg("--cache-dir")
            .arg(scope.path().join("probe-cache"));
        struct ProbeChild(std::process::Child);
        impl Drop for ProbeChild {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = ProbeChild(
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?,
        );
        let stdout = child
            .0
            .stdout
            .take()
            .context("native probe has no stdout")?;
        let stderr = child
            .0
            .stderr
            .take()
            .context("native probe has no stderr")?;
        fn captured(mut input: impl Read) -> std::io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            input.by_ref().take(65537).read_to_end(&mut bytes)?;
            Ok(bytes)
        }
        let out = std::thread::spawn(move || captured(stdout));
        let err = std::thread::spawn(move || captured(stderr));
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.0.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.0.kill();
                let _ = child.0.wait();
                let _ = out.join();
                let _ = err.join();
                bail!("isolated native runtime probe exceeded its 30 second deadline")
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let stdout = out
            .join()
            .map_err(|_| anyhow::anyhow!("native probe stdout reader failed"))??;
        let stderr = err
            .join()
            .map_err(|_| anyhow::anyhow!("native probe stderr reader failed"))??;
        if stdout.len() > 65536 || stderr.len() > 65536 {
            bail!("isolated native runtime probe exceeded its output bound")
        }
        if !status.success() {
            bail!(
                "isolated native runtime probe failed ({status}): {}",
                safe_probe_diagnostic(&stderr)
            )
        }
        admit_cpu_probe_output(&stdout, path, source, device)
    }

    pub fn managed_destination(&self, version: &str, backend: &str) -> PathBuf {
        self.cache_dir
            .join(version)
            .join(format!(
                "{}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))
            .join(backend)
    }

    pub fn write_install_manifest(
        &self,
        destination: &Path,
        version: &str,
        backend: &str,
    ) -> Result<()> {
        let manifest = RuntimeManifest {
            runtime: "llama.cpp".to_owned(),
            version: version.to_owned(),
            platform: std::env::consts::OS.to_owned(),
            architecture: std::env::consts::ARCH.to_owned(),
            backend: backend.to_owned(),
            archive: "external-install".to_owned(),
            sha256: String::new(),
        };
        write_json_atomic(&destination.join("manifest.json"), &manifest)
    }

    fn managed_root(&self, device: Device) -> PathBuf {
        let (version, backend) = runtime_asset(device)
            .map(|asset| (asset.version, asset.backend))
            .unwrap_or(("unsupported", "cpu"));
        let base = self.managed_destination(version, backend);
        #[cfg(any(windows, target_os = "linux"))]
        if let Ok(bytes) = fs::read(base.join("active.json"))
            && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(id) = value["generation"].as_str()
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
        {
            return base.join("generations").join(id);
        }
        base
    }

    async fn install_managed(&self, device: Device, offline: bool) -> Result<RuntimeInfo> {
        let asset = runtime_asset(device)?;
        #[cfg(any(windows, target_os = "linux"))]
        let base = self.managed_destination(asset.version, asset.backend);
        let destination = self.managed_root(device);
        crate::safe_fs::create_private_dir_all(&self.cache_dir)?;
        let lock_path = self
            .cache_dir
            .join(format!("{}.download.lock", asset.backend));
        let _lock = RuntimeLock::acquire(&lock_path)?;

        if native_valid(&destination)?
            && let Some(path) = llama::find_cached_library(&destination)?
            && let Ok(info) = self.probe_library(&path, "managed", device)
        {
            return Ok(info);
        }

        let archive_dir = self.cache_dir.join("downloads").join(asset.version);
        crate::safe_fs::create_private_dir_all(&archive_dir)?;
        let archive = archive_dir.join(asset.name);
        let url = asset.url();
        crate::download::fetch(
            &self.client,
            &url,
            &archive,
            asset.size,
            asset.sha256,
            offline,
        )
        .await?;

        #[cfg(not(any(windows, target_os = "linux")))]
        let staging = PathBuf::from(format!("{}.part", destination.display()));
        #[cfg(any(windows, target_os = "linux"))]
        let staging = base.join("generations").join(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
                .to_string(),
        );
        if staging.exists() {
            crate::cache::remove_owned_dir(&staging)?;
        }
        crate::safe_fs::create_private_dir_all(&staging)?;
        #[cfg(target_os = "macos")]
        let extraction = macos::extract_library(&archive, &staging);
        #[cfg(not(target_os = "macos"))]
        let extraction = extract_archive(&archive, asset.kind, &staging);
        if let Err(error) = extraction {
            let _ = crate::cache::remove_owned_dir(&staging);
            return Err(error).with_context(|| format!("extracting {}", asset.name));
        }
        #[cfg(windows)]
        if device == Device::Cuda {
            let dependency = cuda_dependency_asset()?;
            let dependencies = archive_dir.join(dependency.name);
            crate::download::fetch(
                &self.client,
                &dependency.url(),
                &dependencies,
                dependency.size,
                dependency.sha256,
                offline,
            )
            .await?;
            extract_archive(&dependencies, ArchiveKind::Zip, &staging)?;
        }
        let staged_library = llama::find_library(&staging)?;
        #[cfg(windows)]
        windows::prepare(&staging)?;
        #[cfg(windows)]
        crate::cache::atomic_write(
            &staging.join("LICENSE-llama-MIT.txt"),
            include_bytes!("../../licenses/llama-cpp-MIT.txt"),
        )?;
        write_native_integrity(&staging)?;
        #[cfg(any(windows, target_os = "linux"))]
        {
            if !native_valid(&staging)? {
                return Err(diagnostics::error(
                    Fault::RuntimeIntegrity,
                    "fixed native runtime verification failed",
                ));
            }
            let info = self
                .probe_library(&staged_library, "managed", device)
                .context("fixed native runtime failed its isolated C ABI check")?;
            let manifest = RuntimeManifest {
                runtime: "llama.cpp".into(),
                version: asset.version.into(),
                platform: std::env::consts::OS.into(),
                architecture: std::env::consts::ARCH.into(),
                backend: asset.backend.into(),
                archive: asset.name.into(),
                sha256: asset.sha256.into(),
            };
            write_json_atomic(&staging.join("manifest.json"), &manifest)?;
            crate::cache::atomic_write(
                &base.join("active.json"),
                &serde_json::to_vec(
                    &serde_json::json!({"generation":staging.file_name().unwrap().to_string_lossy()}),
                )?,
            )?;
            return Ok(info);
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            if !native_valid(&staging)? {
                return Err(diagnostics::error(
                    Fault::RuntimeIntegrity,
                    "fixed managed macOS runtime verification failed before import",
                ));
            }
            self.probe_library(&staged_library, "managed", device)
                .context("staged native runtime failed isolated import")?;
            let backup = destination.with_extension("previous");
            if backup.exists() {
                crate::cache::remove_owned_dir(&backup)?;
            }
            if let Some(parent) = destination.parent() {
                crate::safe_fs::create_private_dir_all(parent)?;
            }
            if destination.exists() {
                fs::rename(&destination, &backup)?;
            }
            if let Err(error) = fs::rename(&staging, &destination) {
                if backup.exists() {
                    let _ = fs::rename(&backup, &destination);
                }
                return Err(error.into());
            }
            if backup.exists() {
                crate::cache::remove_owned_dir(&backup)?;
            }
            let manifest = RuntimeManifest {
                runtime: "llama.cpp".to_owned(),
                version: asset.version.to_owned(),
                platform: std::env::consts::OS.to_owned(),
                architecture: std::env::consts::ARCH.to_owned(),
                backend: asset.backend.to_owned(),
                archive: asset.name.to_owned(),
                sha256: asset.sha256.to_owned(),
            };
            write_json_atomic(&destination.join("manifest.json"), &manifest)?;
            let path = llama::find_library(&destination).with_context(|| {
                format!(
                    "managed llama.cpp archive did not contain a supported shared library: {}",
                    destination.display()
                )
            })?;
            self.probe_library(&path, "managed", device)
                .with_context(|| {
                    format!(
                        "managed llama.cpp runtime at {} failed compatibility checks",
                        path.display()
                    )
                })
                .map_err(|error| error.context(Fault::RuntimeIncompatible))
        }
    }
}

pub(crate) fn distribution_root(directory: &Path) -> Result<&Path> {
    #[cfg(target_os = "macos")]
    if directory.file_name().and_then(|n| n.to_str()) == Some("llama-b12020") {
        return directory
            .parent()
            .context("fixed native runtime has no root");
    }
    Ok(directory)
}

fn fixed_external_library(home: &Path) -> Result<PathBuf> {
    if home.is_dir() {
        crate::cache::reject_symlink(home)?;
    }
    if home.is_file() {
        return Ok(home.to_path_buf());
    }
    #[cfg(target_os = "macos")]
    let candidates = [
        home.join("libllama.dylib"),
        home.join("llama-b12020/libllama.dylib"),
    ];
    #[cfg(target_os = "linux")]
    let candidates = [home.join("libllama.so"), home.join("libllama.so.0")];
    #[cfg(target_os = "windows")]
    let candidates = [home.join("llama.dll"), home.join("libllama.dll")];
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let candidates: [PathBuf; 0] = [];
    candidates.into_iter().find(|path| path.is_file()).context(
        "external runtime must name the exact fixed distribution directory or its libllama file; ancestor directories are not searched")
}

fn verify_external_library(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    let names = ["libllama.dylib", "libllama.0.dylib", "libllama.0.8.0.dylib"];
    #[cfg(target_os = "linux")]
    let names = ["libllama.so", "libllama.so.0", "libllama.so.0.8.0"];
    #[cfg(target_os = "windows")]
    let names = ["llama.dll", "llama.dll", "llama.dll"];
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let names: [&str; 0] = [];
    if !path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| names.contains(&n))
    {
        bail!("external runtime must name the fixed libllama entry")
    }
    crate::security_policy::check_digest(&crate::integrity::file_sha256(path)?)?;
    native_decider::validate_libraries(path.parent().context("external library has no directory")?)
        .context("external runtime must be a complete fixed b12020 distribution; arbitrary custom libraries are not qualified for this sandbox/C ABI")?;
    Ok(())
}

pub(crate) fn native_inventory(
    root: &Path,
    current: &Path,
    entries: &mut std::collections::BTreeMap<String, String>,
) -> Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        #[cfg(windows)]
        crate::cache::reject_symlink(&path)?;
        if entry.file_type()?.is_dir() {
            native_inventory(root, &path, entries)?;
        } else if entry.file_type()?.is_symlink() {
            entries.insert(
                path.strip_prefix(root)?.to_string_lossy().into(),
                format!("link:{}", fs::read_link(&path)?.display()),
            );
        } else if entry.file_type()?.is_file()
            && path.extension().is_some_and(|e| {
                e == "dylib"
                    || e == "metallib"
                    || e.to_string_lossy().eq_ignore_ascii_case("dll")
                    || path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().contains(".so"))
            })
        {
            let digest = crate::integrity::file_sha256(&path)?;
            crate::security_policy::check_digest(&digest)?;
            entries.insert(
                path.strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/"),
                digest,
            );
        }
    }
    Ok(())
}
fn write_native_integrity(root: &Path) -> Result<()> {
    let mut entries = std::collections::BTreeMap::new();
    native_inventory(root, root, &mut entries)?;
    crate::cache::atomic_write(&root.join("integrity.json"), &serde_json::to_vec(&entries)?)
}
pub(crate) fn native_valid(root: &Path) -> Result<bool> {
    #[cfg(target_os = "macos")]
    if !macos::verify(root, &runtime_asset(Device::Cpu)?)? {
        return Ok(false);
    }
    #[cfg(target_os = "linux")]
    if !linux::verify(root, linux::LLAMA_MANIFEST)? {
        return Ok(false);
    }
    let expected: std::collections::BTreeMap<String, String> =
        match fs::read(root.join("integrity.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(_) => return Ok(false),
        };
    let mut actual = std::collections::BTreeMap::new();
    native_inventory(root, root, &mut actual)?;
    #[cfg(windows)]
    {
        let fixed = if root.join("ggml-cuda.dll").exists() {
            include_str!("../../assets/windows/llama-cuda-manifest.json")
        } else {
            include_str!("../../assets/windows/llama-cpu-manifest.json")
        };
        let manifest: serde_json::Value = serde_json::from_str(fixed)?;
        crate::security_policy::check_digest(
            manifest["archive_sha256"]
                .as_str()
                .context("missing native archive identity")?,
        )?;
        if fs::read(root.join("LICENSE-llama-MIT.txt")).ok().as_deref()
            != Some(include_bytes!("../../licenses/llama-cpp-MIT.txt").as_slice())
        {
            return Ok(false);
        }
        let mut pinned = std::collections::BTreeMap::new();
        for (name, value) in manifest["files"]
            .as_object()
            .context("missing fixed runtime files")?
        {
            let digest = value["sha256"]
                .as_str()
                .context("missing native file identity")?;
            crate::security_policy::check_digest(digest)?;
            let path = root.join(name);
            if fs::metadata(&path).ok().map(|m| m.len()) != value["size"].as_u64() {
                return Ok(false);
            }
            if name.ends_with(".dll") {
                pinned.insert(name.clone(), digest.to_owned());
            } else if crate::integrity::file_sha256(&path).ok().as_deref() != Some(digest) {
                return Ok(false);
            }
        }
        pinned.extend(windows::pinned_hashes()?);
        if actual != pinned {
            return Ok(false);
        }
    }
    Ok(!actual.is_empty() && actual == expected)
}

fn runtime_asset(device: Device) -> Result<RuntimeAsset> {
    runtime_asset_for(std::env::consts::OS, std::env::consts::ARCH, device)
}

// This selects existing runtime owners, not models or adapters. A platform
// manifest is the one source for integrated archive length, hash and version.
fn runtime_asset_for(os: &str, architecture: &str, device: Device) -> Result<RuntimeAsset> {
    let fixed = match (os, architecture, device) {
        ("macos", "aarch64", Device::Auto | Device::Cpu | Device::Metal) => Some((
            include_str!("../../assets/macos/llama-aarch64-manifest.json"),
            ArchiveKind::TarGz,
        )),
        ("macos", "x86_64", Device::Auto | Device::Cpu | Device::Metal) => Some((
            include_str!("../../assets/macos/llama-x86_64-manifest.json"),
            ArchiveKind::TarGz,
        )),
        ("linux", "x86_64", Device::Auto | Device::Cpu) => Some((
            include_str!("../../assets/linux/llama-cpu-manifest.json"),
            ArchiveKind::TarGz,
        )),
        ("windows", "x86_64", Device::Auto | Device::Cpu) => Some((
            include_str!("../../assets/windows/llama-cpu-manifest.json"),
            ArchiveKind::Zip,
        )),
        ("windows", "x86_64", Device::Cuda) => Some((
            include_str!("../../assets/windows/llama-cuda-manifest.json"),
            ArchiveKind::Zip,
        )),
        _ => None,
    };
    let asset = if let Some((manifest, kind)) = fixed {
        archive_from_manifest(manifest, kind, os, architecture)?
    } else {
        // These options retain their old fixed metadata only. Their presence
        // does not grant an integrated binding or a new platform acceptance.
        match (os, architecture, device) {
            ("linux", "aarch64", Device::Auto | Device::Cpu) => RuntimeAsset {
                version: FALLBACK_VERSION,
                source_commit: FALLBACK_COMMIT,
                name: "llama-b12020-bin-ubuntu-arm64.tar.gz",
                size: 18571621,
                sha256: "6cc95b52eb408b881df43242854a39a97f73cbaeb23337fef6cebe7a679b8125",
                kind: ArchiveKind::TarGz,
                backend: "cpu",
            },
            ("linux", "aarch64", Device::Vulkan) => RuntimeAsset {
                version: FALLBACK_VERSION,
                source_commit: FALLBACK_COMMIT,
                name: "llama-b12020-bin-ubuntu-vulkan-arm64.tar.gz",
                size: 28986505,
                sha256: "e4db03071cffa07d3ff278cc39545db7ae729fa6ca907fc96af3f01a70272b30",
                kind: ArchiveKind::TarGz,
                backend: "vulkan",
            },
            ("linux", "x86_64", Device::Vulkan) => RuntimeAsset {
                version: FALLBACK_VERSION,
                source_commit: FALLBACK_COMMIT,
                name: "llama-b12020-bin-ubuntu-vulkan-x64.tar.gz",
                size: 35664875,
                sha256: "8b7ec1fbef304ea4e024cf34f68ef1276556b38b666dc71b8af5de6e9d93b42c",
                kind: ArchiveKind::TarGz,
                backend: "vulkan",
            },
            ("windows", "aarch64", Device::Auto | Device::Cpu) => RuntimeAsset {
                version: FALLBACK_VERSION,
                source_commit: FALLBACK_COMMIT,
                name: "llama-b12020-bin-win-cpu-arm64.zip",
                size: 13069117,
                sha256: "50a1cd7272b6042664def2583d1ac20ed2c4502e6fd618b92c21baed902b6f8f",
                kind: ArchiveKind::Zip,
                backend: "cpu",
            },
            ("windows", "x86_64", Device::Vulkan) => RuntimeAsset {
                version: FALLBACK_VERSION,
                source_commit: FALLBACK_COMMIT,
                name: "llama-b12020-bin-win-vulkan-x64.zip",
                size: 37515077,
                sha256: "aa3452dfa16cdf7d902b44e5445e43e13023c64fb179ca7a13d60611d4371691",
                kind: ArchiveKind::Zip,
                backend: "vulkan",
            },
            _ => bail!(
                "no pinned managed llama.cpp runtime is available for {os} / {architecture} / {}; choose a supported device",
                device.as_str()
            ),
        }
    };
    crate::security_policy::check_digest(asset.sha256)?;
    Ok(asset)
}

fn valid_sha256_file(path: &Path, expected: &str) -> Result<bool> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() {
        return Ok(false);
    }
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex::encode(hasher.finalize()) == expected)
}

fn extract_archive(archive: &Path, kind: ArchiveKind, destination: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    let root = format!("llama-{}", runtime_asset(Device::Cpu)?.version);
    #[cfg(target_os = "linux")]
    let strip_root = Some(root.as_str());
    #[cfg(not(target_os = "linux"))]
    let strip_root = None;
    extract_archive_with_root(archive, kind, destination, strip_root)
}

// Layout belongs to the fixed distribution, not to the host OS. The older
// library manager uses its fixed release strip rule; the native server preserves
// its complete, separately verified inventory.
fn extract_archive_with_root(
    archive: &Path,
    kind: ArchiveKind,
    destination: &Path,
    strip_root: Option<&str>,
) -> Result<()> {
    extract_archive_selected(archive, kind, destination, strip_root, None)
}

fn create_extracted_file(path: &Path) -> Result<File> {
    // Fixed archives can overlap within an unpublished generation, including
    // the CUDA dependency archive. Do not inherit the caller's file mode.
    let file = crate::safe_fs::open_private_resume(path)?;
    file.set_len(0)?;
    Ok(file)
}

fn extract_archive_selected(
    archive: &Path,
    kind: ArchiveKind,
    destination: &Path,
    strip_root: Option<&str>,
    selected: Option<&std::collections::BTreeSet<String>>,
) -> Result<()> {
    match kind {
        ArchiveKind::TarGz => {
            let file = File::open(archive)?;
            let decoder = GzDecoder::new(file);
            let mut archive = Archive::new(decoder);
            for entry in archive.entries()? {
                let mut entry = entry?;
                let relative = safe_archive_path(&entry.path()?)?;
                let relative = if let Some(root) = strip_root {
                    relative
                        .strip_prefix(root)
                        .context("Linux runtime archive has an unexpected root")?
                        .to_path_buf()
                } else {
                    relative
                };
                if relative.as_os_str().is_empty() {
                    continue;
                }
                if selected
                    .is_some_and(|paths| !paths.contains(relative.to_string_lossy().as_ref()))
                {
                    continue;
                }
                let target = destination.join(relative);
                if entry.header().entry_type().is_dir() {
                    crate::safe_fs::create_private_dir_all(&target)?;
                } else if entry.header().entry_type().is_file() {
                    if let Some(parent) = target.parent() {
                        crate::safe_fs::create_private_dir_all(parent)?;
                    }
                    #[cfg(unix)]
                    let executable = entry.header().mode()? & 0o111 != 0;
                    let mut output = create_extracted_file(&target)?;
                    std::io::copy(&mut entry, &mut output)?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        output.set_permissions(fs::Permissions::from_mode(if executable {
                            0o700
                        } else {
                            0o600
                        }))?;
                    }
                } else if entry.header().entry_type().is_symlink() {
                    let link_name = entry.link_name()?.context("symlink entry has no target")?;
                    let link_name = safe_link_target(&link_name)?;
                    if let Some(parent) = target.parent() {
                        crate::safe_fs::create_private_dir_all(parent)?;
                    }
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(&link_name, &target)?;
                    #[cfg(windows)]
                    std::os::windows::fs::symlink_file(&link_name, &target)?;
                } else if entry.header().entry_type().is_hard_link() {
                    // Hard links are not required by the published runtime packages. Refuse
                    // them rather than allowing an archive to alias an arbitrary path.
                    bail!("refusing hard link in llama.cpp archive")
                } else {
                    bail!("refusing non-regular file in llama.cpp archive")
                }
            }
        }
        ArchiveKind::Zip => {
            let file = File::open(archive)?;
            let mut archive = ZipArchive::new(file)?;
            for index in 0..archive.len() {
                let mut entry = archive.by_index(index)?;
                let name = entry.name()?;
                let relative = safe_archive_path(Path::new(name.as_ref()))?;
                if relative.as_os_str().is_empty() {
                    continue;
                }
                if selected
                    .is_some_and(|paths| !paths.contains(relative.to_string_lossy().as_ref()))
                {
                    continue;
                }
                let target = destination.join(relative);
                if entry.is_dir() {
                    crate::safe_fs::create_private_dir_all(&target)?;
                } else {
                    if let Some(parent) = target.parent() {
                        crate::safe_fs::create_private_dir_all(parent)?;
                    }
                    #[cfg(unix)]
                    let executable = entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
                    let mut output = create_extracted_file(&target)?;
                    std::io::copy(&mut entry, &mut output)?;
                    output.flush()?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        output.set_permissions(fs::Permissions::from_mode(if executable {
                            0o700
                        } else {
                            0o600
                        }))?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn safe_archive_path(path: &Path) -> Result<PathBuf> {
    let mut safe = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => safe.push(value),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => {
                bail!("archive contains an unsafe path: {}", path.display())
            }
        }
    }
    Ok(safe)
}

fn safe_link_target(path: &Path) -> Result<PathBuf> {
    let mut safe = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => safe.push(value),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => {
                bail!(
                    "archive contains an unsafe symlink target: {}",
                    path.display()
                )
            }
        }
    }
    Ok(safe)
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    crate::safe_fs::atomic_write(path, &bytes)
}

struct RuntimeLock {
    path: PathBuf,
}

impl RuntimeLock {
    fn acquire(path: &Path) -> Result<Self> {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(mut file) => {
                writeln!(file, "pid={}", std::process::id())?;
                Ok(Self {
                    path: path.to_path_buf(),
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if stale_lock(path) {
                    let _ = fs::remove_file(path);
                    return Self::acquire(path);
                }
                Err(diagnostics::error(
                    Fault::OperationBusy,
                    format!(
                        "another process is updating the runtime cache: {}",
                        path.display()
                    ),
                ))
            }
            Err(error) => {
                Err(error).with_context(|| format!("creating runtime lock {}", path.display()))
            }
        }
    }
}

impl Drop for RuntimeLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn stale_lock(path: &Path) -> bool {
    let Ok(contents) = fs::read_to_string(path) else {
        return false;
    };
    let Some(pid) = contents
        .strip_prefix("pid=")
        .and_then(|value| value.trim().parse::<u32>().ok())
    else {
        return false;
    };
    #[cfg(unix)]
    {
        let result = unsafe { libc::kill(pid as i32, 0) };
        if result == 0 {
            return false;
        }
        std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        !crate::process_identity::is_active(pid)
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = pid;
        path.metadata()
            .and_then(|metadata| metadata.modified())
            .and_then(|modified| modified.elapsed().map_err(std::io::Error::other))
            .map(|age| age > std::time::Duration::from_secs(6 * 60 * 60))
            .unwrap_or(false)
    }
}
