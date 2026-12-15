use std::fs::{self, File};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use reqwest::Client;
use tar::Archive;
use tokio::process::Command;

use crate::config::AppConfig;

use super::RuntimeInfo;

const UV_VERSION: &str = "0.13.6";
const UV_URL: &str =
    "https://github.com/astral-sh/uv/releases/download/0.13.6/uv-aarch64-apple-darwin.tar.gz";
const UV_ARCHIVE_SHA256: &str = "60fbd5c8a1ed681845eea28d9d622fcde03c51e91a43465b64a1e17db1ed3472";
const UV_BINARY_SHA256: &str = "3996850e6d85e60b0142b40af4bd984822d65f736b52209921c47312450685cb";
const PYTHON_VERSION: &str = super::python::VERSION;

#[derive(Clone)]
pub struct CoreMlRuntimeManager {
    root: PathBuf,
    generation: PathBuf,
    client: Client,
    isolation: crate::config::IsolationMode,
}

impl CoreMlRuntimeManager {
    pub(crate) fn offline_assets(&self) -> Result<Vec<super::offline::Asset>> {
        let cache = self
            .root
            .ancestors()
            .nth(2)
            .context("Core ML runtime has no cache owner")?;
        let root = self.root.strip_prefix(cache)?;
        let mut result = vec![
            super::community::uv_asset(root),
            super::python::offline_asset(root)?,
        ];
        result.extend(super::offline::wheels(
            &self.root,
            cache,
            include_str!("../../assets/coreml/uv.lock"),
        )?);
        Ok(result)
    }

    pub fn new(config: &AppConfig) -> Result<Self> {
        let root = config.cache_dir.join("runtimes").join("coreml");
        let generation = super::generation::path(
            &root,
            &[
                include_str!("../../assets/coreml/pyproject.toml"),
                include_str!("../../assets/coreml/uv.lock"),
                include_str!("../../assets/coreml/worker.py"),
                super::python::MANIFEST,
                UV_VERSION,
                "generation-owned-interpreter-v1",
            ],
        );
        let generation = super::generation::resolve(&root, &generation);
        crate::cache::reject_symlink(&config.cache_dir.join("runtimes"))?;
        crate::cache::reject_symlink(&root)?;
        Ok(Self {
            root,
            generation,
            client: crate::download::client()?,
            isolation: config.isolation,
        })
    }

    pub fn python_path(&self) -> PathBuf {
        self.generation.join("venv").join("bin").join("python")
    }

    pub fn worker_path(&self) -> PathBuf {
        self.generation.join("worker.py")
    }

    pub fn remove(&self) -> Result<()> {
        crate::cache::reject_symlink(
            self.root
                .parent()
                .context("Core ML runtime has no parent")?,
        )?;
        crate::cache::remove_owned_dir(&self.root)
    }

    pub fn info(&self) -> RuntimeInfo {
        let review = crate::catalog::binding_runtime_review_reason_for(
            std::env::consts::OS,
            crate::cache::COREML_MULTILINGUAL_ID,
            self.isolation,
        );
        RuntimeInfo {
            runtime: "Core ML / laya-coreml".to_owned(),
            source: "managed Python worker".to_owned(),
            version: Some("laya-coreml 0.1.0; coremltools 9.0; Python 3.12.16".to_owned()),
            path: Some(self.python_path()),
            platform: "macos".to_owned(),
            architecture: "aarch64".to_owned(),
            backend: "cpu".to_owned(),
            compatible: review.is_none(),
            error: review.map(str::to_owned),
        }
    }

    pub fn check(&self) -> Result<()> {
        self.check_verified().map(|_| ())
    }

    pub fn check_verified(&self) -> Result<super::generation::VerifiedGeneration> {
        self.require_binding_compatibility()?;
        use crate::diagnostics::{self, Fault};
        if !self.python_path().is_file() {
            return Err(diagnostics::error(
                Fault::RuntimeMissing,
                format!(
                    "managed runtime is missing at {}",
                    self.python_path().display()
                ),
            ));
        }
        let verified = super::generation::verify(&self.generation)?;
        if !super::generation::selected(&self.root, &self.generation) || verified.is_none() {
            return Err(diagnostics::error(
                Fault::RuntimeIntegrity,
                "managed runtime activation or integrity check failed",
            ));
        }
        let verified = verified.context("managed runtime inventory is missing")?;
        verified.verify_environment(&self.python_path())?;
        Ok(verified)
    }

    pub async fn ensure(&self, offline: bool) -> Result<PathBuf> {
        Ok(self
            .ensure_verified(offline)
            .await?
            .root()
            .join("venv/bin/python"))
    }

    pub async fn ensure_verified(
        &self,
        offline: bool,
    ) -> Result<super::generation::VerifiedGeneration> {
        self.require_binding_compatibility()?;
        crate::safe_fs::create_private_dir_all(&self.root)?;
        crate::cache::reject_symlink(&self.generation)?;
        if let Ok(verified) = self.check_verified() {
            return Ok(verified);
        }
        let mut candidate = self.clone();
        candidate.generation = super::generation::fresh(&self.generation)?;
        candidate.install_fresh(offline).await
    }

    fn require_binding_compatibility(&self) -> Result<()> {
        if let Some(reason) = crate::catalog::binding_device_runtime_review_reason_for(
            std::env::consts::OS,
            crate::cache::COREML_MULTILINGUAL_ID,
            "cpu",
            self.isolation,
        ) {
            return Err(crate::diagnostics::error(
                crate::diagnostics::Fault::RuntimeIncompatible,
                reason,
            ));
        }
        crate::worker_sandbox::require_supported_for(self.isolation)
    }

    async fn install_fresh(&self, offline: bool) -> Result<super::generation::VerifiedGeneration> {
        crate::safe_fs::create_private_dir_all(&self.generation)?;
        self.write_embedded(
            "pyproject.toml",
            include_str!("../../assets/coreml/pyproject.toml"),
        )?;
        self.write_embedded("uv.lock", include_str!("../../assets/coreml/uv.lock"))?;
        self.write_embedded("worker.py", include_str!("../../assets/coreml/worker.py"))?;
        let uv = self.ensure_uv(offline).await?;

        crate::operation::stage(
            "runtime",
            "Preparing managed Python and locked wheel dependencies",
        );
        let interpreter =
            super::python::provision(&self.client, &self.root, &self.generation, offline).await?;
        if !(offline
            && super::offline::sync_wheels(
                &self.root,
                &self.generation,
                &uv,
                &interpreter,
                include_str!("../../assets/coreml/uv.lock"),
            )
            .await?)
        {
            let mut sync = self.command(&uv);
            sync.args([
                "sync",
                "--locked",
                "--no-build",
                "--no-python-downloads",
                "--python",
            ])
            .arg(&interpreter)
            .arg("--directory")
            .arg(&self.generation);
            if offline {
                sync.arg("--offline");
            }
            crate::operation::run(&mut sync, "locked dependencies (no source builds)").await?;
        }
        let python = self.python_path();
        super::python::verify_environment(&self.generation, &python)?;
        if !python.is_file() {
            bail!(
                "managed Core ML Python was not created at {}",
                python.display()
            )
        }
        crate::worker_sandbox::check_runtime_import_for(
            self.isolation,
            &python,
            &self.generation,
            "import coremltools, laya_coreml",
            crate::worker_sandbox::Access {
                coreml: true,
                ..Default::default()
            },
        )
        .await?;
        let verified = super::generation::activate_verified(&self.root, &self.generation)?;
        verified.verify_environment(&python)?;
        Ok(verified)
    }

    fn command(&self, uv: &Path) -> Command {
        let mut command = Command::new(uv);
        crate::process_env::apply_tokio(&mut command);
        command
            .arg("--no-config")
            .env("UV_CACHE_DIR", self.root.join("uv-cache"))
            .env("UV_PYTHON_INSTALL_DIR", self.generation.join("python"))
            .env("UV_PROJECT_ENVIRONMENT", self.generation.join("venv"))
            .env("UV_PYTHON_PREFERENCE", "only-managed")
            .env("UV_NO_PROGRESS", "1")
            .env("UV_LINK_MODE", "copy");
        command
    }

    fn write_embedded(&self, name: &str, contents: &str) -> Result<()> {
        let path = self.generation.join(name);
        if fs::read_to_string(&path).ok().as_deref() == Some(contents) {
            return Ok(());
        }
        crate::safe_fs::atomic_write(&path, contents.as_bytes())
            .with_context(|| format!("installing {name}"))
    }

    async fn ensure_uv(&self, offline: bool) -> Result<PathBuf> {
        crate::security_policy::check_digest(UV_ARCHIVE_SHA256)?;
        crate::security_policy::check_digest(UV_BINARY_SHA256)?;
        let uv_root = self.root.join("uv").join(UV_VERSION);
        crate::safe_fs::create_private_dir_all(&uv_root)?;
        let uv = uv_root.join("uv");
        if file_sha256(&uv).ok().as_deref() == Some(UV_BINARY_SHA256) {
            return Ok(uv);
        }
        let archive_path = uv_root.join("uv-aarch64-apple-darwin.tar.gz");
        crate::download::fetch(
            &self.client,
            UV_URL,
            &archive_path,
            14_235_670,
            UV_ARCHIVE_SHA256,
            offline,
        )
        .await?;
        let archive = File::open(&archive_path)?;
        let mut tar = Archive::new(GzDecoder::new(archive));
        let part = uv_root.join("uv.part");
        let mut found = false;
        for entry in tar.entries()? {
            let mut entry = entry?;
            if entry.path()?.as_ref() == Path::new("uv-aarch64-apple-darwin/uv")
                && entry.header().entry_type().is_file()
            {
                let mut output = crate::safe_fs::open_private_resume(&part)?;
                output.set_len(0)?;
                std::io::copy(&mut entry, &mut output)?;
                output.sync_all()?;
                found = true;
            }
        }
        if !found || file_sha256(&part)? != UV_BINARY_SHA256 {
            bail!("uv archive did not contain the pinned executable")
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&part, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(part, &uv)?;
        Ok(uv)
    }
}

pub(crate) use crate::integrity::file_sha256;
