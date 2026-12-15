//! An independent, fixed server generation. It never replaces the library runtime.
use crate::{config::AppConfig, diagnostics::Fault};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub const VERSION: &str = "b11946";
pub const COMMIT: &str = "8ca4060b7e30e76baaa5670ee1ec1b760b7f8552";
#[derive(Deserialize)]
struct Identity {
    size: u64,
    sha256: String,
}
#[derive(Deserialize)]
struct Distribution {
    version: String,
    commit: String,
    archive: String,
    size: u64,
    sha256: String,
    executable: String,
    files: BTreeMap<String, Identity>,
    links: BTreeMap<String, String>,
}
fn manifest_text() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok(include_str!(
            "../../assets/native-server/macos-aarch64.json"
        )),
        ("linux", "x86_64") => Ok(include_str!("../../assets/native-server/linux-x86_64.json")),
        ("windows", "x86_64") => Ok(include_str!(
            "../../assets/native-server/windows-x86_64.json"
        )),
        _ => bail!("no fixed native decision server for this OS and architecture"),
    }
}
fn manifest() -> Result<Distribution> {
    let fixed = serde_json::from_str(manifest_text()?)?;
    admit_distribution(&fixed, crate::security_policy::check_digest)?;
    Ok(fixed)
}
fn admit_distribution(
    fixed: &Distribution,
    mut check: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    if fixed.version != VERSION || fixed.commit != COMMIT {
        bail!("invalid embedded server identity")
    }
    check(&fixed.sha256)?;
    for file in fixed.files.values() {
        check(&file.sha256)?;
    }
    Ok(())
}
pub fn requirements() -> Result<()> {
    manifest()?;
    #[cfg(windows)]
    super::windows::bundle()?;
    #[cfg(target_os = "linux")]
    crate::platform::linux::requirements((2, 34), true)?;
    Ok(())
}
pub struct NativeServerRuntimeManager {
    config: AppConfig,
}
impl NativeServerRuntimeManager {
    pub(crate) fn distribution(&self) -> Result<super::distribution::RuntimeDistribution> {
        let fixed = manifest()?;
        let extracted = fixed.files.values().try_fold(0u64, |total, file| {
            total
                .checked_add(file.size)
                .context("fixed native server file sizes overflow")
        })?;
        super::distribution::RuntimeDistribution::archive(
            "fixed_native_decision_server",
            self.offline_asset()?,
            extracted,
            // The extracted generation is activated without a second copy.
            Some(0),
        )
    }

    pub(crate) fn offline_asset(&self) -> Result<super::offline::Asset> {
        let fixed = manifest()?;
        Ok(super::offline::Asset::new(
            self.cached_archive()?
                .strip_prefix(&self.config.cache_dir)?
                .to_owned(),
            format!(
                "https://github.com/ggml-org/llama.cpp/releases/download/{VERSION}/{}",
                fixed.archive
            ),
            fixed.size,
            fixed.sha256,
        ))
    }

    pub fn new(config: &AppConfig) -> Self {
        Self {
            config: config.clone(),
        }
    }
    pub fn root(&self) -> PathBuf {
        self.config
            .cache_dir
            .join("runtimes/native-decision-server")
            .join(VERSION)
            .join(format!(
                "{}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))
    }
    pub(crate) fn cached_archive(&self) -> Result<PathBuf> {
        Ok(self.root().join("downloads").join(manifest()?.archive))
    }
    fn generation(&self) -> Result<PathBuf> {
        if let Ok(bytes) = fs::read(self.root().join("active.json")) {
            let active: serde_json::Value = serde_json::from_slice(&bytes)?;
            let id = active["generation"]
                .as_str()
                .context("invalid native server activation")?;
            if id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("invalid native server generation identity")
            }
            return Ok(self.root().join("generations").join(id));
        }
        Ok(super::generation::path(&self.root(), &[manifest_text()?]))
    }
    pub fn executable(&self) -> Result<PathBuf> {
        requirements().map_err(|e| e.context(Fault::RuntimeIncompatible))?;
        let generation = self.generation()?;
        if !verify(&generation)? || !super::generation::selected(&self.root(), &generation) {
            return Err(crate::diagnostics::error(
                if generation.exists() {
                    Fault::RuntimeIntegrity
                } else {
                    Fault::RuntimeMissing
                },
                "fixed native decision server is missing or damaged",
            ));
        }
        Ok(generation.join(manifest()?.executable))
    }
    pub async fn ensure(&self, offline: bool) -> Result<()> {
        requirements().map_err(|e| e.context(Fault::RuntimeIncompatible))?;
        if self.executable().is_ok() {
            return Ok(());
        }
        let base = self.root();
        crate::cache::reject_symlink(&self.config.cache_dir.join("runtimes"))?;
        crate::cache::reject_symlink(
            &self
                .config
                .cache_dir
                .join("runtimes/native-decision-server"),
        )?;
        crate::safe_fs::create_private_dir_all(&base)?;
        let _lock = super::RuntimeLock::acquire(&base.join("download.lock"))?;
        let fixed = manifest()?;
        if fixed.version != VERSION || fixed.commit != COMMIT {
            bail!("invalid embedded server identity")
        }
        let archive = base.join("downloads").join(&fixed.archive);
        crate::safe_fs::create_private_dir_all(archive.parent().context("archive has no parent")?)?;
        crate::download::fetch(
            &crate::download::client()?,
            &format!(
                "https://github.com/ggml-org/llama.cpp/releases/download/{VERSION}/{}",
                fixed.archive
            ),
            &archive,
            fixed.size,
            &fixed.sha256,
            offline,
        )
        .await?;
        let generation = super::generation::path(
            &base,
            &[
                manifest_text()?,
                &std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos()
                    .to_string(),
            ],
        );
        crate::cache::reject_symlink(&generation)?;
        crate::safe_fs::create_private_dir_all(&generation)?;
        super::extract_archive_with_root(
            &archive,
            if fixed.archive.ends_with(".zip") {
                super::ArchiveKind::Zip
            } else {
                super::ArchiveKind::TarGz
            },
            &generation,
            None,
        )?;
        #[cfg(windows)]
        super::windows::prepare(&generation)?;
        if !verify(&generation)? {
            return Err(crate::diagnostics::error(
                Fault::RuntimeIntegrity,
                "native server files differ from the embedded fixed inventory",
            ));
        }
        super::generation::activate(&base, &generation)?;
        self.executable()?;
        Ok(())
    }
    pub fn info(&self) -> super::RuntimeInfo {
        let resolved = self.executable();
        super::RuntimeInfo {
            runtime: "llama.cpp native systemone server".into(),
            source: "managed fixed archive".into(),
            version: Some(format!("{VERSION}-{COMMIT}")),
            path: resolved.as_ref().ok().cloned(),
            platform: std::env::consts::OS.into(),
            architecture: std::env::consts::ARCH.into(),
            backend: "cpu".into(),
            compatible: resolved.is_ok(),
            error: resolved.err().map(|e| format!("{e:#}")),
        }
    }
    pub fn remove(&self) -> Result<()> {
        let root = self
            .config
            .cache_dir
            .join("runtimes/native-decision-server");
        crate::cache::remove_owned_dir(&root)
    }
}
pub fn verify(root: &Path) -> Result<bool> {
    verify_distribution(root, &manifest()?)
}
fn verify_distribution(root: &Path, fixed: &Distribution) -> Result<bool> {
    verify_distribution_with(root, fixed, crate::security_policy::check_digest)
}
fn verify_distribution_with(
    root: &Path,
    fixed: &Distribution,
    admit: impl FnMut(&str) -> Result<()>,
) -> Result<bool> {
    admit_distribution(fixed, admit)?;
    crate::cache::reject_symlink(root)?;
    if !root.is_dir() {
        return Ok(false);
    }
    for (name, id) in &fixed.files {
        let path = root.join(name);
        crate::cache::reject_symlink(&path)?;
        if fs::metadata(&path).ok().map(|m| m.len()) != Some(id.size)
            || crate::integrity::file_sha256(&path).ok().as_deref() != Some(id.sha256.as_str())
        {
            return Ok(false);
        }
    }
    for (name, target) in &fixed.links {
        if Path::new(target).components().count() != 1 {
            bail!("unsafe embedded runtime link")
        }
        if fs::read_link(root.join(name)).ok().as_deref() != Some(Path::new(target)) {
            return Ok(false);
        }
        if fs::canonicalize(root.join(name))
            .ok()
            .is_none_or(|p| !p.starts_with(root.canonicalize().unwrap_or_default()))
        {
            return Ok(false);
        }
    }
    fn check(root: &Path, dir: &Path, fixed: &Distribution) -> Result<bool> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                if !check(root, &path, fixed)? {
                    return Ok(false);
                }
            } else if name != "integrity.json"
                && !fixed.files.contains_key(&name)
                && !fixed.links.contains_key(&name)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    check(root, root, fixed)
}
