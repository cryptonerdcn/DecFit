mod api;
mod application;
mod auth;
mod batching;
mod benchmark;
mod build_identity;
mod cache;
mod catalog;
mod compare;
mod config;
mod diagnostics;
mod discovery;
mod domain;
mod download;
mod evaluation;
mod execution;
mod fit_plan;
mod hardware;
mod integrity;
mod local_tls;
mod models;
mod onnx_service;
mod operation;
mod platform;
mod process_env;
mod process_identity;
mod recommendation;
mod resources;
mod runtime;
mod safe_fs;
mod security_policy;
mod service;
mod task_evidence;
mod task_feedback;
mod task_input;
mod task_split;
mod tasks;
mod tui;
mod worker_io;
mod worker_sandbox;

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use tracing_subscriber::EnvFilter;

use crate::application::{
    benchmark_request, executable_sha256, healthy, install, owned_process, preflight, read_server,
    repair, require_supported, serve, status, stop, uninstall, up,
};
use crate::cache::{
    COREML_MULTILINGUAL_ID, CacheManager, KEV_4B_MLX_ID, KEV_MLX_ID, MODEL_ID, ModelManifest,
    VISION_MPS_ID, VON_MPS_ID,
};
use crate::catalog::{Profile, candidates_for};
use crate::config::{AppConfig, Device, IsolationMode, absolute_cache_dir, default_cache_dir};
use crate::runtime::RuntimeManager;
use crate::runtime::community::CommunityRuntimeManager;
use crate::runtime::coreml::CoreMlRuntimeManager;
use crate::runtime::native_decider::NativeDeciderRuntimeManager;
use crate::runtime::onnx::OnnxRuntimeManager;

macro_rules! op_println { ($($arg:tt)*) => { crate::operation::message(format!($($arg)*)) }; }

#[cfg(target_os = "linux")]
const DEFAULT_MODEL: &str = cache::KEV_CPU_ID;
#[cfg(not(target_os = "linux"))]
const DEFAULT_MODEL: &str = MODEL_ID;

#[derive(Debug, Parser)]
#[command(
    name = "decfit",
    version,
    about = "Find and run a local decision model"
)]
struct Cli {
    #[arg(long, global = true, env = "DECFIT_HOME")]
    cache_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    offline: bool,
    #[arg(long, global = true)]
    llama_cpp_home: Option<PathBuf>,
    #[arg(long, global = true, value_enum)]
    device: Option<Device>,
    /// Managed compatibility is the default; require opts into enhanced OS isolation.
    #[arg(long, global = true, value_enum)]
    isolation: Option<IsolationMode>,
    /// Model binding. In the TUI, omit it to start at the current recommendation.
    #[arg(long, global = true)]
    model: Option<String>,
    #[arg(long, global = true, default_value_t = 11436)]
    port: u16,
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Print an editable request or a small labeled comparison suite as JSON.
    Example {
        /// Print labeled synthetic cases that show the comparison suite format.
        #[arg(long, conflicts_with = "task")]
        suite: bool,
        /// Use the selected binding's extraction endpoint instead of its primary endpoint.
        #[arg(long, value_parser = ["extract"])]
        task: Option<String>,
        /// Save UTF-8 JSON to a new file. Without this option, write to stdout.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Compare supplied task labels across isolated managed model services.
    Compare(compare::Options),
    /// Partition local labels by request identity before fitting or evaluation.
    TaskSplit {
        #[arg(long)]
        suite: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 30)]
        holdout_percent: u8,
        #[arg(long)]
        seed: String,
        /// Keep all questions about the same state in one partition.
        #[arg(long)]
        group_by_state: bool,
        #[arg(long)]
        json: bool,
    },
    /// Show this binding's request limits, missing assets, resources and admission evidence.
    Plan {
        #[arg(long)]
        request: Option<PathBuf>,
        #[arg(long)]
        max_memory_mib: Option<u64>,
        #[arg(long)]
        max_latency_ms: Option<f64>,
        #[arg(long)]
        json: bool,
    },
    /// Read known local runtime/cache locations without starting services or changing files.
    Discover {
        #[arg(long)]
        json: bool,
    },
    #[command(hide = true)]
    LlamaRuntimeProbe {
        #[arg(long)]
        library: PathBuf,
    },
    /// Explore bindings and deploy a READY model from the TUI.
    Tui {
        /// Use local evaluations of this exact labeled task suite for Quality.
        #[arg(long, conflicts_with = "snapshot")]
        suite: Option<PathBuf>,
        /// Render one deterministic sample screen to stdout for review.
        #[arg(long, value_enum)]
        snapshot: Option<tui::Screen>,
        #[arg(long, value_enum, requires = "snapshot", default_value_t = tui::SnapshotHost::Mac)]
        snapshot_host: tui::SnapshotHost,
        #[arg(long, value_enum, default_value_t = Profile::Balanced)]
        profile: Profile,
        #[arg(long, value_enum, default_value_t = recommendation::Task::Decision)]
        task: recommendation::Task,
        #[arg(long, value_enum, default_value_t = recommendation::Language::Any)]
        language: recommendation::Language,
        /// Require every listed System One primitive; repeat for multiple types.
        #[arg(long = "decision-type", value_enum)]
        decision_types: Vec<recommendation::DecisionType>,
        /// Choose a binding for a snapshot (for example decider-2b-mps).
        #[arg(long, requires = "snapshot")]
        select: Option<String>,
        /// Render the snapshot at a compact 80x24 terminal size.
        #[arg(long, requires = "snapshot")]
        compact: bool,
        /// Show a sample running service in a Service snapshot; never starts one.
        #[arg(long, requires = "snapshot")]
        sample_running: bool,
        /// Show a sample answer in a running Service snapshot.
        #[arg(long, requires = "sample_running")]
        sample_response: bool,
        /// Render a sample deployment progress, failure or cancellation screen.
        #[arg(long, value_enum, requires = "snapshot")]
        sample_deployment: Option<tui::SampleDeployment>,
    },
    Doctor {
        #[arg(long)]
        json: bool,
    },
    Recommend {
        /// Use local evaluations of this exact labeled task suite for Quality.
        #[arg(long)]
        suite: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = Profile::Balanced)]
        profile: Profile,
        #[arg(long, value_enum, default_value_t = recommendation::Task::Decision)]
        task: recommendation::Task,
        #[arg(long, value_enum, default_value_t = recommendation::Language::Any)]
        language: recommendation::Language,
        /// Require every listed System One primitive; repeat for multiple types.
        #[arg(long = "decision-type", value_enum)]
        decision_types: Vec<recommendation::DecisionType>,
        #[arg(long)]
        json: bool,
    },
    /// Print the local API credential for SDK configuration. Treat stdout as secret.
    ApiKey,
    /// Print the verified managed HTTPS certificate path or its public PEM.
    ApiCertificate {
        #[arg(long)]
        pem: bool,
    },
    /// Print a copyable request for the selected model API.
    ApiExample {
        #[arg(long)]
        json: bool,
        #[arg(long, value_enum)]
        task: Option<recommendation::Task>,
    },
    /// Send one request to the managed local API and print the result.
    Request {
        #[arg(long, conflicts_with = "stdin")]
        file: Option<PathBuf>,
        #[arg(long)]
        stdin: bool,
        #[arg(long)]
        task: Option<String>,
    },
    /// Recover the selected managed service's private API trust.
    Repair {
        /// Rotate damaged API trust after stopping only this cache/port instance.
        #[arg(long)]
        api_trust: bool,
    },
    /// Prepare the selected binding's fixed runtime assets for offline transfer.
    PrepareOffline {
        #[arg(long)]
        output: PathBuf,
    },
    /// Import a fixed runtime supplement without changing the running service.
    ImportOffline {
        #[arg(long)]
        input: PathBuf,
    },
    /// Prepare fixed assets and runtime; Ctrl-C cancels, retry resumes downloads.
    Install,
    /// Remove one DecFit-managed model and its dedicated runtime.
    Uninstall,
    /// Deploy and verify the local API; progress and operation log are shown.
    Up,
    Serve {
        #[arg(long, hide = true)]
        verified_token: Option<String>,
    },
    /// Internal native decoder worker with a fixed CPU runtime.
    #[command(hide = true)]
    NativeDeciderWorker {
        #[arg(long)]
        model_root: PathBuf,
        #[arg(long)]
        library: PathBuf,
    },
    #[command(hide = true)]
    NativeGutsyWorker {
        #[arg(long)]
        model_root: PathBuf,
        #[arg(long)]
        library: PathBuf,
    },
    Status,
    Stop,
    Bench {
        #[arg(long, default_value_t = 10)]
        iterations: usize,
        #[arg(long, default_value_t = 2)]
        warmups: usize,
        #[arg(long, value_enum, conflicts_with = "request")]
        workload: Option<benchmark::Workload>,
        /// Repeat this exact JSON request. Raw request stays in the private benchmark record.
        #[arg(long, conflicts_with_all=["workload","history"])]
        request: Option<PathBuf>,
        /// Print one result JSON and save the private raw evidence.
        #[arg(long)]
        json: bool,
        /// Read local raw records, including ineligible historical formats; starts no service.
        #[arg(long)]
        history: bool,
        /// Show only a shareable summary without local paths, host IDs or raw errors.
        #[arg(long, requires = "history")]
        summary: bool,
    },
    /// Evaluate a running managed model on a labeled regression suite.
    Eval {
        #[arg(long)]
        suite: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
}

fn main() -> Result<()> {
    // Trusted platform launchers apply/check restrictions before a runtime can
    // create threads or any third-party inference executable can run.
    if let Some(result) = worker_sandbox::early_entry() {
        return result;
    }
    if std::env::args().nth(1).as_deref() == Some("__build-identity") {
        return build_identity::print().context("Cannot write compiled source identity");
    }
    // Native ONNX can run in this owned service in managed mode. Set its
    // pre-load opt-out before Tokio creates threads or any model is loaded.
    unsafe {
        std::env::set_var("ORT_DISABLE_TELEMETRY", "1");
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async_main())
}

async fn async_main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("__isolated-input-worker") {
        return crate::worker_sandbox::inference::run_input();
    }
    if std::env::args().nth(1).as_deref() == Some("__isolated-model-worker") {
        return crate::worker_sandbox::inference::run();
    }
    if std::env::args().nth(1).as_deref() == Some("__native-server-worker") {
        return crate::models::native_server::run_worker();
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("decfit=info")),
        )
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();
    let cli = Cli::parse();
    if let Some(Commands::Example {
        suite,
        task,
        output,
    }) = &cli.command
    {
        return print_example(
            cli.model.as_deref().unwrap_or(DEFAULT_MODEL),
            *suite,
            task.as_deref(),
            output.as_deref(),
        );
    }
    let model_preference = cli.model;
    let mut config = AppConfig {
        cache_dir: absolute_cache_dir(cli.cache_dir.clone().unwrap_or(default_cache_dir()?))?,
        isolation: IsolationMode::Managed,
        offline: cli.offline,
        llama_cpp_home: cli.llama_cpp_home.clone(),
        device: cli.device.unwrap_or(Device::Cpu),
        model: model_preference.as_deref().unwrap_or(DEFAULT_MODEL).into(),
        host: "127.0.0.1".to_owned(),
        port: cli.port,
    };
    config.isolation = match cli.isolation {
        Some(mode) => mode,
        None => config::saved_isolation(&config.cache_dir, config.port)?,
    };
    if cli.isolation.is_some()
        && matches!(
            cli.command,
            None | Some(Commands::Up | Commands::Install | Commands::Tui { .. })
        )
    {
        config::save_isolation(&config.cache_dir, config.port, config.isolation)?;
    }
    dispatch(cli.command, config, cli.device, model_preference).await
}

async fn dispatch(
    command: Option<Commands>,
    config: AppConfig,
    device_preference: Option<Device>,
    model_preference: Option<String>,
) -> Result<()> {
    match command {
        Some(Commands::Example { .. }) => unreachable!("example has no runtime configuration"),
        Some(Commands::Compare(options)) => compare::run(&config, options).await,
        Some(Commands::TaskSplit {
            suite,
            output_dir,
            holdout_percent,
            seed,
            group_by_state,
            json: _,
        }) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&task_split::split(
                    &suite,
                    &output_dir,
                    holdout_percent,
                    &seed,
                    group_by_state,
                )?)?
            );
            Ok(())
        }
        Some(Commands::Plan {
            request,
            max_memory_mib,
            max_latency_ms,
            json: _,
        }) => {
            let request = request
                .as_deref()
                .map(|path| -> Result<Value> {
                    let body: Value =
                        serde_json::from_slice(&fs::read(path).context("reading request JSON")?)?;
                    Ok(body)
                })
                .transpose()?;
            let constraints = fit_plan::Constraints {
                max_memory_mib,
                max_latency_ms,
            };
            let plan = fit_plan::plan(&config, request.as_ref(), &constraints)?;
            println!("{}", serde_json::to_string_pretty(&plan)?);
            Ok(())
        }
        Some(Commands::Discover { json: _ }) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&discovery::discover(&config.cache_dir))?
            );
            Ok(())
        }
        Some(Commands::LlamaRuntimeProbe { library }) => {
            worker_sandbox::require_confined_for(config.isolation)?;
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            runtime::native_decider::validate_libraries(
                library.parent().context("DLL has no parent")?,
            )?;
            let loaded = runtime::LlamaLibrary::load(&library)?;
            loaded.probe_cpu_backend()?;
            let mut result =
                serde_json::to_value(loaded.runtime_info("probe".into(), Device::Cpu))?;
            // The parent launches this probe with CPU access. Model loading
            // and a requested Metal device require their separate acceptance.
            result["probe_scope"] = json!(runtime::LlamaLibrary::CPU_PROBE_SCOPE);
            result["requested_device"] = json!(config.device.as_str());
            println!("{}", serde_json::to_string(&result)?);
            Ok(())
        }
        None => {
            tui_entry(
                config,
                device_preference,
                None,
                tui::Selection {
                    model: model_preference,
                    ..Default::default()
                },
            )
            .await
        }
        Some(Commands::Tui {
            suite,
            snapshot,
            snapshot_host,
            profile,
            task,
            language,
            decision_types,
            select,
            compact,
            sample_running,
            sample_response,
            sample_deployment,
        }) => {
            if task != recommendation::Task::Decision && !decision_types.is_empty() {
                bail!("--decision-type requires --task decision");
            }
            match snapshot {
                Some(screen) => tui::snapshot(
                    screen,
                    select.as_deref(),
                    compact,
                    sample_running,
                    sample_response,
                    sample_deployment,
                    profile,
                    task,
                    language,
                    &decision_types,
                    snapshot_host,
                ),
                None => {
                    tui_entry(
                        config,
                        device_preference,
                        suite.as_deref(),
                        tui::Selection {
                            model: model_preference,
                            profile,
                            task,
                            language,
                            decision_types,
                        },
                    )
                    .await
                }
            }
        }
        Some(Commands::Doctor { json }) => doctor(&config, json),
        Some(Commands::Recommend {
            suite,
            profile,
            task,
            language,
            decision_types,
            json,
        }) => recommend(
            &config,
            profile,
            task,
            language,
            &decision_types,
            suite.as_deref(),
            json,
        ),
        Some(Commands::ApiCertificate { pem }) => {
            let certificate = local_tls::certificate_pem(&config.cache_dir, config.port)?;
            if pem {
                print!("{}", std::str::from_utf8(&certificate)?);
            } else {
                println!(
                    "{}",
                    local_tls::resolved_certificate_path(&config.cache_dir, config.port)?.display()
                );
            }
            Ok(())
        }
        Some(Commands::ApiKey) => {
            println!(
                "{}",
                auth::session_key(&config.cache_dir, config.port, Duration::from_secs(3)).await?
            );
            Ok(())
        }
        Some(Commands::ApiExample { json, task }) => api_example(&config, json, task),
        Some(Commands::Request { file, stdin, task }) => {
            let body = if let Some(path) = file {
                Some(serde_json::from_slice(
                    &fs::read(&path).context("reading request JSON")?,
                )?)
            } else if stdin {
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut std::io::stdin().lock(), &mut bytes)?;
                Some(serde_json::from_slice(&bytes).context("reading request JSON from stdin")?)
            } else {
                None
            };
            let response = tasks::send_request(&config, body, task.as_deref()).await?;
            println!("{}", serde_json::to_string_pretty(&response)?);
            Ok(())
        }
        Some(Commands::PrepareOffline { output }) => {
            mutate(&config, async {
                let result = runtime::offline::export(&config, &output).await?;
                println!("{}", serde_json::to_string_pretty(&result)?);
                Ok(())
            }).await
        }
        Some(Commands::ImportOffline { input }) => {
            mutate(&config, async {
                let result = runtime::offline::import(&config, &input)?;
                println!("{}", serde_json::to_string_pretty(&result)?);
                op_println!("Fixed runtime assets imported; run up --offline to validate and activate the selected model.");
                Ok(())
            }).await
        }
        Some(Commands::Install) => mutate(&config, install(&config)).await,
        Some(Commands::Uninstall) => mutate(&config, async { uninstall(&config) }).await,
        Some(Commands::Up) => mutate(&config, up(&config)).await,
        Some(Commands::Serve { verified_token }) => serve(config, verified_token.as_deref()).await,
        Some(Commands::NativeDeciderWorker {
            model_root,
            library,
        }) => {
            worker_sandbox::require_confined_for(config.isolation)?;
            if !cfg!(any(
                all(target_os = "macos", target_arch = "aarch64"),
                all(windows, target_arch = "x86_64"),
                all(target_os = "linux", target_arch = "x86_64")
            )) || !cache::is_decider(&config.model)
                || !(config.device == Device::Cpu
                    || (cfg!(windows) && config.device == Device::Cuda))
            {
                bail!(
                    "native worker supports fixed Mac arm64 CPU and Windows x64 CPU/CUDA Decider bindings"
                )
            }
            runtime::native_decider::validate_libraries(
                library
                    .parent()
                    .context("missing native runtime directory")?,
            )?;
            let manifest = ModelManifest::for_id(&config.model)?;
            for asset in &manifest.assets {
                cache::validate_asset(&model_root.join(&asset.name), asset)?;
            }
            let gguf = manifest
                .assets
                .iter()
                .find(|asset| asset.kind == "gguf")
                .context("Decider manifest has no GGUF")?;
            runtime::decider::run_worker(
                &model_root,
                &model_root.join(&gguf.name),
                &library,
                &config.model,
                config.device,
            )
        }
        Some(Commands::NativeGutsyWorker {
            model_root,
            library,
        }) => {
            worker_sandbox::require_confined_for(config.isolation)?;
            if !cfg!(all(windows, target_arch = "x86_64"))
                || config.model != cache::GUTSY_CPU_ID
                || config.device != Device::Cpu
            {
                bail!("Gutsy native worker requires its fixed Windows x86_64 CPU binding")
            }
            runtime::native_gutsy::validate_library_path(&library)?;
            let manifest = ModelManifest::for_id(&config.model)?;
            for asset in &manifest.assets {
                cache::validate_asset(&model_root.join(&asset.name), asset)?;
            }
            runtime::gutsy::run_worker(
                &model_root,
                &model_root.join("gutsy-0.8b-v04-q8_0.gguf"),
                &library,
                &config.model,
            )
        }
        Some(Commands::Status) => status(&config).await,
        Some(Commands::Stop) => mutate(&config, async { stop(&config) }).await,
        Some(Commands::Repair { api_trust }) => mutate(&config, repair(&config, api_trust)).await,
        Some(Commands::Bench {
            iterations,
            warmups,
            workload,
            request,
            json,
            history,
            summary,
        }) => {
            if history {
                let records = benchmark::history(&config.cache_dir);
                let records = if summary {
                    records.iter().map(benchmark::public_summary).collect()
                } else {
                    records
                };
                println!("{}", serde_json::to_string_pretty(&records)?);
                Ok(())
            } else {
                let custom = request
                    .map(|path| -> Result<Value> { Ok(serde_json::from_slice(&fs::read(path)?)?) })
                    .transpose()?;
                benchmark::run_with_request(
                    &config,
                    iterations,
                    warmups,
                    workload.unwrap_or(benchmark::Workload::Short),
                    custom,
                    json,
                )
                .await
            }
        }
        Some(Commands::Eval { suite, output }) => evaluation::run(&config, &suite, &output).await,
    }
}

async fn mutate(
    config: &AppConfig,
    future: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    let early = |error: &anyhow::Error| {
        let diagnostic = diagnostics::from_error(error, "preflight", Some(&config.model));
        eprintln!(
            "Code: {}\nNext: {}",
            diagnostic.code, diagnostic.next_action
        );
    };
    let _lock = operation::OperationLock::acquire(&config.cache_dir).inspect_err(early)?;
    operation::begin(&config.cache_dir, &config.model).inspect_err(early)?;
    let result = tokio::select! {
        result = future => result,
        _ = tokio::signal::ctrl_c() => Err(diagnostics::error(diagnostics::Fault::Cancelled, "cancelled")),
        _ = operation::wait_for_cancel(&config.cache_dir) => Err(diagnostics::error(diagnostics::Fault::Cancelled, "cancelled")),
    };
    operation::finish(&result);
    result
}

async fn tui_entry(
    mut config: AppConfig,
    device_preference: Option<Device>,
    suite: Option<&Path>,
    mut selection: tui::Selection,
) -> Result<()> {
    if device_preference.is_none() || device_preference == Some(Device::Auto) {
        config.device = if hardware::detect(&config.cache_dir).is_apple_silicon() {
            Device::Metal
        } else {
            Device::Cpu
        };
    }
    let mut screen = tui::Screen::Browse;
    let mut notice = None;
    let mut failure = None;
    let mut example = None;
    let mut input = suite.map(tui::TaskInput::suite).transpose()?;
    let mut comparison_job: Option<(String, PathBuf)> = None;
    let mut comparison_result = None;
    loop {
        let service = tui_service_info(&config).await;
        let action = tui::run(
            &config,
            screen,
            service,
            notice.take(),
            failure.take(),
            example.take(),
            &mut input,
            comparison_result.take(),
            &mut selection,
        )?;
        match action {
            None => return Ok(()),
            Some(tui::Action::Up { model, device }) => {
                config.model = model;
                config.device = device;
                match tui::deploy(&config)? {
                    tui::DeploymentResult::Success => {
                        screen = tui::Screen::Service;
                        notice = Some(format!(
                            "{} is serving on port {}.",
                            config.model, config.port
                        ));
                    }
                    tui::DeploymentResult::Failure(error) => {
                        screen = tui::Screen::Deployment;
                        notice = Some("Deployment stopped. See the recovery step.".into());
                        failure = Some(error);
                    }
                    tui::DeploymentResult::Quit => return Ok(()),
                }
            }
            Some(tui::Action::Stop) => {
                match mutate(&config, async { stop(&config) }).await {
                    Ok(()) => notice = Some("DecFit service stopped.".into()),
                    Err(error) => failure = Some(format!("{error:#}")),
                }
                screen = tui::Screen::Service;
            }
            Some(tui::Action::Uninstall { model }) => {
                config.model = model;
                match mutate(&config, async { uninstall(&config) }).await {
                    Ok(()) => notice = Some(format!("{} uninstalled.", config.model)),
                    Err(error) => failure = Some(format!("{error:#}")),
                }
                screen = tui::Screen::Deployment;
            }
            Some(tui::Action::Compare) => {
                let Some(tui::TaskInput::Suite { bytes, scope, .. }) = input.as_ref() else {
                    notice = Some("Import a labeled task suite before comparing.".into());
                    screen = tui::Screen::Browse;
                    continue;
                };
                let pending = comparison_job
                    .as_ref()
                    .filter(|(sha, _)| sha == &scope.sha256);
                let resume = pending.is_some();
                let root = if let Some((_, root)) = pending {
                    root.clone()
                } else {
                    let mut nonce = [0u8; 16];
                    getrandom::fill(&mut nonce)?;
                    let name = config
                        .cache_dir
                        .file_name()
                        .context("cache has no name")?
                        .to_string_lossy();
                    let parent = config.cache_dir.with_file_name(format!("{name}-c"));
                    crate::safe_fs::create_private_dir_all(&parent)?;
                    parent.join(hex::encode(nonce))
                };
                let mut comparison_config = config.clone();
                comparison_config.device = Device::Cpu;
                let result = tui::compare(&comparison_config, bytes, &root, resume)
                    .unwrap_or_else(|error| tui::DeploymentResult::Failure(format!("{error:#}")));
                match result {
                    tui::DeploymentResult::Success => {
                        selection.profile = Profile::Quality;
                        selection.model = None;
                        let path = root.join("summary.json");
                        let summary =
                            fs::read(&path)
                                .context("reading summary")
                                .and_then(|bytes| {
                                    serde_json::from_slice::<Value>(&bytes)
                                        .context("parsing summary")
                                });
                        match summary {
                            Ok(summary) => {
                                comparison_result = Some(summary);
                                notice = Some(format!("Comparison saved: {}", path.display()));
                            }
                            Err(error) => {
                                notice =
                                    Some(format!("Could not read comparison summary: {error:#}"))
                            }
                        }
                        comparison_job = None;
                    }
                    tui::DeploymentResult::Failure(_) => {
                        if root.join("comparison-job.json").is_file() {
                            notice = Some(format!(
                                "Comparison paused or failed. c resumes: {}",
                                root.display()
                            ));
                            comparison_job = Some((scope.sha256.clone(), root));
                        } else {
                            notice = Some("Comparison could not start. Press c to retry.".into());
                            comparison_job = None;
                        }
                    }
                    tui::DeploymentResult::Quit => return Ok(()),
                }
                screen = tui::Screen::Browse;
            }
            Some(tui::Action::Request { task, incarnation }) => {
                match read_server(&config.cache_dir.join("server.json"))? {
                    Some(state)
                        if owned_process(&state, &config.cache_dir)?
                            && tui_service_incarnation(&state)? == incarnation =>
                    {
                        let mut selected = config.clone();
                        selected.model = state.model;
                        selected.port = state.port;
                        eprintln!("Sending a local example to {}.", selected.model);
                        match tasks::send_request(&selected, None, task.as_deref()).await {
                            Ok(value) => {
                                notice = Some("The local API answered the example.".into());
                                example = Some(tui::ExampleResult {
                                    incarnation,
                                    extraction: task.as_deref() == Some("extract"),
                                    value,
                                });
                            }
                            Err(error) => {
                                notice =
                                    Some("Example request failed. See the service view.".into());
                                failure = Some(format!("{error:#}"));
                            }
                        }
                    }
                    Some(_) => {
                        failure =
                            Some("The service changed. Check its details and try again.".into())
                    }
                    _ => failure = Some("Start a managed service before sending a request.".into()),
                }
                screen = tui::Screen::Service;
            }
            Some(tui::Action::Bench) => {
                match bench(&config, 10).await {
                    Ok(()) => {
                        notice =
                            Some("Local benchmark saved; see `decfit recommend --json`.".into())
                    }
                    Err(error) => failure = Some(format!("{error:#}")),
                }
                screen = tui::Screen::Service;
            }
        }
    }
}

async fn tui_service_info(config: &AppConfig) -> Option<tui::ServiceInfo> {
    let state = read_server(&config.cache_dir.join("server.json")).ok()??;
    if !owned_process(&state, &config.cache_dir).ok()? {
        return None;
    }
    let health = healthy(&config.cache_dir, state.port, &state.model)
        .await
        .ok()?;
    let device = health["runtime"]["backend"].as_str()?.to_owned();
    Some(tui::ServiceInfo {
        isolation: state.isolation,
        incarnation: tui_service_incarnation(&state).ok()?,
        model: state.model,
        port: state.port,
        device,
        log_path: config.cache_dir.join("decfit-server.log"),
    })
}

fn tui_service_incarnation(state: &crate::application::ManagedServer) -> Result<String> {
    use sha2::{Digest, Sha256};

    #[cfg(unix)]
    let identity = &state.service_identity;
    #[cfg(not(unix))]
    let identity = &state.created_time;
    let bytes = serde_json::to_vec(&(state.pid, state.port, &state.model, identity))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn doctor(config: &AppConfig, as_json: bool) -> Result<()> {
    let hardware = hardware::detect(&config.cache_dir);
    let path = config.cache_dir.join("models").join(&config.model);
    let decider_status = NativeDeciderRuntimeManager::new(config)?.status();
    #[allow(unused_mut)] // Windows adds optional Docker CLI discovery only.
    let mut report = json!({
        "hardware": hardware,
        "decider_precompiled_runtime": decider_status,
        "worker_isolation": worker_sandbox::support_for(config.isolation),
        "offline_runtime_plan": runtime::offline::plan(config).ok(),
        "decider_native_runtime": decider_status,
        "onnx_precompiled_runtime": OnnxRuntimeManager::new().map(|manager| manager.status())
            .unwrap_or_else(|error| json!({"platform_compatible":false,"integrity_verified":false,"error":format!("{error:#}")})),
        "inference_support": if hardware.is_apple_silicon() { "macOS arm64 development path" } else if hardware.is_windows_x64() {"Windows x86_64 CPU; optional verified Laya and Decider Q8 CUDA paths"} else if hardware.is_linux_x64() {"Linux x86_64 native CPU; binding-specific evidence"} else { "mock only" },
        "model_cache_present": path.exists(),
        "cache_dir": config.cache_dir,
        "device_policy": "CPU default; GPU requires verified device and layer offload; Windows Decider Q4 CUDA remains under review",
    });
    #[cfg(windows)]
    if let Some(path) = platform::windows::optional_docker() {
        report["optional_docker"] = json!({"cli_present":true,"cli_path":path,"daemon_status":"not_probed","decfit_container_inference":"not_integrated"});
    }
    report["diagnostics"] = serde_json::to_value(diagnostics::doctor(config))?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("System: {}/{}", hardware.os, hardware.arch);
        println!("Chip: {}", hardware.chip);
        println!(
            "RAM: {}",
            hardware
                .memory_gib
                .map(|v| format!("{v} GiB"))
                .unwrap_or_else(|| "unknown".into())
        );
        println!(
            "Free disk: {}",
            hardware
                .disk_free_gib
                .map(|v| format!("{v} GiB"))
                .unwrap_or_else(|| "unknown".into())
        );
        println!("Accelerator: {}", hardware.accelerator);
        println!(
            "Inference: {}",
            report["inference_support"].as_str().unwrap_or("unknown")
        );
        println!("Cache: {}", config.cache_dir.display());
        for diagnostic in report["diagnostics"].as_array().into_iter().flatten() {
            println!(
                "Code: {}\nNext: {}",
                diagnostic["code"].as_str().unwrap_or("unknown"),
                diagnostic["next_action"].as_str().unwrap_or("unknown")
            );
        }
    }
    Ok(())
}

fn recommend(
    config: &AppConfig,
    profile: Profile,
    task: recommendation::Task,
    language: recommendation::Language,
    decision_types: &[recommendation::DecisionType],
    suite: Option<&Path>,
    as_json: bool,
) -> Result<()> {
    if task != recommendation::Task::Decision && !decision_types.is_empty() {
        bail!("--decision-type requires --task decision");
    }
    let hardware = hardware::detect(&config.cache_dir);
    let mut list = candidates_for(&hardware, config.isolation);
    let local_benchmarks = local_benchmarks(config, &hardware);
    let memory = hardware::memory_snapshot();
    let mut selection = recommendation::select_live_with_primitives(
        &mut list,
        profile,
        task,
        language,
        config.device,
        &local_benchmarks,
        decision_types,
        &memory,
    );
    let task_evaluations = if let Some(path) = suite {
        let scope = evaluation::scope(path)?;
        let records = task_evidence::load(config, &hardware, &list, &scope)?;
        task_evidence::apply(
            &mut selection,
            &mut list,
            profile,
            task,
            language,
            config.device,
            &scope,
            &records,
        );
        Some((scope, records))
    } else {
        None
    };
    recommendation::enforce_live_memory(&mut selection, &mut list, &memory);
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "hardware": hardware, "profile": format!("{profile:?}").to_lowercase(), "task": task, "language": language, "decision_types": decision_types,
                "recommended": selection.recommended, "recommended_device": selection.recommended_device,
                "recommendation_status": selection.status, "profile_status": selection.status,"capacity_review":selection.capacity_review,
                "comparison_scope": selection.comparison_scope, "unmeasured_eligible": selection.unmeasured_eligible,
                "candidates": list, "local_benchmark": local_benchmarks.get(&config.model), "local_benchmarks": local_benchmarks,
            }))?
        );
    } else {
        println!(
            "{} / {} / {} / OS version {}",
            hardware.os,
            hardware.arch,
            hardware.chip,
            hardware.os_version.as_deref().unwrap_or("unknown")
        );
        println!(
            "Current OS available memory: {} MiB. Automatic selection uses the existing policy reserve; actual model peak is unknown.",
            memory["available_bytes"]
                .as_u64()
                .map(|n| (n / (1024 * 1024)).to_string())
                .unwrap_or_else(|| "unknown".into())
        );
        println!(
            "Task: {} | language: {} | profile: {} | decision types: {}",
            task.label(),
            language.label(),
            profile.label(),
            if decision_types.is_empty() {
                "default (choice)".into()
            } else {
                decision_types
                    .iter()
                    .map(|d| d.label())
                    .collect::<Vec<_>>()
                    .join(",")
            }
        );
        for (index, item) in list.iter().enumerate() {
            println!(
                "{}. {} [{} / {}]",
                index + 1,
                item.id,
                item.status,
                item.integration
            );
            println!(
                "   task/language: {}",
                item.selection.as_ref().unwrap().reason
            );
            println!(
                "   RAM gate: {} GiB (includes 4 GiB system reserve); unified peak: unknown; disk gate: {} GiB",
                item.minimum_memory_gib.unwrap_or(0),
                item.minimum_disk_gib
            );
            println!(
                "   quality: {}; calibration: unknown",
                item.quality_evidence
            );
            println!("   {}", item.reason);
            if let Some((scope, records)) = &task_evaluations
                && let Some(record) = records.get(item.id)
                && let Some(summary) = task_evidence::describe(record, scope, language)
            {
                println!("   local task suite: {summary}");
            }
            if let Some(b) = local_benchmarks.get(item.id) {
                println!(
                    "   local {} P50 {:.2} ms; P95 {:.2} ms; {} fixed warm requests",
                    b["device"].as_str().unwrap(),
                    b["p50_ms"].as_f64().unwrap(),
                    b["p95_ms"].as_f64().unwrap(),
                    b["samples"].as_u64().unwrap()
                );
            }
        }
        println!(
            "Recommendation: {} ({})",
            selection.recommended.unwrap_or("unknown"),
            selection.recommended_device.unwrap_or("unknown")
        );
        println!("Reason: {}", selection.status);
        if let Some(scope) = &selection.comparison_scope
            && scope["kind"] == "exact_local_labeled_suite"
        {
            println!(
                "Task suite: {} / {}",
                scope["suite"]["id"], scope["suite"]["sha256"]
            );
            println!("Measured shortlist: {}", scope["shortlist"]);
            println!("{}", scope["evidence_scope"].as_str().unwrap_or("unknown"));
        }
        if let Some(evidence) = list.iter().find(|c| c.verification.tested_os != "unknown") {
            println!(
                "Measured binding evidence: {} / {}; {}.",
                evidence.verification.tested_os,
                evidence.verification.tested_host,
                evidence.verification.minimum_os_status
            );
        }
        println!("Use `decfit --model <id> api-example` for the task API and bounded 503 retries.");
    }
    Ok(())
}

fn local_benchmarks(
    config: &AppConfig,
    hardware: &hardware::Hardware,
) -> serde_json::Map<String, Value> {
    let Ok(binary) = executable_sha256() else {
        return serde_json::Map::new();
    };
    let mut records = benchmark::history(&config.cache_dir);
    records.sort_by_key(|record| {
        std::cmp::Reverse(
            record["created_unix_nanos"]
                .as_str()
                .and_then(|s| s.parse::<u128>().ok())
                .unwrap_or(0),
        )
    });
    let mut verification = benchmark::VerificationCache::default();
    candidates_for(hardware, config.isolation)
        .into_iter()
        .filter(|candidate| candidate.compatible)
        .filter_map(|candidate| {
            let device = recommendation::preferred_device(candidate.id, config.device);
            records
                .iter()
                .find(|record| {
                    benchmark::rankable_cached(
                        record,
                        candidate.id,
                        &binary,
                        hardware,
                        device,
                        &mut verification,
                    )
                })
                .cloned()
                .map(|record| (candidate.id.to_owned(), record))
        })
        .collect()
}

fn api_example(
    config: &AppConfig,
    as_json: bool,
    task: Option<recommendation::Task>,
) -> Result<()> {
    ModelManifest::for_id(&config.model)?;
    let capability = tasks::capabilities(&config.model);
    if let Some(task) = task {
        anyhow::ensure!(
            capability.tasks.contains(&task.capability()),
            "selected binding does not support task {}",
            task.label()
        );
    }
    let (request, endpoint) = if task == Some(recommendation::Task::Extract) {
        let endpoint = capability
            .extraction_endpoint
            .context("this binding has no admitted extraction endpoint")?;
        (tasks::extract_example(&config.model), endpoint)
    } else {
        (benchmark_request(&config.model), capability.endpoint)
    };
    let url = format!("https://127.0.0.1:{}{}", config.port, endpoint);
    let executable = std::env::current_exe()?;
    let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
    let certificate = quote(
        &local_tls::resolved_certificate_path(&config.cache_dir, config.port)?.to_string_lossy(),
    );
    let key_command = format!(
        "{} --cache-dir {} --port {} api-key",
        quote(&executable.to_string_lossy()),
        quote(&config.cache_dir.to_string_lossy()),
        config.port
    );
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &json!({"url": url, "request": request, "tls":{"verify":true,"certificate_file":local_tls::resolved_certificate_path(&config.cache_dir, config.port)?},"authentication":{"scheme":"Bearer","credential_file":auth::resolved_key_path(&config.cache_dir, config.port)?,"key_command":[executable.to_string_lossy(),"--cache-dir",config.cache_dir.to_string_lossy(),"--port",config.port.to_string(),"api-key"]}, "score_semantics": if task==Some(recommendation::Task::Extract){None}else{Some(capability.score_semantics)},"offset_units":if task==Some(recommendation::Task::Extract){Some("Unicode code points; half-open [start,end)")}else{None},
        "retry": {"transient_status_example": 503, "max_retries": 3, "delay_seconds": 1, "honor_retry_after": true}})
            )?
        );
    } else {
        #[cfg(windows)]
        println!(
            "{}",
            include_str!("../assets/windows/api-example.ps1")
                .replace("{{REQUEST}}", &serde_json::to_string_pretty(&request)?)
                .replace("{{URL}}", &url)
                .replace("{{CLI}}", &executable.to_string_lossy().replace('\'', "''"))
                .replace(
                    "{{CACHE}}",
                    &config.cache_dir.to_string_lossy().replace('\'', "''")
                )
                .replace("{{PORT}}", &config.port.to_string())
        );
        // A quoted heredoc keeps user-visible JSON out of shell interpolation.
        #[cfg(not(windows))]
        println!(
            "(\ndecfit_response=$(mktemp) || exit 1\ntrap 'rm -f \"$decfit_response\"' 0 1 2 15\ncurl --disable --noproxy '*' --proto '=https' --cacert {certificate} --max-redirs 0 --fail-with-body --max-time 180 --retry 3 --retry-delay 1 --retry-max-time 600 --output \"$decfit_response\" \\\n  -H 'Content-Type: application/json' -H @/dev/fd/3 --data-binary @- '{url}' 3<<DECFIT_AUTH <<'DECFIT_REQUEST'\nAuthorization: Bearer $({key_command})\nDECFIT_AUTH\n{}\nDECFIT_REQUEST\ndecfit_status=$?\ncat \"$decfit_response\"\nexit \"$decfit_status\"\n)",
            serde_json::to_string_pretty(&request)?
        );
        if task == Some(recommendation::Task::Extract) {
            println!(
                "# Span offsets use Unicode code points and half-open [start,end). Review returned probabilities and thresholds for this task."
            );
        } else {
            println!(
                "# Score: {}. This generic retry is bounded. If diagnostic.retryable is false, stop and follow diagnostic.next_action; otherwise retry transient errors within the limit.",
                capability.score_semantics
            );
        }
    }
    Ok(())
}

fn print_example(
    model: &str,
    suite: bool,
    task: Option<&str>,
    output: Option<&Path>,
) -> Result<()> {
    let json = if suite {
        include_str!("../assets/examples/support-triage-suite.json").to_owned()
    } else {
        let caps = tasks::capabilities(model);
        ensure!(
            !caps.tasks.is_empty(),
            "unknown binding or no declared task for {model}"
        );
        let mut body = if task == Some("extract") {
            ensure!(
                caps.extraction_endpoint.is_some(),
                "selected binding does not support extraction"
            );
            tasks::extract_example(model)
        } else {
            tasks::example(model)
        };
        // Let plan and request apply the binding selected on their command lines.
        body.as_object_mut()
            .expect("example is an object")
            .remove("model");
        format!("{}\n", serde_json::to_string_pretty(&body)?)
    };
    if let Some(path) = output {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("creating a new example file {}", path.display()))?
            .write_all(json.as_bytes())?;
    } else {
        io::stdout().lock().write_all(json.as_bytes())?;
    }
    Ok(())
}

async fn bench(config: &AppConfig, iterations: usize) -> Result<()> {
    benchmark::run(config, iterations, 2, benchmark::Workload::Short).await
}
