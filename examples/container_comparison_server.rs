//! Maintainer-only CPU container comparison. This does not enable Linux product support.
#![allow(dead_code)]
// Use the product source without copying its evolving module dependency graph.
// The nested CLI entry point is not called by this research executable.
#[path = "support/product_view.rs"]
mod product_view;
use product_view::shared::*;

use anyhow::{Result, bail};
use axum::{Json, routing::get};
use clap::Parser;
use domain::{SystemOneRequest, SystemOneResponse};
use parking_lot::Mutex;
use runtime::{
    LlamaDecoder, LlamaLibrary, RuntimeInfo,
    decider::{DeciderProtocol, softmax},
};
use serde_json::{Value, json};
use service::{DecisionModel, ModelCard, RuntimeUnavailable};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

#[cfg(all(target_os = "linux", feature = "research-linux-blas"))]
#[link(name = "openblas")]
unsafe extern "C" {
    fn openblas_get_config() -> *const std::ffi::c_char;
    fn openblas_get_corename() -> *const std::ffi::c_char;
    fn openblas_get_num_threads() -> i32;
}

fn head_backend() -> Value {
    #[cfg(all(target_os = "linux", feature = "research-linux-blas"))]
    unsafe {
        return json!({"backend":"OpenBLAS", "config":std::ffi::CStr::from_ptr(openblas_get_config()).to_string_lossy(),"core":std::ffi::CStr::from_ptr(openblas_get_corename()).to_string_lossy(),"threads":openblas_get_num_threads()});
    }
    #[cfg(target_os = "macos")]
    {
        json!({"backend":"Accelerate", "internal_threads":"library default"})
    }
    #[cfg(all(target_os = "linux", not(feature = "research-linux-blas")))]
    {
        json!({"backend":"scalar"})
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Value::Null
    }
}

#[derive(Parser)]
struct Args {
    #[arg(long)]
    model: String,
    #[arg(long)]
    root: PathBuf,
    #[arg(long)]
    library: PathBuf,
    #[arg(long)]
    library_sha256: String,
    #[arg(long, default_value = "b12020")]
    abi: String,
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    #[arg(long, default_value_t = 24736)]
    port: u16,
    #[arg(long, value_enum, default_value = "cpu")]
    device: config::Device,
}

type Work = (
    SystemOneRequest,
    mpsc::Sender<std::result::Result<SystemOneResponse, String>>,
);
struct Decider {
    sender: Mutex<mpsc::SyncSender<Work>>,
    card: ModelCard,
}
impl Decider {
    fn load(args: &Args, info: RuntimeInfo) -> Result<Arc<Self>> {
        let root = args.root.clone();
        let path = args.library.clone();
        let model = args.model.clone();
        let abi = args.abi.clone();
        let manifest = cache::ModelManifest::for_id(&model)?;
        let gguf = root.join(
            &manifest
                .assets
                .iter()
                .find(|asset| asset.kind == "gguf")
                .ok_or_else(|| anyhow::anyhow!("research decoder has no fixed GGUF asset"))?
                .name,
        );
        let (sender, receive) = mpsc::sync_channel::<Work>(1);
        let (ready, wait) = mpsc::channel::<std::result::Result<String, String>>();
        std::thread::spawn(move || {
            let prepared = (|| -> Result<_> {
                let protocol = DeciderProtocol::load(&root)?;
                let library = match abi.as_str() {
                    "b12020" => LlamaLibrary::load(&path)?,
                    _ => bail!("unknown pinned ABI"),
                };
                let decoder = LlamaDecoder::load(library, &gguf, config::Device::Cpu, 4096)?;
                Ok((protocol, decoder))
            })();
            let (protocol, mut decoder) = match prepared {
                Ok(value) => value,
                Err(error) => {
                    let _ = ready.send(Err(format!("{error:#}")));
                    return;
                }
            };
            let _ = ready.send(Ok(decoder.actual_device().into()));
            for (request, reply) in receive {
                let result = (|| -> Result<SystemOneResponse> {
                    let plan = protocol.plan(&request)?;
                    let mut probabilities = Vec::new();
                    for row in &plan.rows {
                        let logits = decoder.option_logits(
                            &row.ids,
                            &row.slots,
                            &protocol.letters[..row.nopts[0]],
                        )?;
                        probabilities.push(softmax(&logits[0], row.temperature)?);
                    }
                    plan.assemble(&model, &probabilities)
                })();
                let _ = reply.send(result.map_err(|e| format!("{e:#}")));
            }
        });
        if wait
            .recv_timeout(Duration::from_secs(180))?
            .map_err(anyhow::Error::msg)?
            != "cpu"
        {
            bail!("CPU decoder placement was not verified")
        }
        Ok(Arc::new(Self {
            sender: Mutex::new(sender),
            card: ModelCard {
                id: args.model.clone(),
                loaded: true,
                runtime: info,
                error: None,
            },
        }))
    }
}
impl DecisionModel for Decider {
    fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse> {
        let sender = self.sender.lock();
        let (reply, receive) = mpsc::channel();
        sender
            .try_send((request.clone(), reply))
            .map_err(|_| RuntimeUnavailable("research decoder queue unavailable".into()))?;
        receive
            .recv_timeout(Duration::from_secs(180))
            .map_err(|_| RuntimeUnavailable("research decoder timeout".into()))?
            .map_err(anyhow::Error::msg)
    }
    fn model_card(&self) -> ModelCard {
        self.card.clone()
    }
}

struct Measured {
    inner: Arc<dyn DecisionModel>,
    last: Mutex<Value>,
}
impl Measured {
    fn run<T>(&self, call: impl FnOnce() -> Result<T>) -> Result<T> {
        let start = Instant::now();
        let result = call();
        *self.last.lock() = json!({"adapter_ms":start.elapsed().as_secs_f64()*1000.0,"ok":result.is_ok(),"scope":"shared task adapter, including tokenizer and readout; excludes HTTP transport"});
        result
    }
}
impl DecisionModel for Measured {
    fn decide(&self, r: &SystemOneRequest) -> Result<SystemOneResponse> {
        self.run(|| self.inner.decide(r))
    }
    fn rerank(&self, r: &tasks::RerankRequest) -> Result<tasks::RerankResponse> {
        self.run(|| self.inner.rerank(r))
    }
    fn classify(&self, r: &tasks::ClassifyRequest) -> Result<tasks::ClassifyResponse> {
        self.run(|| self.inner.classify(r))
    }
    fn model_card(&self) -> ModelCard {
        self.inner.model_card()
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter("info")
        .init();
    if std::env::args().any(|arg| arg == "--dump-manifests") {
        println!(
            "{}",
            serde_json::to_string_pretty(&[
                cache::ModelManifest::for_id(cache::MINILM_ONNX_ID)?,
                cache::ModelManifest::for_id(cache::MODEL_ID)?,
                cache::ModelManifest::for_id(cache::DECIDER_SMALL_CPU_ID)?,
                cache::ModelManifest::for_id(cache::MINILM_INT8_ONNX_ID)?,
                cache::ModelManifest::for_id(cache::MODERNBERT_ONNX_ID)?,
                cache::ModelManifest::for_id(cache::BGE_ONNX_ID)?,
                cache::ModelManifest::for_id(cache::TYPED_MODEL_ID)?,
                cache::ModelManifest::for_id(cache::DECIDER_Q4_CPU_ID)?,
                cache::ModelManifest::for_id(cache::DECIDER_4B_CPU_ID)?
            ])?
        );
        return Ok(());
    }
    let args = Args::parse();
    if !matches!(std::env::consts::OS, "macos" | "linux") {
        bail!("research host is not implemented")
    }
    if args.device != config::Device::Cpu
        && !(args.model == cache::MODEL_ID
            && args.device == config::Device::Metal
            && cfg!(target_os = "macos"))
    {
        bail!("invalid research device")
    }
    if runtime::community::file_sha256(&args.library)? != args.library_sha256 {
        bail!("research library SHA mismatch")
    }
    let manifest = cache::ModelManifest::for_id(&args.model)?;
    for asset in &manifest.assets {
        cache::validate_asset(&args.root.join(&asset.name), asset)?;
    }
    let config = config::AppConfig {
        cache_dir: args.root.clone(),
        model: args.model.clone(),
        device: args.device,
        offline: true,
        llama_cpp_home: None,
        host: args.host.clone(),
        port: args.port,
    };
    let info = RuntimeInfo {
        runtime: if cache::is_onnx(&args.model) {
            "ONNX Runtime / shared Rust adapter"
        } else {
            "llama.cpp / shared Rust adapter"
        }
        .into(),
        source: "maintainer verified research runtime".into(),
        version: Some(
            if cache::is_onnx(&args.model) {
                "1.30.0"
            } else {
                &args.abi
            }
            .into(),
        ),
        path: Some(args.library.clone()),
        platform: std::env::consts::OS.into(),
        architecture: std::env::consts::ARCH.into(),
        backend: args.device.as_str().into(),
        compatible: true,
        error: None,
    };
    let start = Instant::now();
    let inner: Arc<dyn DecisionModel> = match args.model.as_str() {
        cache::MINILM_ONNX_ID
        | cache::MINILM_INT8_ONNX_ID
        | cache::MODERNBERT_ONNX_ID
        | cache::BGE_ONNX_ID => {
            ort::init_from(&args.library)?
                .with_name("DecFit container research")
                .with_telemetry(false)
                .commit();
            if !ort::info().contains("git-commit-id=f2c39fe") {
                bail!("ORT build differs from the fixed release")
            }
            onnx_service::OnnxService::load_research(&config, args.root.clone(), info)?
        }
        cache::MODEL_ID | cache::TYPED_MODEL_ID => {
            let library = LlamaLibrary::load(&args.library)?;
            service::InferenceService::load_research(
                &config,
                cache::ModelPaths::from_root(args.root.clone(), manifest),
                library,
                info,
            )?
        }
        cache::DECIDER_SMALL_CPU_ID | cache::DECIDER_Q4_CPU_ID | cache::DECIDER_4B_CPU_ID => {
            Decider::load(&args, info)?
        }
        _ => bail!("model is outside this experiment"),
    };
    let measured = Arc::new(Measured {
        inner,
        last: Mutex::new(Value::Null),
    });
    let metrics = measured.clone();
    let router=api::router(measured.clone(), auth::Access::for_cache(&config.cache_dir, args.port)?).route("/research/metrics",get(move ||{
        let metrics=metrics.clone();
        async move {Json(json!({"last":metrics.last.lock().clone(),"linux_process_status":std::fs::read_to_string("/proc/self/status").ok(),"cgroup_current_bytes":std::fs::read_to_string("/sys/fs/cgroup/memory.current").ok(),"cgroup_peak_bytes":std::fs::read_to_string("/sys/fs/cgroup/memory.peak").ok()}))}
    }));
    let listener = tokio::net::TcpListener::bind((args.host.as_str(), args.port)).await?;
    println!(
        "{}",
        json!({"research":true,"model":args.model,"device":args.device.as_str(),"load_ms":start.elapsed().as_secs_f64()*1000.0,"library_sha256":args.library_sha256,"binary_sha256":runtime::community::file_sha256(&std::env::current_exe()?)?,"threads":std::env::var("DECFIT_RESEARCH_THREADS").ok(),"laya_head":head_backend(),"decider_transport":"in-process Rust worker thread; product native service uses a worker process"})
    );
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
