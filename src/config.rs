use std::env;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::ValueEnum;
use directories::BaseDirs;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Device {
    Auto,
    Cpu,
    Metal,
    Vulkan,
    Cuda,
}

impl Device {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
            Self::Metal => "metal",
            Self::Vulkan => "vulkan",
            Self::Cuda => "cuda",
        }
    }
}

/// Protection is independent of adapter and process topology.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IsolationMode {
    /// Fixed assets and owned processes; compatible with the normal runtime APIs.
    #[default]
    Managed,
    /// Require the qualified OS boundary. Never retry with fewer restrictions.
    Require,
}
impl IsolationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Managed => "managed",
            Self::Require => "require",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub isolation: IsolationMode,
    pub cache_dir: PathBuf,
    pub offline: bool,
    pub llama_cpp_home: Option<PathBuf>,
    pub device: Device,
    pub model: String,
    pub host: String,
    pub port: u16,
}

fn isolation_path(cache: &std::path::Path, port: u16) -> PathBuf {
    cache.join(format!("isolation-{port}.json"))
}
/// A missing setting uses compatibility. An explicit enhanced choice survives upgrades.
pub fn saved_isolation(cache: &std::path::Path, port: u16) -> Result<IsolationMode> {
    let path = isolation_path(cache, port);
    match crate::safe_fs::read_private(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("reading saved isolation mode"),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(IsolationMode::Managed)
        }
        Err(error) => Err(error),
    }
}
pub fn save_isolation(cache: &std::path::Path, port: u16, mode: IsolationMode) -> Result<()> {
    crate::safe_fs::create_private_dir_all(cache)?;
    crate::safe_fs::atomic_write(&isolation_path(cache, port), &serde_json::to_vec(&mode)?)
}

/// Process-local controls that can change the effective CPU execution configuration.
pub fn execution_environment() -> serde_json::Value {
    serde_json::json!({"DECFIT_CPU_THREADS":std::env::var("DECFIT_CPU_THREADS").ok(), "available_parallelism":std::thread::available_parallelism().ok().map(|n|n.get())})
}

pub fn default_cache_dir() -> Result<PathBuf> {
    if let Some(value) = env::var_os("DECFIT_HOME") {
        return Ok(PathBuf::from(value));
    }
    let base = BaseDirs::new().context("could not determine the platform cache directory")?;
    Ok(base.cache_dir().join("decfit/v1"))
}

pub fn default_config_path() -> Option<PathBuf> {
    BaseDirs::new().map(|base| base.config_dir().join("decfit").join("config.toml"))
}

pub fn absolute_cache_dir(path: PathBuf) -> Result<PathBuf> {
    // Runtime tools can change their working directory. Resolve against the
    // caller's directory once, without following links or requiring the cache
    // to exist; the existing cache checks still reject symlinks.
    std::path::absolute(path).context("could not resolve the cache directory")
}
