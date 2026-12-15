//! Managed model operations shared by CLI, TUI and local evidence callers.
//! This layer owns deployment and service state; it does not parse CLI or render TUI.
use crate::cache::{
    COREML_MULTILINGUAL_ID, CacheManager, KEV_4B_MLX_ID, KEV_MLX_ID, MODEL_ID, ModelManifest,
    VISION_MPS_ID, VON_MPS_ID,
};
use crate::catalog::{Adapter, ExecutionSpec, RuntimeOwner};
use crate::config::{AppConfig, Device, IsolationMode};
use crate::runtime::{
    RuntimeManager, community::CommunityRuntimeManager, coreml::CoreMlRuntimeManager,
    native_decider::NativeDeciderRuntimeManager, onnx::OnnxRuntimeManager,
};
use crate::{
    api, auth, benchmark, cache, catalog, diagnostics, execution, hardware, integrity, local_tls,
    models, operation, platform, process_env, process_identity, runtime, safe_fs, service,
    task_evidence, tasks, worker_sandbox,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::net::TcpListener;

macro_rules! op_println { ($($arg:tt)*) => { crate::operation::message(format!($($arg)*)) }; }

const BENCHMARK_ID: &str = "three-question-v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ManagedServer {
    #[serde(default)]
    pub(crate) isolation: IsolationMode,
    pub(crate) pid: u32,
    pub(crate) port: u16,
    pub(crate) model: String,
    #[serde(default)]
    pub(crate) device: String,
    pub(crate) executable: PathBuf,
    #[serde(default)]
    pub(crate) binary_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) created_time: Option<u64>,
    #[cfg(unix)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) service_identity: Option<process_identity::ServiceIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) operation_log: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
struct VerifiedTicket {
    #[serde(default)]
    service_control: Option<String>,
    model: String,
    revision: String,
    parent_pid: u32,
    created_secs: u64,
}

pub(crate) fn executable_sha256() -> Result<String> {
    let executable = std::env::current_exe()?;
    integrity::file_sha256(&executable)
}

pub(crate) fn require_supported(config: &AppConfig) -> Result<ModelManifest> {
    diagnostics::binding_runtime_admission(config)?;
    macro_rules! refuse {
        ($fault:ident, $($arg:tt)*) => { return Err(diagnostics::error(diagnostics::Fault::$fault, format!($($arg)*))) };
    }
    let hardware = hardware::detect(&config.cache_dir);
    if config.model == cache::GUTSY_CPU_ID && !hardware.is_windows_x64() {
        refuse!(
            UnsupportedPlatform,
            "Gutsy first route requires Windows x86_64 CPU"
        );
    }

    if !hardware.is_apple_silicon() && !hardware.is_windows_x64() && !hardware.is_linux_x64() {
        refuse!(
            UnsupportedPlatform,
            "inference requires a verified macOS Apple Silicon, Windows x86_64 or Linux x86_64 binding; this platform is mock-only"
        )
    }
    let Some(binding) = catalog::binding(&config.model)
        .filter(|binding| !binding.devices.integrated_for_os(hardware.os).is_empty())
    else {
        if hardware.is_apple_silicon() {
            refuse!(
                UnsupportedBinding,
                "model {} has no integrated native binding yet",
                config.model
            );
        }
        let os = if hardware.is_windows_x64() {
            "Windows"
        } else {
            "Linux"
        };
        refuse!(
            UnsupportedBinding,
            "this model has no accepted {os} binding: {}",
            config.model
        );
    };
    let devices = binding.devices.integrated_for_os(hardware.os);
    if !devices.contains(&config.device.as_str()) {
        let reason = if hardware.is_apple_silicon() {
            match devices {
                ["cpu"] if config.model == COREML_MULTILINGUAL_ID => format!(
                    "{} currently requires --device cpu; Core ML GPU placement has not been verified",
                    config.model
                ),
                ["cpu"] => format!(
                    "{} requires --device cpu; Metal placement is not yet verified",
                    config.model
                ),
                ["metal"] => format!(
                    "{} requires --device metal; this binding uses a fixed Apple GPU backend",
                    config.model
                ),
                _ => "this macOS development build supports CPU and Metal only".into(),
            }
        } else {
            let binding = if hardware.is_windows_x64() {
                "Windows"
            } else {
                "Linux native"
            };
            format!(
                "this {binding} binding is not integrated for {} / {}; choose a verified CPU binding",
                config.model,
                config.device.as_str()
            )
        };
        refuse!(UnsupportedDevice, "{reason}");
    }
    if config.device == Device::Cuda && hardware.gpu_devices.is_empty() {
        refuse!(
            UnsupportedDevice,
            "CUDA needs an available NVIDIA driver; no GPU was detected"
        );
    }
    if cache::is_onnx(&config.model) {
        OnnxRuntimeManager::platform_check()
            .map_err(|error| error.context(diagnostics::Fault::RuntimeIncompatible))?;
    }
    if cache::is_native_server(&config.model) {
        runtime::native_server::requirements()
            .map_err(|error| error.context(diagnostics::Fault::RuntimeIncompatible))?;
    }
    #[cfg(target_os = "linux")]
    {
        platform::linux::threads()?;
        if !cache::is_onnx(&config.model) {
            platform::linux::requirements((2, 34), true)
                .map_err(|error| error.context(diagnostics::Fault::RuntimeIncompatible))?;
        }
    }
    let (candidate, manifest) = catalog::candidate(binding, &hardware, config.isolation);
    if !candidate.compatible {
        if hardware
            .memory_gib
            .zip(candidate.minimum_memory_gib)
            .is_some_and(|(available, required)| available < required)
        {
            refuse!(InsufficientTotalMemory, "{}", candidate.reason);
        }
        if hardware
            .disk_free_gib
            .is_some_and(|available| available < candidate.minimum_disk_gib)
        {
            refuse!(InsufficientDisk, "{}", candidate.reason);
        }
        diagnostics::admission_runtime(config)?;
        bail!("{}", candidate.reason)
    }
    manifest.context("model has no fixed asset manifest")
}

async fn check_model_install_space(
    cache_dir: &Path,
    manifest: &ModelManifest,
    runtime_bytes: u64,
    read_available: impl Fn() -> Result<u64>,
) -> Result<()> {
    let available = read_available()?;
    let required = |model_bytes: u64| model_bytes.saturating_mul(2).saturating_add(runtime_bytes);
    let total = manifest
        .assets
        .iter()
        .fold(0_u64, |bytes, asset| bytes.saturating_add(asset.size));
    if available >= required(total) {
        // Installation still verifies all pinned assets in the selected cache.
        return Ok(());
    }

    let root = cache_dir
        .join("models")
        .join(&manifest.id)
        .join(&manifest.revision);
    let mut missing = 0_u64;
    for asset in &manifest.assets {
        if cache::validate_asset_async(&root.join(&asset.name), asset)
            .await
            .is_err()
        {
            missing = missing.saturating_add(asset.size);
        }
    }
    // A scan can take long enough for available space to change.
    operation::require_space(read_available()?, required(missing))
}

pub(crate) async fn preflight(config: &AppConfig, manifest: &ModelManifest) -> Result<()> {
    cache::reject_symlink(&config.cache_dir)?;
    crate::safe_fs::create_private_dir_all(&config.cache_dir)?;
    let probe = config
        .cache_dir
        .join(format!(".write-probe-{}", std::process::id()));
    let file =
        crate::safe_fs::create_new_private(&probe).context("cache directory is not writable")?;
    drop(file);
    fs::remove_file(probe)?;
    let runtime_gib = if cache::is_onnx(&config.model) {
        0
    } else if cache::is_linux_community(&config.model) {
        8
    } else if matches!(
        config.model.as_str(),
        VON_MPS_ID | KEV_MLX_ID | KEV_4B_MLX_ID | VISION_MPS_ID
    ) {
        8
    } else if cache::is_decider(&config.model) {
        6
    } else if config.model == COREML_MULTILINGUAL_ID {
        4
    } else {
        1
    };
    check_model_install_space(
        &config.cache_dir,
        manifest,
        runtime_gib * 1024 * 1024 * 1024,
        || operation::disk_available(&config.cache_dir),
    )
    .await?;
    if port_occupied(config.port).await {
        let ours = match read_server(&config.cache_dir.join("server.json"))? {
            Some(state) => state.port == config.port && owned_process(&state, &config.cache_dir)?,
            None => false,
        };
        if !ours {
            return Err(diagnostics::error(
                diagnostics::Fault::PortInUse,
                format!(
                    "port {} is occupied by another process; use --port to choose a free port",
                    config.port
                ),
            ));
        }
    }
    Ok(())
}

pub(crate) async fn install(config: &AppConfig) -> Result<()> {
    let manifest = require_supported(config)?;
    install_after_support_check(config, manifest).await
}

fn execution_spec(config: &AppConfig) -> Result<ExecutionSpec> {
    catalog::binding(&config.model)
        .and_then(catalog::BindingSpec::execution)
        .context("model has no integrated execution adapter")
}

fn cached_execution(config: &AppConfig, uses: impl Fn(ExecutionSpec) -> bool) -> bool {
    catalog::bindings().any(|binding| {
        binding.execution().is_some_and(&uses)
            && config.cache_dir.join("models").join(binding.id).exists()
    })
}

// The caller supplies the fixed manifest for this deployment.
async fn install_after_support_check(config: &AppConfig, manifest: ModelManifest) -> Result<()> {
    preflight(config, &manifest).await?;
    let execution = execution_spec(config)?;
    let prepared_python = match execution.runtime_owner {
        RuntimeOwner::Onnx => {
            operation::stage("runtime", "Checking the packaged ONNX CPU runtime");
            OnnxRuntimeManager::new()?.check()?;
            None
        }
        owner if cfg!(target_os = "linux") => {
            operation::stage(
                "runtime",
                "Checking pinned Linux runtime and ABI before model download",
            );
            match owner {
                RuntimeOwner::NativeServer => {
                    runtime::native_server::NativeServerRuntimeManager::new(config)
                        .ensure(config.offline)
                        .await?;
                    None
                }
                RuntimeOwner::PythonModel(_) => Some(
                    CommunityRuntimeManager::new(config)?
                        .ensure_verified(config.offline)
                        .await?,
                ),
                _ => {
                    RuntimeManager::new(config)
                        .ensure(Device::Cpu, config.offline)
                        .await?;
                    None
                }
            }
        }
        _ => None,
    };
    operation::stage("model_download", "Checking pinned model assets");
    let bytes: u64 = manifest.assets.iter().map(|asset| asset.size).sum();
    op_println!(
        "Downloading/checking pinned {} assets ({} MiB)...",
        config.model,
        bytes / 1024 / 1024
    );
    let root = CacheManager::new(config)?
        .ensure_manifest(manifest, config.offline)
        .await?;
    op_println!("Model assets verified at {}", root.display());

    match execution.adapter {
        Adapter::NativeServer if !cfg!(target_os = "linux") => {
            operation::stage("runtime", "Preparing fixed native decision server");
            runtime::native_server::NativeServerRuntimeManager::new(config)
                .ensure(config.offline)
                .await?;
        }
        Adapter::NativeServer
        | Adapter::OnnxSpecialist
        | Adapter::Decima
        | Adapter::Coba
        | Adapter::Vela => {}
        Adapter::CoreMl => {
            op_println!("Provisioning pinned Core ML Python runtime...");
            let manager = CoreMlRuntimeManager::new(config)?;
            operation::stage(
                "runtime",
                "Preparing versioned runtime; subprocess output is in the operation log",
            );
            manager.ensure(config.offline).await?;
            let info = manager.info();
            op_println!("Runtime: {} ({})", info.runtime, info.source);
        }
        Adapter::Gutsy => {
            operation::stage("runtime", "Preparing fixed Gutsy native CPU runtime");
            runtime::native_gutsy::GutsyRuntimeManager::new(config)?
                .ensure()
                .await?;
        }
        Adapter::Decider => {
            operation::stage("runtime", "Preparing pinned native Decider runtime");
            let info = NativeDeciderRuntimeManager::new(config)?.ensure().await?;
            op_println!("Runtime: {}", info.runtime);
        }
        Adapter::Python => {
            op_println!("Provisioning pinned {} Python runtime...", config.model);
            let manager = CommunityRuntimeManager::new(config)?;
            operation::stage(
                "runtime",
                "Preparing versioned runtime; subprocess output is in the operation log",
            );
            if let Some(verified) = prepared_python {
                ensure!(
                    manager.worker_path().parent() == Some(verified.root()),
                    "Python activation changed during preparation; retry installation"
                );
            } else {
                manager.ensure_verified(config.offline).await?;
            }
            op_println!("Runtime: {}", manager.info(config.device.as_str()).runtime);
        }
        Adapter::Laya => {
            op_println!("Provisioning pinned llama.cpp encoder runtime...");
            let runtime = RuntimeManager::new(config);
            operation::stage("runtime", "Preparing pinned llama.cpp runtime");
            let (info, _) = runtime.ensure(config.device, config.offline).await?;
            op_println!("Runtime: {} ({})", info.runtime, info.source);
        }
    }
    Ok(())
}

pub(crate) async fn serve(config: AppConfig, verified_token: Option<&str>) -> Result<()> {
    require_supported(&config)?;
    auth::ensure_key(&config.cache_dir, config.port)?;
    let parent_verified = match verified_token {
        Some(token) => {
            let ticket = consume_verified_ticket(&config, token)?;
            #[cfg(target_os = "linux")]
            {
                ticket.service_control
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = ticket;
                Some(String::new())
            }
        }
        None => None,
    };
    #[cfg(target_os = "linux")]
    let _service_control = parent_verified
        .clone()
        .map(process_identity::ServiceControl::start)
        .transpose()?;
    let parent_verified = parent_verified.is_some();
    #[cfg(windows)]
    platform::windows_process::manage_current_service()?;
    let startup_lock = if parent_verified {
        None
    } else {
        Some(operation::OperationLock::acquire(&config.cache_dir)?)
    };
    let execution = execution_spec(&config)?;
    let service: Arc<dyn service::DecisionModel> = if execution.adapter == Adapter::NativeServer {
        let cache = CacheManager::new(&config)?;
        let root = if parent_verified {
            cache.model_root(&config.model)?
        } else {
            cache
                .ensure_manifest(ModelManifest::for_id(&config.model)?, config.offline)
                .await?
        };
        runtime::native_server::NativeServerRuntimeManager::new(&config)
            .ensure(config.offline)
            .await?;
        models::native_server::NativeServerService::load(&config, root)?
    } else if execution.adapter == Adapter::CoreMl {
        let cache = CacheManager::new(&config)?;
        let root = if parent_verified {
            cache.model_root(&config.model)?
        } else {
            cache.ensure_coreml_model(config.offline).await?
        };
        let verified = CoreMlRuntimeManager::new(&config)?
            .ensure_verified(config.offline)
            .await?;
        service::CoreMlService::load_verified(&config, root, &verified)?
    } else if execution.runtime_owner == RuntimeOwner::Onnx {
        if !parent_verified {
            OnnxRuntimeManager::new()?.check()?;
        }
        let cache = CacheManager::new(&config)?;
        let root = if parent_verified {
            cache.model_root(&config.model)?
        } else {
            cache
                .ensure_manifest(ModelManifest::for_id(&config.model)?, config.offline)
                .await?
        };
        if config.isolation == IsolationMode::Require {
            worker_sandbox::inference::IsolatedModel::load(
                &config,
                root,
                OnnxRuntimeManager::new()?.directory().to_owned(),
            )?
        } else if parent_verified {
            execution::load_managed_up_direct(&config, root)?
        } else {
            execution::load_direct(&config, root)?
        }
    } else if matches!(
        execution.adapter,
        Adapter::Decider | Adapter::Gutsy | Adapter::Python
    ) {
        let cache = CacheManager::new(&config)?;
        let root = if parent_verified {
            cache.model_root(&config.model)?
        } else {
            cache
                .ensure_community_model(&config.model, config.offline)
                .await?
        };
        use service::VerifiedCommunityRuntime::{Native, Python};
        let verified = if execution.adapter == Adapter::Gutsy {
            Native(
                runtime::native_gutsy::GutsyRuntimeManager::new(&config)?
                    .ensure()
                    .await?,
            )
        } else if execution.adapter == Adapter::Decider {
            Native(NativeDeciderRuntimeManager::new(&config)?.ensure().await?)
        } else {
            Python(Some(
                CommunityRuntimeManager::new(&config)?
                    .ensure_verified(config.offline)
                    .await?,
            ))
        };
        service::CommunityService::load_verified(&config, root, verified)?
    } else {
        let cache = CacheManager::new(&config)?;
        let paths = if parent_verified {
            cache.model_paths(&config.model)?
        } else {
            cache.ensure_model(&config.model, config.offline).await?
        };
        let (runtime, _) = RuntimeManager::new(&config)
            .ensure(config.device, config.offline)
            .await?;
        if config.isolation == IsolationMode::Require {
            worker_sandbox::inference::IsolatedModel::load(
                &config,
                paths.root,
                runtime.native_read_root()?,
            )?
        } else {
            execution::load_direct(&config, paths.root)?
        }
    };
    drop(startup_lock);
    let address: SocketAddr = format!("127.0.0.1:{}", config.port).parse()?;
    let listener = TcpListener::bind(address)
        .await
        .context("binding loopback API port")?;
    let tls = local_tls::ensure_identity(&config.cache_dir, config.port)?;
    println!("DecFit serving {} at https://{address}", config.model);
    local_tls::Listener::new(listener, tls)
        .serve(
            api::router_with_isolation(
                service,
                auth::Access::for_cache(&config.cache_dir, config.port)?,
                config.isolation,
            ),
            async {
                #[cfg(unix)]
                {
                    let mut signal =
                        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                            .expect("SIGTERM handler");
                    tokio::select! { _ = signal.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
                }
                #[cfg(not(unix))]
                {
                    let _ = tokio::signal::ctrl_c().await;
                }
            },
        )
        .await
        .context("serving local API")
}

pub(crate) async fn up(config: &AppConfig) -> Result<()> {
    let manifest = require_supported(config)?;
    let state_path = config.cache_dir.join("server.json");
    let previous = read_server(&state_path)?;
    let running = match previous.as_ref() {
        Some(state) if owned_process(state, &config.cache_dir)? => Some(state),
        Some(state) => {
            ensure_record_inactive(state)?;
            None
        }
        None => None,
    };
    auth::ensure_key(&config.cache_dir, config.port)?;
    let binary_sha256 = executable_sha256()?;
    if let Some(state) = running
        && state.port == config.port
        && state.model == config.model
        && state.device == config.device.as_str()
        && state.isolation == config.isolation
        && state.binary_sha256.as_deref() == Some(binary_sha256.as_str())
        && healthy(&config.cache_dir, state.port, &state.model)
            .await
            .is_ok()
    {
        let device = smoke(&config.cache_dir, state.port, &state.model).await?;
        if device == config.device.as_str() {
            op_println!("DecFit is already running on port {}", state.port);
            print_ready(config, state.port, &state.model, &device);
            return Ok(());
        }
    }
    install_after_support_check(config, manifest).await?;
    crate::safe_fs::create_private_dir_all(&config.cache_dir)?;
    let mut releasing_port = false;
    if let Some(state) = read_server(&state_path)? {
        if owned_process(&state, &config.cache_dir)? {
            if state.port == config.port
                && state.model == config.model
                && state.device == config.device.as_str()
                && state.isolation == config.isolation
                && state.binary_sha256.as_deref() == Some(binary_sha256.as_str())
                && healthy(&config.cache_dir, state.port, &state.model)
                    .await
                    .is_ok()
            {
                op_println!("DecFit is already running on port {}", state.port);
                let device = smoke(&config.cache_dir, state.port, &state.model).await?;
                if device != config.device.as_str() {
                    bail!(
                        "requested {} but actual device is {}",
                        config.device.as_str(),
                        device
                    )
                }
                print_ready(config, state.port, &state.model, &device);
                return Ok(());
            }
            op_println!("Restarting the existing DecFit server for the requested configuration...");
            releasing_port = state.port == config.port;
            stop(config)?;
        } else {
            ensure_record_inactive(&state)?;
            fs::remove_file(&state_path)?;
        }
    }
    if releasing_port {
        for _ in 0..50 {
            if !port_occupied(config.port).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    if port_occupied(config.port).await {
        return Err(diagnostics::error(
            diagnostics::Fault::PortInUse,
            format!(
                "port {} is occupied by another process; use --port to choose a free port",
                config.port
            ),
        ));
    }
    operation::stage("start", "Starting managed local API");
    let (verified_token, ticket_path) = create_verified_ticket(config)?;
    #[cfg(target_os = "linux")]
    let service_control =
        serde_json::from_slice::<VerifiedTicket>(&crate::safe_fs::read_private(&ticket_path)?)?
            .service_control
            .context("service launch control identity is missing")?;
    let mut launch = LaunchGuard {
        child: None,
        state: state_path.clone(),
        ticket: ticket_path.clone(),
        armed: true,
    };
    let exe = std::env::current_exe()?.canonicalize()?;
    let log_path = config.cache_dir.join("decfit-server.log");
    let log = crate::safe_fs::open_private_append(&log_path)?;
    let mut command = ProcessCommand::new(&exe);
    crate::process_env::apply(&mut command);
    command
        .arg("--cache-dir")
        .arg(&config.cache_dir)
        .arg("--model")
        .arg(&config.model)
        .arg("--port")
        .arg(config.port.to_string())
        .arg("--device")
        .arg(config.device.as_str())
        .arg("--isolation")
        .arg(config.isolation.as_str())
        .arg("--offline")
        .arg("serve")
        .arg("--verified-token")
        .arg(&verified_token)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    #[cfg(windows)]
    platform::windows_process::prevent_stdio_inheritance()?;
    launch.child = Some(
        operation::GroupChild::spawn_background(&mut command).context("starting DecFit service")?,
    );
    let child = launch.child.as_mut().expect("owned service launch");
    let state = ManagedServer {
        isolation: config.isolation,
        operation_log: operation::current_event().map(|event| event.log_path),
        pid: child.id(),
        port: config.port,
        model: config.model.clone(),
        device: config.device.as_str().to_owned(),
        executable: exe,
        binary_sha256: Some(binary_sha256),
        #[cfg(target_os = "macos")]
        service_identity: Some(process_identity::ServiceIdentity::capture_child(
            child.id(),
        )?),
        #[cfg(target_os = "linux")]
        service_identity: Some(process_identity::ServiceIdentity::capture_control_child(
            child.id(),
            &service_control,
        )?),
        #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
        service_identity: Some(process_identity::ServiceIdentity::capture_child(
            child.id(),
        )?),
        created_time: {
            #[cfg(windows)]
            {
                Some(platform::windows_process::created_time(child.id())?)
            }
            #[cfg(not(windows))]
            {
                None
            }
        },
    };
    write_json(&state_path, &state)?;
    let deadline = Instant::now()
        + Duration::from_secs(if cache::is_community(&config.model) {
            300
        } else {
            120
        });
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    let early_probe_until = Instant::now() + Duration::from_secs(2);
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    let mut confirmed_healthy = false;
    while Instant::now() < deadline {
        if healthy(&config.cache_dir, state.port, &state.model)
            .await
            .is_ok()
        {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            {
                confirmed_healthy = true;
            }
            operation::stage(
                "inference",
                "Checking model task inference and execution device",
            );
            match startup_smoke(&config.cache_dir, state.port, &state.model, deadline).await {
                Ok(Some(device)) if device == config.device.as_str() => {
                    let _ = fs::remove_file(&ticket_path);
                    child.preserve()?;
                    launch.armed = false;
                    print_ready(config, state.port, &state.model, &device);
                    return Ok(());
                }
                Ok(Some(device)) => {
                    let _ = fs::remove_file(&ticket_path);
                    let _ = fs::remove_file(&state_path);
                    bail!(
                        "requested {} but actual device is {}",
                        config.device.as_str(),
                        device
                    )
                }
                Ok(None) => {
                    operation::stage(
                        "inference",
                        "Model is busy; waiting within the startup deadline",
                    );
                }
                Err(error) => {
                    let _ = fs::remove_file(&ticket_path);
                    let _ = fs::remove_file(&state_path);
                    return Err(error).context("model loaded but task inference check failed");
                }
            }
        }
        if child.try_wait()?.is_some() {
            let _ = fs::remove_file(&ticket_path);
            let _ = fs::remove_file(&state_path);
            bail!(
                "server exited during startup; inspect {}",
                log_path.display()
            )
        }
        let probe_interval = Duration::from_millis(500);
        // A newly launched Mac service usually becomes ready inside this
        // window. After authenticated health the existing busy cadence applies.
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let probe_interval = if !confirmed_healthy && Instant::now() < early_probe_until {
            Duration::from_millis(100)
        } else {
            probe_interval
        };
        tokio::time::sleep(probe_interval).await;
    }
    let _ = fs::remove_file(&ticket_path);
    let _ = fs::remove_file(&state_path);
    bail!(
        "server did not become healthy within its startup deadline; inspect {}",
        log_path.display()
    )
}

struct LaunchGuard {
    child: Option<operation::GroupChild>,
    state: PathBuf,
    ticket: PathBuf,
    armed: bool,
}
impl Drop for LaunchGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.state);
            let _ = fs::remove_file(&self.ticket);
        }
    }
}

fn create_verified_ticket(config: &AppConfig) -> Result<(String, PathBuf)> {
    crate::safe_fs::create_private_dir_all(&config.cache_dir)?;
    let manifest = ModelManifest::for_id(&config.model)?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random)
        .map_err(|e| anyhow::anyhow!("secure launch randomness is unavailable: {e}"))?;
    let token = hex::encode(random);
    let path = config.cache_dir.join(format!("verified-{token}.json"));
    let created_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    write_json(
        &path,
        &VerifiedTicket {
            service_control: if cfg!(target_os = "linux") {
                Some(auth::random_token()?)
            } else {
                None
            },
            model: config.model.clone(),
            revision: manifest.revision,
            parent_pid: std::process::id(),
            created_secs,
        },
    )?;
    Ok((token, path))
}

fn consume_verified_ticket(config: &AppConfig, token: &str) -> Result<VerifiedTicket> {
    if token.len() != 32 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("invalid verified asset token")
    }
    let path = config.cache_dir.join(format!("verified-{token}.json"));
    cache::reject_symlink(&path)?;
    let bytes = fs::read(&path).context("verified asset ticket is missing")?;
    fs::remove_file(&path)?;
    let ticket: VerifiedTicket = serde_json::from_slice(&bytes)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    #[cfg(unix)]
    let parent_pid = unsafe { libc::getppid() as u32 };
    #[cfg(windows)]
    let parent_pid = platform::windows_process::parent_pid(std::process::id())?;
    #[cfg(not(any(unix, windows)))]
    let parent_pid = 0;
    if ticket.model != config.model
        || ticket.revision != ModelManifest::for_id(&config.model)?.revision
        || ticket.parent_pid != parent_pid
        || now.saturating_sub(ticket.created_secs) > 300
        || ticket.created_secs > now
    {
        bail!("verified asset ticket does not match this service launch")
    }
    Ok(ticket)
}

pub(crate) async fn healthy(cache: &Path, port: u16, model: &str) -> Result<Value> {
    let client = auth::client(cache, port, Duration::from_secs(3)).await?;
    healthy_with_client(&client, port, model).await
}
async fn healthy_with_client(client: &auth::Client, port: u16, model: &str) -> Result<Value> {
    let response = tokio::time::timeout(
        Duration::from_secs(3),
        client
            .get(format!("https://127.0.0.1:{port}/health"))
            .send(),
    )
    .await
    .context("health request timed out")??;
    let value: Value = response.error_for_status()?.json().await?;
    if value["status"] != "ok" || value["model_id"] != model {
        bail!("health did not confirm model {model}: {value}")
    }
    if value["runtime"]["backend"] != "cpu"
        && value["runtime"]["backend"] != "metal"
        && !(cfg!(windows) && value["runtime"]["backend"] == "cuda")
    {
        bail!("actual execution device was not confirmed: {value}")
    }
    Ok(value)
}

pub(crate) async fn smoke(cache: &Path, port: u16, model: &str) -> Result<String> {
    let client = auth::client(cache, port, Duration::from_secs(180)).await?;
    verification_request_with_client(&client, port, model).await?;
    let health = healthy_with_client(&client, port, model).await?;
    Ok(health["runtime"]["backend"]
        .as_str()
        .unwrap_or("unknown")
        .to_owned())
}

// Only a newly launched service uses this retry classification. The caller
// keeps its original startup deadline, child checks and cancellable wait.
async fn startup_smoke(
    cache: &Path,
    port: u16,
    model: &str,
    deadline: Instant,
) -> Result<Option<String>> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    match tokio::time::timeout(remaining, smoke(cache, port, model)).await {
        Ok(Ok(device)) => Ok(Some(device)),
        Ok(Err(error))
            if error.downcast_ref::<diagnostics::Fault>()
                == Some(&diagnostics::Fault::RequestBusy) =>
        {
            Ok(None)
        }
        Ok(Err(error)) => Err(error),
        Err(_) => Err(diagnostics::error(
            diagnostics::Fault::RequestTimeout,
            "startup inference check exceeded the existing startup deadline",
        )),
    }
}

async fn verification_json(response: reqwest::Response) -> Result<Value> {
    let status = response.status();
    let value: Value = response
        .json()
        .await
        .with_context(|| format!("startup inference response HTTP {status} is not valid JSON"))?;
    if !status.is_success() {
        if status == reqwest::StatusCode::SERVICE_UNAVAILABLE
            && value["error"]["code"] == "model_unavailable"
            && value["diagnostic"]["code"] == "request_busy"
            && value["diagnostic"]["stage"] == "inference"
            && value["diagnostic"]["retryable"] == true
        {
            return Err(diagnostics::error(
                diagnostics::Fault::RequestBusy,
                format!("startup inference is busy: {value}"),
            ));
        }
        bail!("startup inference HTTP {status}: {value}")
    }
    Ok(value)
}

async fn verification_request(cache: &Path, port: u16, model: &str) -> Result<Value> {
    let client = auth::client(cache, port, Duration::from_secs(180)).await?;
    verification_request_with_client(&client, port, model).await
}
async fn verification_request_with_client(
    client: &auth::Client,
    port: u16,
    model: &str,
) -> Result<Value> {
    let capability = tasks::capabilities(model);
    if capability.endpoint == "/v1/systemone" {
        let typed = typed_request_with_client(client, port, model).await?;
        if let Some(endpoint) = capability.extraction_endpoint {
            let body = tasks::extract_example(model);
            let response = client
                .post(format!("https://127.0.0.1:{port}{endpoint}"))
                .json(&body)
                .send()
                .await?;
            let value = verification_json(response).await?;
            anyhow::ensure!(
                value["model"] == model,
                "extraction inference model differs"
            );
            benchmark::validate_extract_response(&body, &value)
                .context("extraction inference check failed")?;
        }
        return Ok(typed);
    }
    let response = client
        .post(format!(
            "https://127.0.0.1:{port}{}",
            tasks::capabilities(model).endpoint
        ))
        .json(&tasks::example(model))
        .send()
        .await?;
    let value = verification_json(response).await?;
    if model == VISION_MPS_ID {
        if value["model"] != model
            || value["choice"]["index"] != 0
            || value["probabilities"].as_array().map(Vec::len) != Some(3)
        {
            bail!("vision inference check failed: {value}")
        }
        return Ok(value);
    }
    if value["model"] != model
        || value["results"]
            .as_array()
            .is_none_or(|r| r.len() != 2 || r[0]["index"] != 0)
    {
        bail!("specialist inference check failed: {value}")
    }
    Ok(value)
}

async fn typed_request(cache: &Path, port: u16, model: &str) -> Result<Value> {
    let client = auth::client(cache, port, Duration::from_secs(180)).await?;
    typed_request_with_client(&client, port, model).await
}
async fn typed_request_with_client(client: &auth::Client, port: u16, model: &str) -> Result<Value> {
    let request = benchmark_request(model);
    let response = client
        .post(format!("https://127.0.0.1:{port}/v1/systemone"))
        .json(&request)
        .send()
        .await?;
    let value = verification_json(response).await?;
    if value["model"] != model || value["answers"].as_object().map(|a| a.len()) != Some(3) {
        bail!(
            "smoke response did not contain the selected model and all three typed answers: {value}"
        )
    }
    Ok(value)
}

pub(crate) fn benchmark_request(model: &str) -> Value {
    if tasks::capabilities(model).endpoint != "/v1/systemone" {
        return tasks::example(model);
    }
    json!({
        "model": model, "state": "The customer was charged twice and asks for a refund.",
        "questions": {
            "intent": {"type":"choice", "instructions":"What should happen next?", "criteria":{"refund":"Review duplicate charge", "other":"Route elsewhere"}},
            "urgent": {"type":"noul", "instructions":"Does this require immediate attention?"},
            "priority": {"type":"score", "instructions":"How urgent is this?", "criteria":["low", "medium", "high"]}
        }
    })
}

pub(crate) fn benchmark_request_sha256(model: &str) -> String {
    let mut request = benchmark_request(model);
    request.as_object_mut().unwrap().remove("model");
    hex::encode(Sha256::digest(serde_json::to_vec(&request).unwrap()))
}

fn print_ready(config: &AppConfig, port: u16, model: &str, device: &str) {
    let capabilities = tasks::capabilities(model);
    op_println!("Ready: https://127.0.0.1:{port}{}", capabilities.endpoint);
    op_println!("Isolation: {}", config.isolation.as_str());
    if model == cache::KEV_CPU_ID {
        op_println!("Model: {model}; backbone and pointer head: Torch FP32 CPU");
    } else if cache::is_kev(model) {
        op_println!("Model: {model}; backbone: MLX Metal; pointer head: CPU");
    } else {
        op_println!("Model: {model}; verified inference device: {device}");
    }
    op_println!(
        "Tasks: {}; {}",
        capabilities.tasks.join(", "),
        capabilities.score_semantics
    );
    op_println!("Try:");
    op_println!(
        "  {}",
        tasks::request_command(model, port, cfg!(windows), Some(&config.cache_dir))
    );
    op_println!(
        "API credential: {} (private; api-example reads it automatically)",
        auth::resolved_key_path(&config.cache_dir, port)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "unavailable; use repair --api-trust".into())
    );
    op_println!(
        "TLS certificate: {} (api-example uses it automatically)",
        local_tls::resolved_certificate_path(&config.cache_dir, port)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "unavailable; use repair --api-trust".into())
    );
    op_println!("Base URL: https://127.0.0.1:{port}");
}

#[cfg(windows)]
fn exclusive_dual_stack_bind_available(port: u16) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        IPPROTO_IPV6, IPV6_V6ONLY, SO_EXCLUSIVEADDRUSE, SOL_SOCKET, WSAGetLastError, setsockopt,
    };

    if port == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "port zero is not a fixed endpoint",
        ));
    }
    // TcpSocket owns the socket and its close on every return path. It also
    // uses the existing locked socket2/Windows Sockets initialization.
    let socket = tokio::net::TcpSocket::new_v6()?;
    for (level, option, value) in [
        (IPPROTO_IPV6, IPV6_V6ONLY, 0_i32),
        (SOL_SOCKET, SO_EXCLUSIVEADDRUSE, 1_i32),
    ] {
        // SAFETY: `socket` owns the borrowed handle; the live i32 and its
        // exact size remain valid for each synchronous WinSock option call.
        let result = unsafe {
            setsockopt(
                socket.as_raw_socket() as _,
                level,
                option,
                std::ptr::from_ref(&value).cast(),
                std::mem::size_of_val(&value) as i32,
            )
        };
        if result != 0 {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
    }
    socket.bind(SocketAddr::from(([0_u16; 8], port)))?;
    drop(socket);
    Ok(())
}

async fn port_occupied(port: u16) -> bool {
    // Only successful exclusive dual-stack wildcard bind skips the check.
    // An IPv4-only bind can coexist with an IPv6 dual-stack listener. Every
    // error, including unsupported IPv6 and port zero, keeps the old connect.
    #[cfg(windows)]
    if exclusive_dual_stack_bind_available(port).is_ok() {
        return false;
    }
    tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_ok()
}

pub(crate) fn read_server(path: &Path) -> Result<Option<ManagedServer>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).context("reading server state")?,
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    crate::safe_fs::atomic_write(path, &serde_json::to_vec_pretty(value)?)
}

#[cfg(any(unix, windows))]
fn process_active(pid: u32) -> bool {
    process_identity::is_active(pid)
}

#[cfg(not(any(unix, windows)))]
fn process_active(_pid: u32) -> bool {
    false
}

pub(crate) fn ensure_record_inactive(state: &ManagedServer) -> Result<()> {
    if !process_active(state.pid) {
        return Ok(());
    }
    #[cfg(unix)]
    if let Some(identity) = &state.service_identity {
        match identity.open(state.pid)? {
            None => return Ok(()),
            Some(process) if !process.active()? => return Ok(()),
            _ => {}
        }
    }
    bail!(
        "recorded PID {} is active but its ownership could not be verified; server state and assets were preserved",
        state.pid
    )
}

fn recorded_instance_active(state: &ManagedServer) -> Result<bool> {
    #[cfg(unix)]
    if state.service_identity.is_some() {
        return saved_service_process(state)?
            .map(|process| process.active())
            .transpose()
            .map(|active| active.unwrap_or(false));
    }
    Ok(process_active(state.pid))
}

#[cfg(unix)]
fn saved_service_process(
    state: &ManagedServer,
) -> Result<Option<process_identity::ServiceProcess>> {
    if !process_active(state.pid) {
        return Ok(None);
    }
    state.service_identity.as_ref().context(
        "The active recorded server's identity could not be verified. Choose a separate cache and port. Server state and assets were preserved.",
    )?.open(state.pid)
}

#[cfg(unix)]
pub(crate) fn owned_process(state: &ManagedServer, _cache_dir: &Path) -> Result<bool> {
    saved_service_process(state)?
        .map(|process| process.active())
        .transpose()
        .map(|active| active.unwrap_or(false))
}

#[cfg(windows)]
pub(crate) fn owned_process(state: &ManagedServer, cache_dir: &Path) -> Result<bool> {
    let Some(identity) = platform::windows_process::identity(state.pid)? else {
        return Ok(false);
    };
    Ok(state.created_time == Some(identity.created)
        && identity.executable.canonicalize()? == state.executable.canonicalize()?
        && process_identity::matches(
            &identity.arguments,
            &state.executable,
            cache_dir,
            &state.model,
            state.port,
            &state.device,
        ))
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn owned_process(_state: &ManagedServer, _cache_dir: &Path) -> Result<bool> {
    Ok(false)
}

pub(crate) async fn repair(config: &AppConfig, api_trust: bool) -> Result<()> {
    ensure!(api_trust, "select --api-trust");
    let mut selected = config.clone();
    let recorded = read_server(&config.cache_dir.join("server.json"))?;
    ensure!(
        !recorded
            .as_ref()
            .filter(|state| state.port != config.port)
            .map(recorded_instance_active)
            .transpose()?
            .unwrap_or(false),
        "this cache records a service on another port; use that port or its separate cache for repair; no service was changed"
    );
    let running = match recorded.as_ref().filter(|state| state.port == config.port) {
        Some(state) if recorded_instance_active(state)? => Some(state),
        _ => None,
    };
    if let Some(state) = running {
        ensure!(
            owned_process(state, &config.cache_dir)?,
            "active service ownership could not be verified; state and assets were preserved"
        );
        selected.model = state.model.clone();
        selected.isolation = state.isolation;
        selected.device = <Device as clap::ValueEnum>::from_str(&state.device, false)
            .map_err(|e| anyhow::anyhow!(e))?;
    }
    // Prepare model/runtime changes while any old service can still run.
    let manifest = ModelManifest::for_id(&selected.model)?;
    install_after_support_check(&selected, manifest).await?;
    if running.is_some() {
        stop(&selected)?;
    } else if port_occupied(selected.port).await {
        bail!(
            "selected API port has no verified managed instance; choose its recorded cache/port before repair"
        );
    }
    let mut transaction = auth::TrustRepair::prepare(&selected.cache_dir, selected.port)?;
    transaction.activate()?;
    match up(&selected).await {
        Ok(()) => {
            transaction.commit()?;
            op_println!(
                "Repaired API trust for this cache and port; model and shared assets were kept."
            );
            Ok(())
        }
        Err(error) => {
            // Stop only a newly recorded selected instance before restoring trust.
            if read_server(&selected.cache_dir.join("server.json"))?
                .is_some_and(|state| state.port == selected.port)
            {
                let _ = stop(&selected);
            }
            transaction.rollback()?;
            if running.is_some() {
                let _ = up(&selected).await;
            }
            Err(error).context("API trust repair did not pass inference; previous trust and model assets were retained; repair can be retried")
        }
    }
}

pub(crate) async fn status(config: &AppConfig) -> Result<()> {
    let Some(state) = read_server(&config.cache_dir.join("server.json"))? else {
        println!("No DecFit-managed server is recorded.");
        return Ok(());
    };
    if !owned_process(&state, &config.cache_dir)? {
        bail!("recorded server is not running; retry `decfit up`");
    }
    let health = healthy(&config.cache_dir, state.port, &state.model).await?;
    println!(
        "Running: https://127.0.0.1:{} (PID {})",
        state.port, state.pid
    );
    println!(
        "Model: {}; device: {}; isolation: {}",
        state.model,
        health["runtime"]["backend"].as_str().unwrap_or("unknown"),
        state.isolation.as_str()
    );
    Ok(())
}

pub(crate) fn stop(config: &AppConfig) -> Result<()> {
    let path = config.cache_dir.join("server.json");
    let Some(state) = read_server(&path)? else {
        bail!("no DecFit-managed server is recorded")
    };
    #[cfg(unix)]
    {
        let Some(process) = saved_service_process(&state)? else {
            ensure_record_inactive(&state)?;
            fs::remove_file(&path)?;
            bail!("recorded server is not running")
        };
        // The API service owns worker cleanup. Never signal a saved numeric
        // group: that number can refer to an unrelated group after exit/reap.
        stop_then_remove_record(&path, || process.stop())?;
        op_println!("Stopped DecFit server.");
        Ok(())
    }
    #[cfg(windows)]
    {
        if !owned_process(&state, &config.cache_dir)? {
            ensure_record_inactive(&state)?;
            fs::remove_file(&path)?;
            bail!("recorded server is not running")
        }
        platform::windows_process::terminate(
            state.pid,
            state
                .created_time
                .context("missing managed process creation time")?,
            &state.executable,
        )?;
        fs::remove_file(&path)?;
        op_println!("Stopped DecFit server.");
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        bail!("stop is mock-only on this platform")
    }
}

#[cfg(unix)]
fn stop_then_remove_record(path: &Path, stop_exact: impl FnOnce() -> Result<()>) -> Result<()> {
    stop_exact()?;
    fs::remove_file(path)?;
    Ok(())
}

pub(crate) fn uninstall(config: &AppConfig) -> Result<()> {
    ModelManifest::for_id(&config.model)?;
    let execution = execution_spec(config)?;
    let state_path = config.cache_dir.join("server.json");
    if let Some(state) = read_server(&state_path)?
        && state.model == config.model
    {
        if owned_process(&state, &config.cache_dir)? {
            stop(config)?;
        } else {
            ensure_record_inactive(&state)?;
            fs::remove_file(&state_path)?;
        }
    }
    CacheManager::new(config)?.remove_model(&config.model)?;
    task_evidence::remove(config)?;
    if execution.runtime_owner == RuntimeOwner::NativeServer
        && !cached_execution(config, |other| {
            other.runtime_owner == RuntimeOwner::NativeServer
        })
    {
        runtime::native_server::NativeServerRuntimeManager::new(config).remove()?;
    }
    if execution.adapter == Adapter::Python {
        CommunityRuntimeManager::new(config)?.remove()?;
    } else if execution.adapter == Adapter::CoreMl {
        CoreMlRuntimeManager::new(config)?.remove()?;
        cache::remove_owned_dir(&config.cache_dir.join("coreml-compiled"))?;
    }
    #[cfg(target_os = "linux")]
    if matches!(execution.adapter, Adapter::Decider | Adapter::Laya) {
        // Retire the current Linux common library only after its last user.
        let shared = cached_execution(config, |other| {
            matches!(other.adapter, Adapter::Decider | Adapter::Laya)
        });
        if !shared {
            cache::remove_owned_dir(&config.cache_dir.join("runtimes/llama.cpp"))?;
        }
    }
    let bench_dir = config.cache_dir.join("benchmarks");
    cache::reject_symlink(&bench_dir)?;
    for device in ["cpu", "metal", "cuda"] {
        let path = bench_dir.join(format!("{}-{device}.json", config.model));
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("removing {}", path.display()));
            }
        }
    }
    op_println!("Uninstalled {} from the DecFit cache.", config.model);
    Ok(())
}

pub(crate) fn benchmark_profile(model: &str) -> (&'static str, &'static str) {
    if model == VISION_MPS_ID {
        (
            "vision-color-choice-v1",
            "warm localhost HTTP, fixed single-image color choice request",
        )
    } else if tasks::capabilities(model).endpoint != "/v1/systemone" {
        (
            "specialist-pair-v1",
            "warm localhost HTTP, fixed specialist request with two pairs",
        )
    } else {
        (
            BENCHMARK_ID,
            "warm localhost HTTP, fixed 3-question typed decision request",
        )
    }
}
