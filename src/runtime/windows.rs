//! Fixed app-local Windows dependencies. No system installation or PATH search.
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeMap,
    fs,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
#[derive(serde::Deserialize)]
struct Identity {
    size: u64,
    sha256: String,
}
#[derive(serde::Deserialize)]
struct Manifest {
    files: BTreeMap<String, Identity>,
}
const MANIFEST: &str = include_str!("../../assets/windows/vcruntime-manifest.json");
fn manifest() -> Result<Manifest> {
    let fixed: Manifest = serde_json::from_str(MANIFEST)?;
    for file in fixed.files.values() {
        crate::security_policy::check_digest(&file.sha256)?;
    }
    Ok(fixed)
}
pub(crate) fn installed_file_bytes() -> Result<u64> {
    manifest()?.files.values().try_fold(0u64, |total, file| {
        total
            .checked_add(file.size)
            .context("fixed Windows dependency file sizes overflow")
    })
}
pub fn bundle() -> Result<PathBuf> {
    bundle_with_openmp(None)
}

/// A fresh Gutsy worker loads OpenMP from its immutable native generation.
/// The other CRT files keep the same fixed CLI-root policy.
pub fn bundle_for_native_openmp(directory: &Path) -> Result<serde_json::Value> {
    crate::cache::reject_symlink(directory)?;
    let path = directory.join("vcomp140.dll");
    crate::cache::reject_symlink(&path)?;
    let fixed = manifest()?;
    let id = fixed
        .files
        .get("vcomp140.dll")
        .context("missing fixed OpenMP identity")?;
    if fs::metadata(&path)?.len() != id.size || crate::integrity::file_sha256(&path)? != id.sha256 {
        return Err(crate::diagnostics::error(
            crate::diagnostics::Fault::RuntimeIntegrity,
            "managed OpenMP failed its fixed identity",
        ));
    }
    bundle_with_openmp(Some(directory))?;
    let mut result = serde_json::Map::new();
    for (name, id) in fixed.files {
        let loaded = loaded_path(&name)?.context("required native dependency is not loaded")?;
        let hash = crate::integrity::file_sha256(&loaded)?;
        if hash != id.sha256 {
            bail!("loaded native dependency hash differs: {name}")
        }
        result.insert(name,serde_json::json!({"path":loaded,"sha256":hash,"bytes":id.size,"evidence":"GetModuleHandleW and GetModuleFileNameW in the actual worker"}));
    }
    Ok(serde_json::Value::Object(result))
}
fn bundle_with_openmp(openmp: Option<&Path>) -> Result<PathBuf> {
    let cli = std::env::current_exe()?
        .parent()
        .context("CLI has no directory")?
        .to_owned();
    let root = cli.join("runtime-windows");
    verify(&cli)
        .context("CLI-root Windows runtime is missing or corrupt; use the complete DecFit ZIP")?;
    verify(&root).context(
        "matching Windows runtime bundle is missing or corrupt; use the complete DecFit ZIP",
    )?;
    ensure_loaded_crt(&cli, openmp)
        .context("Windows loaded a runtime outside the fixed CLI bundle")
        .map_err(|error| error.context(crate::diagnostics::Fault::RuntimeIncompatible))?;
    Ok(root)
}

fn loaded_path(name: &str) -> Result<Option<PathBuf>> {
    let wide = crate::platform::windows::wide(std::ffi::OsStr::new(name));
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if module.is_null() {
        return Ok(None);
    }
    let mut buffer = vec![0u16; 32768];
    let length = unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) };
    if length == 0 || length as usize >= buffer.len() {
        bail!("cannot verify loaded native dependency path: {name}")
    }
    Ok(Some(PathBuf::from(std::ffi::OsString::from_wide(
        &buffer[..length as usize],
    ))))
}
fn dependency_path(cli: &Path, name: &str, openmp: Option<&Path>) -> PathBuf {
    if name == "vcomp140.dll" {
        openmp.unwrap_or(cli).join(name)
    } else {
        cli.join(name)
    }
}
fn check_loaded_crt(cli: &Path, openmp: Option<&Path>) -> Result<()> {
    for name in manifest()?.files.keys() {
        let Some(loaded) = loaded_path(name)? else {
            continue;
        };
        if loaded.canonicalize()? != dependency_path(cli, name, openmp).canonicalize()? {
            bail!(
                "native dependency was loaded from an unexpected path: {}",
                loaded.display()
            )
        }
    }
    Ok(())
}

fn ensure_loaded_crt(cli: &Path, openmp: Option<&Path>) -> Result<()> {
    // VCRUNTIME140 is imported before main. Check its actual loaded path, then
    // keep every fixed root CRT loaded before native/NVML libraries can import
    // a same-name system copy. Disk identities are checked on every bundle use.
    static CRT: OnceLock<std::result::Result<Vec<libloading::Library>, String>> = OnceLock::new();
    let result = CRT.get_or_init(|| {
        (|| -> Result<Vec<libloading::Library>> {
            check_loaded_crt(cli, openmp)?;
            let mut libraries = Vec::new();
            for name in manifest()?.files.keys() {
                libraries.push(crate::platform::windows::load_library(&dependency_path(
                    cli, name, openmp,
                ))?);
            }
            check_loaded_crt(cli, openmp)?;
            Ok(libraries)
        })()
        .map_err(|e| format!("{e:#}"))
    });
    result.as_ref().map_err(|e| anyhow::anyhow!(e.clone()))?;
    check_loaded_crt(cli, openmp)
}
pub fn verify(root: &Path) -> Result<()> {
    crate::cache::reject_symlink(root)?;
    for (name, identity) in manifest()?.files {
        let path = root.join(name);
        crate::cache::reject_symlink(&path)?;
        let metadata = fs::metadata(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                crate::diagnostics::error(
                    crate::diagnostics::Fault::RuntimeMissing,
                    format!("VC runtime is missing: {}", path.display()),
                )
            } else {
                anyhow::Error::from(error)
            }
        })?;
        if metadata.len() != identity.size
            || crate::integrity::file_sha256(&path)? != identity.sha256
        {
            return Err(crate::diagnostics::error(
                crate::diagnostics::Fault::RuntimeIntegrity,
                format!("VC runtime identity mismatch: {}", path.display()),
            ));
        }
    }
    Ok(())
}
pub fn prepare(destination: &Path) -> Result<()> {
    let source = bundle()?;
    for name in manifest()?.files.keys() {
        fs::copy(source.join(name), destination.join(name))?;
    }
    verify(destination)
}
pub fn pinned_hashes() -> Result<BTreeMap<String, String>> {
    Ok(manifest()?
        .files
        .into_iter()
        .map(|(name, id)| (name, id.sha256))
        .collect())
}
