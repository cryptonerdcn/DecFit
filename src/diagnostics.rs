//! Stable recovery guidance from typed checks, without guessing from error text.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fmt;

use crate::config::AppConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    PortInUse,
    RuntimeMissing,
    RuntimeIntegrity,
    RuntimeIncompatible,
    UnsupportedPlatform,
    UnsupportedDevice,
    UnsupportedBinding,
    InsufficientDisk,
    InsufficientMemory,
    InsufficientTotalMemory,
    CacheNotWritable,
    CacheIncomplete,
    AssetUnavailable,
    OperationBusy,
    Cancelled,
    RequestBusy,
    QueueTimeout,
    RequestTimeout,
    ServiceDegraded,
    Unknown,
}

impl Fault {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PortInUse => "port_in_use",
            Self::RuntimeMissing => "runtime_missing",
            Self::RuntimeIntegrity => "runtime_integrity",
            Self::RuntimeIncompatible => "runtime_incompatible",
            Self::UnsupportedPlatform => "unsupported_platform",
            Self::UnsupportedDevice => "unsupported_device",
            Self::UnsupportedBinding => "unsupported_binding",
            Self::InsufficientDisk => "insufficient_disk",
            Self::InsufficientMemory => "insufficient_memory",
            Self::InsufficientTotalMemory => "insufficient_total_memory",
            Self::CacheNotWritable => "cache_not_writable",
            Self::CacheIncomplete => "cache_incomplete",
            Self::AssetUnavailable => "asset_unavailable",
            Self::OperationBusy => "operation_busy",
            Self::Cancelled => "cancelled",
            Self::RequestBusy => "request_busy",
            Self::QueueTimeout => "queue_timeout",
            Self::RequestTimeout => "request_timeout",
            Self::ServiceDegraded => "service_degraded",
            Self::Unknown => "unknown",
        }
    }

    fn guidance(self) -> (Option<bool>, &'static str, &'static str) {
        match self {
            Self::PortInUse => (
                Some(false),
                "Choose a free --port and run the same command. Do not stop an unowned process.",
                "none",
            ),
            Self::RuntimeMissing => (
                Some(true),
                "Run decfit up with the same model, device, cache and port options, with network access. If the bundled runtime is missing, use the complete matching precompiled package.",
                "selected_managed_runtime",
            ),
            Self::RuntimeIntegrity => (
                Some(true),
                "Run decfit up with the same model, device, cache and port options. It verifies pinned files and retains other models. If the bundled archive is damaged, reinstall the complete matching package.",
                "selected_managed_runtime",
            ),
            Self::RuntimeIncompatible => (
                Some(false),
                "Check decfit doctor and use a precompiled package and backend verified for this OS, architecture and system ABI. Do not install build tools as a workaround.",
                "matching_precompiled_package",
            ),
            Self::UnsupportedPlatform => (
                Some(false),
                "Use a binding and precompiled package verified for this OS and architecture. See decfit recommend and the support matrix.",
                "none",
            ),
            Self::UnsupportedBinding => (
                Some(false),
                "Choose an integrated READY binding in decfit recommend. Research candidates need separate integration and real acceptance before installation.",
                "none",
            ),
            Self::UnsupportedDevice => (
                Some(false),
                "Choose a device verified for this binding in decfit recommend. CPU is available only where that binding supports it.",
                "none",
            ),
            Self::InsufficientDisk => (
                Some(false),
                "Free space on the cache volume or select another --cache-dir, then retry. Keep other models and valid downloads.",
                "none",
            ),
            Self::InsufficientMemory => (
                Some(false),
                "Release available memory or choose a smaller verified model, then retry. Actual peak use is unknown unless separately measured.",
                "none",
            ),
            Self::InsufficientTotalMemory => (
                Some(false),
                "Choose a smaller verified model whose RAM admission gate fits this host, or use a host with more total RAM. Closing applications does not increase total RAM.",
                "none",
            ),
            Self::CacheNotWritable => (
                Some(false),
                "Choose a writable --cache-dir or correct its access permissions, then retry. Do not remove unrelated cache files.",
                "none",
            ),
            Self::CacheIncomplete => (
                Some(true),
                "Run the same decfit up command with network access and without --offline. Verified files and usable partial downloads are reused.",
                "selected_managed_assets",
            ),
            Self::AssetUnavailable => (
                Some(false),
                "Retry when the pinned source serves the file again. If a verified runtime kit contains the missing file, use decfit import-offline. DecFit reuses valid cached assets.",
                "selected_managed_assets",
            ),
            Self::OperationBusy => (
                Some(true),
                "Wait for the operation using this cache to finish, then retry. Do not remove its lock or stop an unowned process.",
                "none",
            ),
            Self::Cancelled => (
                Some(true),
                "Press Enter or run the same command to resume. Verified assets and usable partial downloads are retained.",
                "none",
            ),
            Self::RequestBusy | Self::QueueTimeout => (
                Some(true),
                "Retry the request after the current work completes, or reduce concurrent requests. This response alone does not mean that model health is degraded.",
                "none",
            ),
            Self::RequestTimeout => (
                Some(true),
                "Check /health before retrying. Reduce concurrent work; if health is degraded, run the same decfit up command to restart the owned service.",
                "none",
            ),
            Self::ServiceDegraded => (
                Some(false),
                "Run the same decfit up command to restart the owned service, then repeat a real task request. If it fails again, inspect the operation and server logs.",
                "owned_service",
            ),
            Self::Unknown => (
                None,
                "Inspect the recorded error and operation log, then run decfit doctor with the same options. The cause and a safe automatic repair are not established.",
                "unknown",
            ),
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl std::error::Error for Fault {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub stage: String,
    pub model_id: Option<String>,
    pub retryable: Option<bool>,
    pub message: String,
    pub next_action: String,
    pub repair_scope: String,
}

impl Diagnostic {
    pub fn new(fault: Fault, message: impl Into<String>, stage: &str, model: Option<&str>) -> Self {
        let (retryable, action, scope) = fault.guidance();
        Self {
            code: fault.as_str().into(),
            stage: stage.into(),
            model_id: model.map(str::to_owned),
            retryable,
            message: message.into(),
            next_action: action.into(),
            repair_scope: scope.into(),
        }
    }
}

pub fn error(fault: Fault, message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(fault).context(message.into())
}

/// Keep worker text inert and bounded before it reaches health, logs or a UI.
pub fn bounded_worker_diagnostic(text: &str, max_bytes: usize) -> String {
    if max_bytes == 0 {
        return String::new();
    }
    let mut output = String::with_capacity(text.len().min(max_bytes));
    let mut truncated = false;
    for character in text.chars() {
        let character = match character {
            '\n' | '\r' | '\t' => ' ',
            character if character.is_control() => continue,
            character => character,
        };
        if output.len() + character.len_utf8() > max_bytes {
            truncated = true;
            break;
        }
        output.push(character);
    }
    if truncated {
        const MARKER: &str = " [truncated]";
        if max_bytes < MARKER.len() {
            return MARKER[..max_bytes].to_owned();
        }
        while output.len() + MARKER.len() > max_bytes {
            output.pop();
        }
        output.push_str(MARKER);
    }
    output
}

pub fn from_error(error: &anyhow::Error, stage: &str, model: Option<&str>) -> Diagnostic {
    let fault = error.downcast_ref::<Fault>().copied().unwrap_or_else(|| {
        // These OS error kinds state a fact. NotFound or a message that says
        // "memory" does not identify which asset or resource check failed.
        match error
            .downcast_ref::<std::io::Error>()
            .map(std::io::Error::kind)
        {
            Some(std::io::ErrorKind::AddrInUse) => Fault::PortInUse,
            Some(std::io::ErrorKind::StorageFull) => Fault::InsufficientDisk,
            Some(std::io::ErrorKind::OutOfMemory) => Fault::InsufficientMemory,
            _ => Fault::Unknown,
        }
    });
    Diagnostic::new(fault, format!("{error:#}"), stage, model)
}

/// Use the registry's explicit platform/device scope for selected-model doctor checks.
fn selected_scope(config: &AppConfig) -> Result<()> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    if !matches!(
        (os, arch),
        ("macos", "aarch64") | ("windows", "x86_64") | ("linux", "x86_64")
    ) {
        return Err(error(
            Fault::UnsupportedPlatform,
            format!("no verified product binding for {os}/{arch}"),
        ));
    }
    let binding = crate::catalog::binding(&config.model).ok_or_else(|| {
        error(
            Fault::UnsupportedBinding,
            "model is absent from the binding registry",
        )
    })?;
    let devices = binding.devices.integrated_for_os(os);
    if devices.is_empty() {
        return Err(error(
            Fault::UnsupportedBinding,
            format!("no integrated {os} binding for {}", config.model),
        ));
    }
    if !devices.contains(&config.device.as_str()) {
        return Err(error(
            Fault::UnsupportedDevice,
            format!(
                "{} has no verified {} route on {os}",
                config.model,
                config.device.as_str()
            ),
        ));
    }
    Ok(())
}

/// Re-run the source package/system gate without requiring an installed model.
/// This preserves the cause when the catalog's structured admission gate is REVIEW.
pub fn admission_runtime(config: &AppConfig) -> Result<()> {
    binding_runtime_admission(config)?;
    if crate::cache::is_native_server(&config.model) {
        crate::runtime::native_server::requirements()
            .map_err(|error| error.context(Fault::RuntimeIncompatible))?;
    }
    #[cfg(windows)]
    crate::runtime::windows::bundle()?;
    if crate::cache::is_onnx(&config.model) {
        crate::runtime::onnx::OnnxRuntimeManager::platform_check()
            .map_err(|error| error.context(Fault::RuntimeIncompatible))?;
    }
    #[cfg(target_os = "linux")]
    if !crate::cache::is_onnx(&config.model) {
        crate::platform::linux::requirements((2, 34), true)
            .map_err(|error| error.context(Fault::RuntimeIncompatible))?;
    }
    Ok(())
}

pub fn binding_runtime_admission(config: &AppConfig) -> Result<()> {
    binding_device_runtime_admission_for(
        std::env::consts::OS,
        &config.model,
        config.device.as_str(),
        config.isolation,
    )?;
    crate::worker_sandbox::require_supported_for(config.isolation)
        .map_err(|e| e.context(Fault::RuntimeIncompatible))?;
    Ok(())
}

pub fn binding_device_runtime_admission(os: &str, model: &str, device: &str) -> Result<()> {
    binding_device_runtime_admission_for(os, model, device, crate::config::IsolationMode::Managed)
}

pub fn binding_device_runtime_admission_for(
    os: &str,
    model: &str,
    device: &str,
    isolation: crate::config::IsolationMode,
) -> Result<()> {
    if let Some(reason) =
        crate::catalog::binding_device_runtime_review_reason_for(os, model, device, isolation)
    {
        return Err(error(Fault::RuntimeIncompatible, reason));
    }
    Ok(())
}

/// Read-only selected-model checks. This never installs, removes or starts a service.
pub fn doctor(config: &AppConfig) -> Vec<Diagnostic> {
    if let Err(error) = selected_scope(config) {
        return vec![from_error(&error, "preflight", Some(&config.model))];
    }
    let mut report = Vec::new();
    let manifest = match crate::cache::ModelManifest::for_id(&config.model) {
        Ok(manifest) => manifest,
        Err(cause) => {
            return vec![from_error(&cause, "model_check", Some(&config.model))];
        }
    };
    let check = || -> Result<()> {
        for path in [
            config.cache_dir.clone(),
            config.cache_dir.join("models"),
            config.cache_dir.join("models").join(&config.model),
        ] {
            crate::cache::reject_symlink(&path)?;
        }
        let root = config
            .cache_dir
            .join("models")
            .join(&config.model)
            .join(&manifest.revision);
        crate::cache::reject_symlink(&root)?;
        for asset in &manifest.assets {
            crate::cache::reject_symlink(&root.join(&asset.name))?;
            crate::cache::validate_asset(&root.join(&asset.name), asset)
                .map_err(|cause| cause.context(Fault::CacheIncomplete))?;
        }
        Ok(())
    };
    if let Err(error) = check() {
        report.push(from_error(&error, "model_check", Some(&config.model)));
    }
    if let Err(error) = admission_runtime(config) {
        report.push(from_error(&error, "runtime_check", Some(&config.model)));
        return report;
    }
    let runtime: Result<()> = if config.model == crate::cache::COREML_MULTILINGUAL_ID {
        crate::runtime::coreml::CoreMlRuntimeManager::new(config).and_then(|m| m.check())
    } else if config.model == crate::cache::GUTSY_CPU_ID {
        crate::runtime::native_gutsy::GutsyRuntimeManager::new(config)
            .and_then(|m| m.library().map(|_| ()))
    } else if crate::cache::is_decider(&config.model) {
        crate::runtime::native_decider::NativeDeciderRuntimeManager::new(config)
            .and_then(|m| m.library().map(|_| ()))
    } else if crate::cache::is_native_server(&config.model) {
        crate::runtime::native_server::NativeServerRuntimeManager::new(config)
            .executable()
            .map(|_| ())
    } else if crate::cache::is_onnx(&config.model) {
        crate::runtime::onnx::OnnxRuntimeManager::new().and_then(|m| m.check())
    } else if crate::cache::is_community(&config.model) {
        crate::runtime::community::CommunityRuntimeManager::new(config).and_then(|m| m.check())
    } else {
        crate::runtime::RuntimeManager::new(config)
            .resolve_library_path_for(config.device)
            .map(|_| ())
    };
    if let Err(error) = runtime {
        report.push(from_error(&error, "runtime_check", Some(&config.model)));
    }
    report
}
