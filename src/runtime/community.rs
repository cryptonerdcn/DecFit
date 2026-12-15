use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use reqwest::Client;
use tar::Archive;
use tokio::process::Command;

use crate::cache::{
    VISION_MPS_ID, VON_MPS_ID, is_community, is_decider, reject_symlink, remove_owned_dir,
};
use crate::config::AppConfig;

use super::RuntimeInfo;

const UV_VERSION: &str = "0.13.6";
#[cfg(not(target_os = "linux"))]
const UV_URL: &str =
    "https://github.com/astral-sh/uv/releases/download/0.13.6/uv-aarch64-apple-darwin.tar.gz";
#[cfg(not(target_os = "linux"))]
const UV_ARCHIVE_SHA256: &str = "60fbd5c8a1ed681845eea28d9d622fcde03c51e91a43465b64a1e17db1ed3472";
#[cfg(not(target_os = "linux"))]
const UV_BINARY_SHA256: &str = "3996850e6d85e60b0142b40af4bd984822d65f736b52209921c47312450685cb";
#[cfg(not(target_os = "linux"))]
const UV_ARCHIVE: &str = "uv-aarch64-apple-darwin.tar.gz";
#[cfg(not(target_os = "linux"))]
const UV_SIZE: u64 = 14_235_670;
#[cfg(not(target_os = "linux"))]
const UV_ENTRY: &str = "uv-aarch64-apple-darwin/uv";
#[cfg(target_os = "linux")]
const UV_URL: &str =
    "https://github.com/astral-sh/uv/releases/download/0.13.6/uv-x86_64-unknown-linux-gnu.tar.gz";
#[cfg(target_os = "linux")]
const UV_ARCHIVE_SHA256: &str = "f29c3e94ffabd7e6f3ba521dba169a9b7ec12100bf3257087f0f24f6123f3645";
#[cfg(target_os = "linux")]
const UV_BINARY_SHA256: &str = "23803452c0fbe125033054cd9ff245f1d649fb65b4b73f68429f4abda432436d";
#[cfg(target_os = "linux")]
const UV_ARCHIVE: &str = "uv-x86_64-unknown-linux-gnu.tar.gz";
#[cfg(target_os = "linux")]
const UV_SIZE: u64 = 16_799_024;
#[cfg(target_os = "linux")]
const UV_ENTRY: &str = "uv-x86_64-unknown-linux-gnu/uv";

fn cpu_inputs(id: &str) -> Option<[&'static str; 4]> {
    match id {
        crate::cache::KEV_CPU_ID => Some([
            include_str!("../../assets/linux/kev/pyproject.toml"),
            include_str!("../../assets/linux/kev/uv.lock"),
            include_str!("../../assets/linux/kev/worker.py"),
            KEV_SOURCE_SHA256,
        ]),
        crate::cache::VON_CPU_ID => Some([
            include_str!("../../assets/linux/von/pyproject.toml"),
            include_str!("../../assets/linux/von/uv.lock"),
            include_str!("../../assets/linux/von/worker.py"),
            "",
        ]),
        _ => None,
    }
}
const PYTHON_VERSION: &str = super::python::VERSION;
const DECIDER_SOURCE_URL: &str =
    "https://codeload.github.com/Mapika/decider/tar.gz/23579f7a7e8f10e1045be492af3c1c05a005d67c";
const DECIDER_SOURCE_SHA256: &str =
    "ec92d8ea2774d45edfe52a54ea9dd34874896171a2f3c2c8b342934fba763f39";
const KEV_SOURCE_URL: &str =
    "https://codeload.github.com/jaredpalmer/kev/tar.gz/84847f0a883d900f7de5b7a57eaa341ca7f9a6b4";
const KEV_SOURCE_SHA256: &str = "db9b2cc7f2368d09fd724bf52bc1ef89e7d4f51a2d7c5f7ef0197817af9d660a";

fn embedded_inputs(id: &str) -> [&'static str; 4] {
    if let Some(inputs) = cpu_inputs(id) {
        inputs
    } else if crate::cache::is_kev(id) {
        [
            include_str!("../../assets/community/kev/pyproject.toml"),
            include_str!("../../assets/community/kev/uv.lock"),
            include_str!("../../assets/community/kev/worker.py"),
            KEV_SOURCE_SHA256,
        ]
    } else if id == VISION_MPS_ID {
        [
            include_str!("../../assets/community/vision/pyproject.toml"),
            include_str!("../../assets/community/vision/uv.lock"),
            include_str!("../../assets/community/vision/worker.py"),
            DECIDER_SOURCE_SHA256,
        ]
    } else if id == VON_MPS_ID {
        [
            include_str!("../../assets/community/von/pyproject.toml"),
            include_str!("../../assets/community/von/uv.lock"),
            include_str!("../../assets/community/von/worker.py"),
            "",
        ]
    } else {
        // Retain construction for explicit removal of an old model-owned
        // directory, but never select the former Python/wheel route.
        ["retired-native-decoder", "", "", "shared-b12020"]
    }
}

#[derive(Clone)]
pub struct CommunityRuntimeManager {
    root: PathBuf,
    generation: PathBuf,
    model_id: String,
    client: Client,
    isolation: crate::config::IsolationMode,
}

impl CommunityRuntimeManager {
    pub(crate) fn offline_assets(&self) -> Result<Vec<super::offline::Asset>> {
        let cache = self
            .root
            .ancestors()
            .nth(3)
            .context("community runtime has no cache owner")?;
        let root = self.root.strip_prefix(cache)?;
        let mut result = vec![uv_asset(root), super::python::offline_asset(root)?];
        let lock = embedded_inputs(&self.model_id)[1];
        result.extend(super::offline::wheels(&self.root, cache, lock)?);
        if crate::cache::is_kev(&self.model_id) {
            result.push(super::offline::Asset::new(
                root.join("kev-source.tar.gz"),
                KEV_SOURCE_URL,
                141_145_376,
                KEV_SOURCE_SHA256,
            ));
        } else if self.model_id == VISION_MPS_ID {
            result.push(super::offline::Asset::new(
                root.join("decider-source.tar.gz"),
                DECIDER_SOURCE_URL,
                18_434_632,
                DECIDER_SOURCE_SHA256,
            ));
        }
        Ok(result)
    }

    pub fn new(config: &AppConfig) -> Result<Self> {
        if !is_community(&config.model) {
            bail!("unknown community runtime for {}", config.model)
        }
        let base = config.cache_dir.join("runtimes").join("community");
        reject_symlink(&config.cache_dir.join("runtimes"))?;
        reject_symlink(&base)?;
        let root = base.join(&config.model);
        let inputs = embedded_inputs(&config.model);
        let mut inputs = inputs.to_vec();
        inputs.extend([
            super::python::MANIFEST,
            UV_VERSION,
            "generation-owned-interpreter-v1",
        ]);
        let generation =
            super::generation::resolve(&root, &super::generation::path(&root, &inputs));
        Ok(Self {
            root,
            generation,
            model_id: config.model.clone(),
            client: crate::download::client()?,
            isolation: config.isolation,
        })
    }

    pub fn python_path(&self) -> PathBuf {
        self.generation.join("venv/bin/python")
    }
    pub fn worker_path(&self) -> PathBuf {
        self.generation.join("worker.py")
    }
    pub fn source_path(&self) -> PathBuf {
        self.generation.join("source")
    }

    pub fn info(&self, backend: &str) -> RuntimeInfo {
        RuntimeInfo {
            runtime: if self.model_id == crate::cache::KEV_CPU_ID {
                "Torch FP32 CPU backbone and pointer head"
            } else if self.model_id == crate::cache::VON_CPU_ID {
                "Torch FP32 CPU / von-sdk"
            } else if crate::cache::is_kev(&self.model_id) {
                "MLX backbone / Torch CPU head"
            } else if self.model_id == VISION_MPS_ID {
                "PyTorch / Decider Vision"
            } else if self.model_id == VON_MPS_ID {
                "PyTorch / von-sdk"
            } else {
                "llama.cpp / Decider"
            }
            .to_owned(),
            source: "DecFit-managed Python worker".to_owned(),
            version: Some(
                if self.model_id == crate::cache::KEV_CPU_ID {
                    "Kev source 84847f0; torch 2.14.1+cpu; Python 3.12.16"
                } else if self.model_id == crate::cache::VON_CPU_ID {
                    "von-sdk 1.3.1; torch 2.14.0+cpu; Python 3.12.16"
                } else if crate::cache::is_kev(&self.model_id) {
                    "Kev source 84847f0; mlx-lm 0.31.3; Python 3.12.16"
                } else if self.model_id == VISION_MPS_ID {
                    "Decider 1.6.0 source; torch 2.14.1; transformers 5.18.0; Python 3.12.16"
                } else if self.model_id == VON_MPS_ID {
                    "von-sdk 1.3.1; Python 3.12.16"
                } else {
                    "retired native Python generation; current bindings use fixed b12020"
                }
                .to_owned(),
            ),
            path: Some(self.python_path()),
            platform: std::env::consts::OS.to_owned(),
            architecture: std::env::consts::ARCH.to_owned(),
            backend: backend.to_owned(),
            compatible: crate::catalog::binding_runtime_review_reason_for(
                std::env::consts::OS,
                &self.model_id,
                self.isolation,
            )
            .is_none(),
            error: crate::catalog::binding_runtime_review_reason_for(
                std::env::consts::OS,
                &self.model_id,
                self.isolation,
            )
            .map(str::to_owned),
        }
    }

    pub fn check(&self) -> Result<()> {
        self.check_verified().map(|_| ())
    }

    pub fn check_verified(&self) -> Result<super::generation::VerifiedGeneration> {
        use crate::diagnostics::{self, Fault};
        self.require_binding_compatibility()?;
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
        // Native routes must never revive the retained historical Python lock.
        if crate::cache::is_native_decision(&self.model_id) {
            bail!(
                "{} uses a native runtime; Python fallback is not allowed",
                self.model_id
            )
        }
        reject_symlink(&self.root)?;
        crate::safe_fs::create_private_dir_all(&self.root)?;
        crate::cache::reject_symlink(&self.generation)?;
        if let Ok(verified) = self.check_verified()
            && cpu_inputs(&self.model_id).is_none_or(|v| {
                ["pyproject.toml", "uv.lock", "worker.py"]
                    .iter()
                    .zip(v)
                    .all(|(name, value)| {
                        fs::read_to_string(self.generation.join(name))
                            .ok()
                            .as_deref()
                            == Some(value)
                    })
            })
        {
            return Ok(verified);
        }
        let mut candidate = self.clone();
        candidate.generation = super::generation::fresh(&self.generation)?;
        candidate.install_fresh(offline).await
    }

    fn require_binding_compatibility(&self) -> Result<()> {
        if let Some(reason) = crate::catalog::binding_runtime_review_reason_for(
            std::env::consts::OS,
            &self.model_id,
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
        if is_decider(&self.model_id) || self.model_id == crate::cache::GUTSY_CPU_ID {
            bail!(
                "native decoders require the shared fixed runtime; the former Python/wheel route is retired"
            )
        }
        let [project, lock, worker, _] = embedded_inputs(&self.model_id);
        self.write_embedded("pyproject.toml", project)?;
        self.write_embedded("uv.lock", lock)?;
        self.write_embedded("worker.py", worker)?;
        let uv = self.ensure_uv(offline).await?;
        crate::operation::stage(
            "runtime",
            "Preparing managed Python and locked wheel dependencies",
        );
        let interpreter =
            super::python::provision(&self.client, &self.root, &self.generation, offline).await?;
        if !(offline
            && super::offline::sync_wheels(&self.root, &self.generation, &uv, &interpreter, lock)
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
        if is_decider(&self.model_id)
            || crate::cache::is_kev(&self.model_id)
            || self.model_id == VISION_MPS_ID
        {
            self.ensure_source(offline).await?;
        }
        let python = self.python_path();
        super::python::verify_environment(&self.generation, &python)?;
        if !python.is_file() {
            bail!("managed Python is missing at {}", python.display())
        }
        crate::worker_sandbox::check_runtime_import_for(
            self.isolation,
            &python,
            &self.generation,
            if crate::cache::is_linux_community(&self.model_id) {
                "import torch, transformers; assert torch.version.cuda is None"
            } else if crate::cache::is_kev(&self.model_id) {
                "import torch, transformers, mlx.core, mlx_lm"
            } else if self.model_id == VISION_MPS_ID {
                "import torch, torchvision, transformers, PIL"
            } else if self.model_id == VON_MPS_ID {
                "import torch, von"
            } else {
                "import torch, transformers, llama_cpp"
            },
            crate::worker_sandbox::Access {
                metal: crate::cache::is_kev(&self.model_id)
                    || self.model_id == VISION_MPS_ID
                    || self.model_id == VON_MPS_ID,
                ..Default::default()
            },
        )
        .await?;
        let verified = super::generation::activate_verified(&self.root, &self.generation)?;
        verified.verify_environment(&python)?;
        Ok(verified)
    }

    pub fn remove(&self) -> Result<()> {
        remove_owned_dir(&self.root)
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
        let archive_path = uv_root.join(UV_ARCHIVE);
        crate::download::fetch(
            &self.client,
            UV_URL,
            &archive_path,
            UV_SIZE,
            UV_ARCHIVE_SHA256,
            offline,
        )
        .await?;
        let mut tar = Archive::new(GzDecoder::new(File::open(&archive_path)?));
        let part = uv_root.join("uv.part");
        let mut found = false;
        for entry in tar.entries()? {
            let mut entry = entry?;
            if entry.path()?.as_ref() == Path::new(UV_ENTRY)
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

    async fn ensure_source(&self, offline: bool) -> Result<()> {
        let (package, revision, url, size, sha256, entrypoint) =
            if crate::cache::is_kev(&self.model_id) {
                (
                    "kev",
                    "84847f0a883d900f7de5b7a57eaa341ca7f9a6b4",
                    KEV_SOURCE_URL,
                    141_145_376,
                    KEV_SOURCE_SHA256,
                    "kev/checkpoint.py",
                )
            } else {
                (
                    "decider",
                    "23579f7a7e8f10e1045be492af3c1c05a005d67c",
                    DECIDER_SOURCE_URL,
                    18_434_632,
                    DECIDER_SOURCE_SHA256,
                    "decider/infer.py",
                )
            };
        let archive_path = self.root.join(format!("{package}-source.tar.gz"));
        crate::download::fetch(&self.client, url, &archive_path, size, sha256, offline).await?;
        let source = self.source_path();
        reject_symlink(&source)?;
        if source.join(entrypoint).is_file() && source.join("LICENSE").is_file() {
            return Ok(());
        }
        remove_owned_dir(&source)?;
        crate::safe_fs::create_private_dir_all(&source)?;
        let prefix = format!("{package}-{revision}/");
        let mut tar = Archive::new(GzDecoder::new(File::open(&archive_path)?));
        for entry in tar.entries()? {
            let mut entry = entry?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path()?;
            let Some(relative) = path.to_str().and_then(|path| path.strip_prefix(&prefix)) else {
                continue;
            };
            if relative != "LICENSE"
                && !(relative.starts_with(&format!("{package}/")) && relative.ends_with(".py"))
            {
                continue;
            }
            let relative = Path::new(relative);
            if !relative
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
            {
                bail!("unsafe {package} archive path")
            }
            let output = source.join(relative);
            crate::safe_fs::create_private_dir_all(
                output.parent().context("missing source parent")?,
            )?;
            let mut file = crate::safe_fs::create_new_private(&output)?;
            std::io::copy(&mut entry, &mut file)?;
        }
        if !source.join(entrypoint).is_file() || !source.join("LICENSE").is_file() {
            bail!("{package} source archive is incomplete")
        }
        Ok(())
    }
}

pub(crate) fn uv_asset(root: &Path) -> super::offline::Asset {
    super::offline::Asset::new(
        root.join("uv").join(UV_VERSION).join(UV_ARCHIVE),
        UV_URL,
        UV_SIZE,
        UV_ARCHIVE_SHA256,
    )
}

pub(crate) use crate::integrity::file_sha256;
