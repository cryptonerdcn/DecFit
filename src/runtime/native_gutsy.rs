//! Gutsy uses the same fixed Windows CPU distribution as native Decider.
use super::RuntimeInfo;
use crate::config::{AppConfig, Device};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

pub fn validate_library_path(path: &Path) -> Result<()> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        bail!("Gutsy requires Windows x86_64")
    }
    if path.file_name().and_then(|n| n.to_str()) != Some("llama.dll") {
        bail!("wrong fixed native library filename")
    }
    super::native_decider::validate_libraries(
        path.parent().context("native library has no directory")?,
    )
}
pub struct GutsyRuntimeManager {
    config: AppConfig,
}
impl GutsyRuntimeManager {
    pub fn new(config: &AppConfig) -> Result<Self> {
        crate::cache::reject_symlink(&config.cache_dir.join("runtimes"))?;
        Ok(Self {
            config: config.clone(),
        })
    }
    pub fn library(&self) -> Result<PathBuf> {
        if !cfg!(all(windows, target_arch = "x86_64")) || self.config.device != Device::Cpu {
            bail!("Gutsy supports Windows x86_64 CPU only")
        }
        let (path, source) =
            super::RuntimeManager::new(&self.config).resolve_library_path_for(Device::Cpu)?;
        if source != "managed" {
            bail!("Gutsy requires the fixed managed runtime")
        }
        if path.file_name().and_then(|n| n.to_str()) != Some("llama.dll") {
            bail!("wrong fixed native library filename")
        }
        Ok(path)
    }
    pub fn check(&self) -> Result<RuntimeInfo> {
        let path = self.library()?;
        let mut info = super::RuntimeManager::new(&self.config).probe_library(
            &path,
            "managed",
            Device::Cpu,
        )?;
        info.runtime = "llama.cpp / Rust Gutsy readout".into();
        Ok(info)
    }
    pub async fn ensure(&self) -> Result<RuntimeInfo> {
        if !cfg!(all(windows, target_arch = "x86_64")) || self.config.device != Device::Cpu {
            bail!("Gutsy supports Windows x86_64 CPU only")
        }
        let (mut info, source) = super::RuntimeManager::new(&self.config)
            .ensure(Device::Cpu, self.config.offline)
            .await?;
        if source != "managed" {
            bail!("Gutsy requires the fixed managed runtime")
        }
        if info
            .path
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            != Some("llama.dll")
        {
            bail!("wrong fixed native library filename")
        }
        info.runtime = "llama.cpp / Rust Gutsy readout".into();
        Ok(info)
    }
}
