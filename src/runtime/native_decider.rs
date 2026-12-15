//! Decider shares the pinned precompiled llama.cpp runtime with native Laya.
use std::path::{Path, PathBuf};

use super::RuntimeInfo;
use crate::config::AppConfig;
use anyhow::{Result, bail};

/// Verify the complete compiled distribution before any native loader runs.
pub fn validate_libraries(directory: &Path) -> Result<()> {
    let root = super::distribution_root(directory)?;
    #[cfg(target_os = "macos")]
    let valid = super::macos::verify(root, &super::runtime_asset(crate::config::Device::Cpu)?)?;
    #[cfg(not(target_os = "macos"))]
    let valid = super::native_valid(root)?;
    if !valid {
        bail!("native library set differs from this CLI's fixed distribution")
    }
    Ok(())
}

pub struct NativeDeciderRuntimeManager {
    config: AppConfig,
}
impl NativeDeciderRuntimeManager {
    pub fn new(config: &AppConfig) -> Result<Self> {
        crate::cache::reject_symlink(&config.cache_dir.join("runtimes"))?;
        Ok(Self {
            config: config.clone(),
        })
    }
    pub fn library(&self) -> Result<PathBuf> {
        let (path, source) = super::RuntimeManager::new(&self.config)
            .resolve_library_path_for(self.config.device)?;
        if source != "managed" {
            bail!("Decider requires the fixed managed runtime")
        }
        Ok(path)
    }
    pub async fn ensure(&self) -> Result<RuntimeInfo> {
        let (mut info, source) = super::RuntimeManager::new(&self.config)
            .ensure(self.config.device, self.config.offline)
            .await?;
        if source != "managed" {
            bail!("Decider requires the fixed managed runtime")
        }
        info.runtime = "llama.cpp / Rust Decider readout".into();
        Ok(info)
    }
    pub fn status(&self) -> serde_json::Value {
        let library = self.library().ok();
        serde_json::json!({
            "source":"shared fixed precompiled native distribution",
            "platform":std::env::consts::OS,
            "version":super::runtime_asset(self.config.device).ok().map(|asset|asset.version),
            "library":library,
            "integrity_verified":library.is_some(),
            "python_required":false,
            "backend":self.config.device.as_str(),
            "acceptance":"new runtime evidence is separate from historical host results"
        })
    }
}
