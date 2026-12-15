pub(crate) use crate::worker_io::RuntimeUnavailable;
use crate::worker_io::{WORKER_ERROR_LIMIT, WorkerIo};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use indexmap::IndexMap;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::cache::{
    COREML_MULTILINGUAL_ID, KEV_4B_MLX_ID, KEV_MLX_ID, ModelPaths, VISION_MPS_ID, VON_MPS_ID,
    is_community, is_decider,
};
use crate::config::{AppConfig, Device};
use crate::diagnostics::Fault;
use crate::domain::{
    NormalizedQuestion, SystemOneRequest, SystemOneResponse, Usage, answer_from_distribution,
};
use crate::models::laya::LayaModel;
use crate::runtime::community::CommunityRuntimeManager;
use crate::runtime::coreml::CoreMlRuntimeManager;
use crate::runtime::{LlamaEncoder, RuntimeInfo, RuntimeManager};

pub trait DecisionModel: Send + Sync {
    fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse>;
    fn extract(
        &self,
        _request: &crate::tasks::ExtractRequest,
    ) -> Result<crate::tasks::ExtractResponse> {
        bail!("this model does not support extract")
    }
    fn model_card(&self) -> ModelCard;
    fn execution_settings(&self) -> serde_json::Value {
        serde_json::json!({"evidence":"unknown", "n_threads":null, "request_batch_policy":null, "cache_policy":null})
    }
    fn batching(&self) -> Option<serde_json::Value> {
        None
    }
    fn diagnostics(&self) -> Option<serde_json::Value> {
        None
    }
    fn vision_choice(
        &self,
        _: &crate::tasks::VisionChoiceRequest,
    ) -> Result<crate::tasks::VisionChoiceResponse> {
        bail!("this model does not support vision_choice")
    }
    fn rerank(&self, _: &crate::tasks::RerankRequest) -> Result<crate::tasks::RerankResponse> {
        bail!("this model does not support rerank")
    }
    fn classify(
        &self,
        _: &crate::tasks::ClassifyRequest,
    ) -> Result<crate::tasks::ClassifyResponse> {
        bail!("this model does not support classify")
    }
}

/// Context work is serialized; load-time facts remain readable while it is busy.
pub(crate) struct EncoderState<T> {
    context: Mutex<T>,
    settings: serde_json::Value,
}
impl<T> EncoderState<T> {
    pub(crate) fn new(context: T, settings: serde_json::Value) -> Self {
        Self {
            context: Mutex::new(context),
            settings,
        }
    }
    pub(crate) fn lock(&self) -> parking_lot::MutexGuard<'_, T> {
        self.context.lock()
    }
    pub(crate) fn execution_settings(&self) -> serde_json::Value {
        self.settings.clone()
    }
}

pub struct InferenceService {
    model_id: String,
    model: Arc<LayaModel>,
    encoder: EncoderState<LlamaEncoder>,
    runtime: RuntimeInfo,
}

#[derive(Debug, Clone, Copy)]
pub struct DecisionTimings {
    pub tokenization_ms: f64,
    pub encoder_ms: f64,
    pub head_ms: f64,
    pub total_ms: f64,
}

impl InferenceService {
    pub fn load(config: &AppConfig, paths: ModelPaths) -> Result<Arc<Self>> {
        crate::diagnostics::binding_device_runtime_admission_for(
            std::env::consts::OS,
            &config.model,
            config.device.as_str(),
            config.isolation,
        )?;
        let load_start = Instant::now();
        let model_id = paths.manifest.id.clone();
        let model = LayaModel::load(&paths.tokenizer, &paths.head)?;
        let runtime_manager = RuntimeManager::new(config);
        let (library, runtime) = runtime_manager
            .load(config.device)
            .context("resolving a compatible llama.cpp runtime")?;
        Self::load_encoder(config, paths, model, model_id, library, runtime, load_start)
    }

    #[cfg(feature = "research-container")]
    pub fn load_research(
        config: &AppConfig,
        paths: ModelPaths,
        library: crate::runtime::LlamaLibrary,
        runtime: RuntimeInfo,
    ) -> Result<Arc<Self>> {
        crate::diagnostics::binding_runtime_admission(config)?;
        let start = Instant::now();
        let model_id = paths.manifest.id.clone();
        let model = LayaModel::load(&paths.tokenizer, &paths.head)?;
        Self::load_encoder(config, paths, model, model_id, library, runtime, start)
    }

    fn load_encoder(
        config: &AppConfig,
        paths: ModelPaths,
        model: LayaModel,
        model_id: String,
        library: crate::runtime::LlamaLibrary,
        mut runtime: RuntimeInfo,
        load_start: Instant,
    ) -> Result<Arc<Self>> {
        let encoder = LlamaEncoder::load(
            library,
            &paths.gguf,
            config.device,
            model.config.max_len,
            16,
        )?;
        runtime.backend = encoder.actual_device().to_owned();
        if encoder.embedding_dim() != model.head.hidden_size() {
            bail!(
                "encoder output dimension {} does not match Laya head dimension {}",
                encoder.embedding_dim(),
                model.head.hidden_size()
            )
        }
        tracing::info!(
            model = %model_id,
            backend = %runtime.backend,
            device = %config.device.as_str(),
            model_load_ms = load_start.elapsed().as_secs_f64() * 1000.0,
            "decision model loaded"
        );
        let execution_settings = encoder.execution_settings();
        Ok(Arc::new(Self {
            model_id,
            model: Arc::new(model),
            encoder: EncoderState::new(encoder, execution_settings),
            runtime,
        }))
    }

    pub fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse> {
        self.decide_with_timings(request)
            .map(|(response, _)| response)
    }

    pub fn decide_with_timings(
        &self,
        request: &SystemOneRequest,
    ) -> Result<(SystemOneResponse, DecisionTimings)> {
        if let Some(model) = &request.model
            && model != &self.model_id
        {
            bail!(
                "model `{model}` is not loaded; loaded model is `{}`",
                self.model_id
            )
        }
        if request.questions.is_empty() {
            bail!("questions must contain at least one question")
        }
        let start = Instant::now();
        let normalized = request
            .questions
            .iter()
            .map(|(id, question)| NormalizedQuestion::from_api(id.clone(), question))
            .collect::<Result<Vec<_>>>()?;
        let tokenized = self.model.build_inputs(&request.state, &normalized)?;
        let tokenization_time = start.elapsed();
        let token_ids = tokenized
            .iter()
            .map(|item| item.ids.clone())
            .collect::<Vec<_>>();
        let encoder_start = Instant::now();
        let encoded = self.encoder.lock().encode(&token_ids)?;
        let encoder_time = encoder_start.elapsed();

        let head_start = Instant::now();
        let mut answers = IndexMap::new();
        for ((question, input), encoder_output) in normalized.iter().zip(&tokenized).zip(&encoded) {
            let head_output = self.model.classify(question, input, encoder_output)?;
            let answer = answer_from_distribution(
                question,
                &head_output.probabilities,
                head_output.confidence,
                head_output.action_probability,
            )?;
            answers.insert(question.id.clone(), answer);
        }
        let head_time = head_start.elapsed();
        let input_tokens = tokenized.iter().map(|item| item.ids.len()).sum();
        tracing::info!(
            model = %self.model_id,
            backend = %self.runtime.runtime,
            device = %self.runtime.backend,
            questions = normalized.len(),
            input_tokens,
            tokenization_ms = tokenization_time.as_secs_f64() * 1000.0,
            encoder_ms = encoder_time.as_secs_f64() * 1000.0,
            head_ms = head_time.as_secs_f64() * 1000.0,
            total_ms = start.elapsed().as_secs_f64() * 1000.0,
            "decision completed"
        );
        let timings = DecisionTimings {
            tokenization_ms: tokenization_time.as_secs_f64() * 1000.0,
            encoder_ms: encoder_time.as_secs_f64() * 1000.0,
            head_ms: head_time.as_secs_f64() * 1000.0,
            total_ms: start.elapsed().as_secs_f64() * 1000.0,
        };
        Ok((
            SystemOneResponse {
                model: self.model_id.clone(),
                answers,
                usage: Usage {
                    input_tokens,
                    output_tokens: 0,
                },
            },
            timings,
        ))
    }

    pub fn model_card(&self) -> ModelCard {
        ModelCard {
            id: self.model_id.clone(),
            loaded: true,
            runtime: self.runtime.clone(),
            error: None,
        }
    }
}

impl DecisionModel for InferenceService {
    fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse> {
        InferenceService::decide(self, request)
    }

    fn model_card(&self) -> ModelCard {
        InferenceService::model_card(self)
    }
    fn execution_settings(&self) -> serde_json::Value {
        self.encoder.execution_settings()
    }
}

fn worker_card(
    model_id: &str,
    runtime: &RuntimeInfo,
    child: &Mutex<Child>,
    failure: &Mutex<Option<String>>,
) -> ModelCard {
    let mut error = failure.lock().clone();
    if error.is_none() {
        match child.lock().try_wait() {
            Ok(None) => {}
            Ok(Some(status)) => {
                error = Some(format!("worker exited ({status}); restart with decfit up"))
            }
            Err(e) => error = Some(format!("worker disconnected: {e}")),
        }
    }
    let mut runtime = runtime.clone();
    runtime.compatible = error.is_none();
    runtime.error = error.clone();
    ModelCard {
        id: model_id.into(),
        loaded: error.is_none(),
        runtime,
        error,
    }
}

pub struct CoreMlService {
    isolation: crate::config::IsolationMode,
    model_id: String,
    worker: Mutex<WorkerIo>,
    runtime: RuntimeInfo,
    child: Arc<Mutex<Child>>,
    failure: Arc<Mutex<Option<String>>>,
}

impl CoreMlService {
    pub fn load(config: &AppConfig, model_root: PathBuf) -> Result<Arc<Self>> {
        Self::load_inner(config, model_root, None)
    }
    pub fn load_verified(
        config: &AppConfig,
        model_root: PathBuf,
        verified: &crate::runtime::generation::VerifiedGeneration,
    ) -> Result<Arc<Self>> {
        Self::load_inner(config, model_root, Some(verified))
    }
    fn load_inner(
        config: &AppConfig,
        model_root: PathBuf,
        verified: Option<&crate::runtime::generation::VerifiedGeneration>,
    ) -> Result<Arc<Self>> {
        let mut selected = config.clone();
        selected.model = COREML_MULTILINGUAL_ID.into();
        let config = &selected;
        crate::diagnostics::binding_runtime_admission(config)?;
        let manager = CoreMlRuntimeManager::new(config)?;
        if let Some(verified) = verified {
            anyhow::ensure!(
                manager.worker_path().parent() == Some(verified.root()),
                "Core ML activation changed after runtime verification; retry startup"
            );
        }
        let python = manager.python_path();
        if !python.is_file() {
            bail!("managed Core ML Python is missing at {}", python.display())
        }
        let mut command = Command::new(&python);
        crate::process_env::apply(&mut command);
        command
            .arg(manager.worker_path())
            .arg("--model-root")
            .arg(&model_root)
            .arg("--model-id")
            .arg(COREML_MULTILINGUAL_ID)
            .env("PYTHONUNBUFFERED", "1")
            .env("HF_HUB_OFFLINE", "1")
            .env(
                "LAYA_COREML_CACHE",
                config.cache_dir.join("coreml-compiled"),
            );
        let generation = manager
            .worker_path()
            .parent()
            .context("Core ML generation missing")?
            .to_owned();
        let (mut command, scope) = crate::worker_sandbox::wrap_with_access_for(
            config.isolation,
            command,
            &[model_root.clone(), generation],
            crate::worker_sandbox::Access {
                coreml: true,
                ..Default::default()
            },
        )?;
        command.env("LAYA_COREML_CACHE", scope.path().join("coreml-compiled"));
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting managed Core ML worker")?;
        let mut worker = WorkerIo::with_lifetime(child, scope)?;
        let ready = worker.read_ready("Core ML", Duration::from_secs(300))?;
        if ready["ready"] != true
            || ready["model"] != COREML_MULTILINGUAL_ID
            || ready["compute_units"] != "cpu"
        {
            bail!("Core ML worker did not confirm CPU-only execution: {ready}")
        }
        tracing::info!(model = COREML_MULTILINGUAL_ID, model_root = %model_root.display(), "Core ML worker loaded");
        Ok(Arc::new(Self {
            isolation: config.isolation,
            model_id: COREML_MULTILINGUAL_ID.to_owned(),
            child: worker.child.clone(),
            failure: worker.failure.clone(),
            worker: Mutex::new(worker),
            runtime: manager.info(),
        }))
    }
}

impl DecisionModel for CoreMlService {
    fn execution_settings(&self) -> serde_json::Value {
        serde_json::json!({"evidence":"worker confirmed CPU-only compute units",
            "compute_units":"cpu", "n_threads":null, "request_batch_policy":null,
            "cache_policy":null, "worker_isolation":crate::worker_sandbox::support_for(self.isolation)})
    }
    fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse> {
        if request
            .model
            .as_deref()
            .is_some_and(|id| id != self.model_id)
        {
            bail!("model is not loaded; loaded model is `{}`", self.model_id)
        }
        if request.questions.is_empty() {
            bail!("questions must contain at least one question")
        }
        for (id, question) in &request.questions {
            NormalizedQuestion::from_api(id.clone(), question)?;
        }
        let mut worker = self.worker.lock();
        worker.send(request)?;
        let line = worker.read(Duration::from_secs(180))?;
        let value: serde_json::Value = serde_json::from_str(&line).map_err(|error| {
            worker.unavailable(format!("invalid Core ML worker response: {error}"))
        })?;
        if let Some(error) = value["error"].as_str() {
            if value["kind"] != "invalid_request" {
                return Err(worker.unavailable(format!("Core ML inference failed: {error}")));
            }
            bail!(
                "{}",
                crate::diagnostics::bounded_worker_diagnostic(
                    &format!("Core ML prediction failed: {error}"),
                    WORKER_ERROR_LIMIT,
                )
            )
        }
        let response: SystemOneResponse =
            serde_json::from_value(value["ok"].clone()).map_err(|error| {
                worker.unavailable(format!("invalid Core ML decision result: {error}"))
            })?;
        if response.model != self.model_id || response.answers.len() != request.questions.len() {
            return Err(worker.unavailable(
                "Core ML worker returned an unexpected model or answer count".into(),
            ));
        }
        Ok(response)
    }

    fn model_card(&self) -> ModelCard {
        worker_card(&self.model_id, &self.runtime, &self.child, &self.failure)
    }
}

fn checked_community_response(
    model_id: &str,
    request: &SystemOneRequest,
    value: &serde_json::Value,
) -> Result<SystemOneResponse> {
    let response: SystemOneResponse = serde_json::from_value(value["ok"].clone())
        .context("community worker returned an invalid decision response")?;
    if response.model != model_id || response.answers.len() != request.questions.len() {
        bail!("community worker returned an unexpected model or answer count")
    }
    for (id, question) in &request.questions {
        let answer = response
            .answers
            .get(id)
            .context("community worker omitted a question")?;
        if answer["type"] != question.kind {
            bail!("community worker returned wrong answer type for `{id}`")
        }
        if question.kind == "noul" {
            if !answer["noul"]
                .as_f64()
                .is_some_and(|x| (0.0..=1.0).contains(&x))
            {
                bail!("community worker returned invalid noul probability")
            }
        } else {
            let probabilities = answer["probabilities"]
                .as_object()
                .context("community worker omitted probabilities")?;
            if probabilities.is_empty()
                || probabilities
                    .values()
                    .any(|v| !v.as_f64().is_some_and(|x| (0.0..=1.0).contains(&x)))
            {
                bail!("community worker returned invalid probabilities")
            }
        }
    }
    Ok(response)
}

pub struct CommunityService {
    model_id: String,
    worker: Arc<Mutex<WorkerIo>>,
    batches: Option<crate::batching::BatchQueue>,
    runtime: RuntimeInfo,
    settings: serde_json::Value,
    child: Arc<Mutex<Child>>,
    failure: Arc<Mutex<Option<String>>>,
}

pub(crate) enum VerifiedCommunityRuntime {
    Native(RuntimeInfo),
    Python(Option<crate::runtime::generation::VerifiedGeneration>),
}

impl CommunityService {
    pub fn load_verified(
        config: &AppConfig,
        model_root: PathBuf,
        verified: VerifiedCommunityRuntime,
    ) -> Result<Arc<Self>> {
        crate::diagnostics::binding_runtime_admission(config)?;
        if !is_community(&config.model) {
            bail!("unknown community model")
        }
        let native = matches!(&verified, VerifiedCommunityRuntime::Native(_));
        let manager = (!native)
            .then(|| CommunityRuntimeManager::new(config))
            .transpose()?;
        let requested_device = if matches!(
            config.model.as_str(),
            VON_MPS_ID | KEV_MLX_ID | KEV_4B_MLX_ID | VISION_MPS_ID
        ) {
            "metal"
        } else if is_decider(&config.model) && config.device == Device::Cuda {
            "cuda"
        } else {
            "cpu"
        };
        let mut reads = vec![model_root.clone()];
        let (mut command, mut runtime) = if let VerifiedCommunityRuntime::Native(runtime) = verified
        {
            let library = runtime
                .path
                .as_deref()
                .context("native library is missing")?;
            reads.push(runtime.native_read_root()?);
            let worker = if config.model == crate::cache::GUTSY_CPU_ID {
                "native-gutsy-worker"
            } else {
                "native-decider-worker"
            };
            let mut command = Command::new(std::env::current_exe()?);
            command
                .arg("--model")
                .arg(&config.model)
                .args(["--device", requested_device, worker, "--model-root"])
                .arg(&model_root)
                .arg("--library")
                .arg(library);
            (command, runtime)
        } else {
            let manager = manager
                .as_ref()
                .context("managed Python configuration missing")?;
            if let VerifiedCommunityRuntime::Python(Some(verified)) = &verified {
                anyhow::ensure!(
                    manager.worker_path().parent() == Some(verified.root()),
                    "Python activation changed after runtime verification; retry startup"
                );
            }
            let python = manager.python_path();
            if !python.is_file() {
                bail!("managed Python is missing at {}", python.display())
            }
            let mut command = Command::new(&python);
            command
                .arg(manager.worker_path())
                .arg("--model-root")
                .arg(&model_root)
                .arg("--model-id")
                .arg(&config.model);
            (command, manager.info(requested_device))
        };
        if native {
            command.arg("--isolation").arg(config.isolation.as_str());
        }
        crate::process_env::apply(&mut command);
        command
            .env("PYTHONUNBUFFERED", "1")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("VON_CHAINS_DIR", "off")
            .env_remove("PYTORCH_ENABLE_MPS_FALLBACK");
        if crate::cache::is_kev(&config.model) || config.model == VISION_MPS_ID {
            command.env(
                "PYTHONPATH",
                manager
                    .as_ref()
                    .context("Python source missing")?
                    .source_path(),
            );
        }
        #[cfg(target_os = "linux")]
        if crate::cache::is_linux_community(&config.model) {
            command.env(
                "DECFIT_CPU_THREADS",
                crate::platform::linux::threads()?.to_string(),
            );
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        if let Some(manager) = &manager {
            reads.push(
                manager
                    .worker_path()
                    .parent()
                    .context("Python generation missing")?
                    .to_owned(),
            );
        }
        let (mut command, scope) = crate::worker_sandbox::wrap_with_access_for(
            config.isolation,
            command,
            &reads,
            crate::worker_sandbox::Access {
                metal: requested_device == "metal",
                ..Default::default()
            },
        )?;
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting OS-isolated community worker")?;
        let mut worker = WorkerIo::with_lifetime(child, scope)?;
        let ready = worker.read_ready("community", Duration::from_secs(300))?;
        if ready["ready"] != true
            || ready["model"] != config.model
            || ready["device"] != requested_device
        {
            bail!("community worker did not confirm model/device: {ready}")
        }
        if config.model == crate::cache::VON_CPU_ID
            && (ready["parameters_device"] != "cpu" || ready["dtype"] != "float32")
        {
            bail!("Von worker did not confirm fixed CPU FP32 tensors")
        }
        if config.model == VON_MPS_ID && ready["parameters_device"] != "mps" {
            bail!("Von worker did not confirm MPS parameters")
        }
        if native
            && ready["gpu_layers_requested"] != if config.device == Device::Cuda { -1 } else { 0 }
        {
            bail!("native decision worker did not confirm the requested GPU layer policy")
        }
        if native
            && ready["runtime"]
                != if config.model == crate::cache::GUTSY_CPU_ID {
                    "native-gutsy-035"
                } else {
                    "native-decider"
                }
        {
            bail!("native decision worker did not confirm the native runtime")
        }
        if native {
            runtime.backend = ready["device"]
                .as_str()
                .context("native decision worker did not report its actual device")?
                .to_owned();
        }
        if crate::cache::is_kev(&config.model)
            && (ready["backbone_device"]
                != if config.model == crate::cache::KEV_CPU_ID {
                    "cpu"
                } else {
                    "mlx-gpu"
                }
                || ready["head_device"] != "cpu")
        {
            bail!("Kev worker did not confirm the MLX GPU backbone and CPU head")
        }
        if crate::cache::is_kev(&config.model) {
            let (base, revision, width) = if config.model == KEV_4B_MLX_ID {
                (
                    "Qwen/Qwen3.5-4B-Base",
                    "1001bb4d826a52d1f399e183466143f4da7b741b",
                    2560,
                )
            } else {
                (
                    "Qwen/Qwen3.5-0.8B-Base",
                    "dc7cdfe2ee4154fa7e30f5b51ca41bfa40174e68",
                    1024,
                )
            };
            if ready["base"] != base
                || ready["base_revision"] != revision
                || ready["backbone_dtype"]
                    != if config.model == crate::cache::KEV_CPU_ID {
                        "float32"
                    } else {
                        "bfloat16"
                    }
                || ready["head_shape"] != serde_json::json!([256, width])
            {
                bail!(
                    "Kev worker did not confirm the fixed base, expected precision and head shape: {ready}"
                )
            }
            if ready["batch_protocol"] != 1
                || ready["batch_mode"] != "independent-graphs"
                || ready["max_batch_requests"] != crate::batching::MAX_BATCH
                || ready["row_pass_token_budget"] != 16384
            {
                bail!("Kev worker did not confirm the fixed batch protocol: {ready}")
            }
        }
        if config.model == VISION_MPS_ID
            && (ready["parameters_device"] != "mps"
                || ready["dtype"] != "float16"
                || ready["cpu_operator_fallback"] != false)
        {
            bail!("Vision worker did not confirm fixed MPS execution: {ready}")
        }
        let mut settings = ready.get("execution_settings").cloned().unwrap_or_else(||serde_json::json!({"evidence":"unknown","n_threads":null,"cache_policy":null,"request_batch_policy":null}));
        settings
            .as_object_mut()
            .context("community execution settings are not an object")?
            .insert(
                "worker_isolation".into(),
                crate::worker_sandbox::support_for(config.isolation),
            );
        tracing::info!(model = %config.model, backend = requested_device, "community worker loaded");
        let child = worker.child.clone();
        let failure = worker.failure.clone();
        let worker = Arc::new(Mutex::new(worker));
        let batches = crate::cache::is_kev(&config.model).then(|| {
            let shared = worker.clone();
            let model_id = config.model.clone();
            let metrics = Arc::new(crate::batching::Metrics::default());
            let counters = metrics.clone();
            crate::batching::BatchQueue::new(
                move |requests| {
                    let mut worker = shared.lock();
                    let started = Instant::now();
                    worker.send(&serde_json::json!({"batch":requests}))?;
                    let line =
                        worker.read(Duration::from_secs(180).saturating_sub(started.elapsed()))?;
                    let value: serde_json::Value =
                        serde_json::from_str(&line).map_err(|error| {
                            worker.unavailable(format!("invalid Kev batch response: {error}"))
                        })?;
                    let results = value["batch"]
                        .as_array()
                        .filter(|values| values.len() == requests.len())
                        .ok_or_else(|| {
                            worker.unavailable("Kev batch returned the wrong result count".into())
                        })?;
                    let unique = value["batch_metrics"]["unique_executions"]
                        .as_u64()
                        .filter(|count| *count <= requests.len() as u64)
                        .ok_or_else(|| {
                            worker
                                .unavailable("Kev batch returned invalid execution metrics".into())
                        })?;
                    if value["batch_metrics"]["requests"] != requests.len() {
                        return Err(
                            worker.unavailable("Kev batch returned invalid request metrics".into())
                        );
                    }
                    for (request, result) in requests.iter().zip(results) {
                        if let Some(error) = result["error"].as_str() {
                            if result["kind"] != "invalid_request" {
                                return Err(worker
                                    .unavailable(format!("Kev batch inference failed: {error}")));
                            }
                        } else {
                            checked_community_response(&model_id, request, result).map_err(
                                |error| worker.unavailable(format!("invalid Kev result: {error}")),
                            )?;
                        }
                    }
                    counters.add_unique(unique as usize);
                    Ok(results.clone())
                },
                metrics,
            )
        });
        Ok(Arc::new(Self {
            model_id: config.model.clone(),
            child,
            failure,
            worker,
            batches,
            runtime,
            settings,
        }))
    }
    pub(crate) fn gutsy_input_integrity(
        config: &AppConfig,
        root: PathBuf,
        request: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let runtime = crate::runtime::native_gutsy::GutsyRuntimeManager::new(config)?.check()?;
        let service = Self::load_verified(config, root, VerifiedCommunityRuntime::Native(runtime))?;
        let mut worker = service.worker.lock();
        worker.send(&serde_json::json!({"audit_plan":request}))?;
        let line = worker.read(Duration::from_secs(180))?;
        let result: serde_json::Value = serde_json::from_str(&line)?;
        let rows = result["plan"]
            .as_array()
            .context("Gutsy tokenizer rejected the benchmark workload")?;
        Ok(
            serde_json::json!({"status":"verified_no_truncation","source":"fresh isolated fixed Gutsy worker native tokenizer; strict 8192-token refusal before measurements","row_tokens":rows.iter().map(|r|r["token_ids"].as_array().map(Vec::len)).collect::<Vec<_>>()}),
        )
    }
}

impl DecisionModel for CommunityService {
    fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse> {
        if self.model_id == VISION_MPS_ID {
            bail!("Vision supports /v1/vision/choice only")
        }
        if request
            .model
            .as_deref()
            .is_some_and(|id| id != self.model_id)
        {
            bail!("model is not loaded; loaded model is `{}`", self.model_id)
        }
        if request.questions.is_empty() {
            bail!("questions must contain at least one question")
        }
        if self.model_id == crate::cache::GUTSY_CPU_ID {
            crate::runtime::gutsy::plan(request)?;
        } else if !crate::cache::is_linux_community(&self.model_id) {
            for (id, question) in &request.questions {
                NormalizedQuestion::from_api(id.clone(), question)?;
            }
        }
        let payload = crate::cache::is_linux_community(&self.model_id)
            .then(|| linux_cpu_payload(&self.model_id, request))
            .transpose()?;
        let worker_request = payload.as_ref().unwrap_or(request);
        if let Some(batches) = &self.batches {
            let value = batches.submit(worker_request)?;
            if let Some(error) = value["error"].as_str() {
                bail!(
                    "{}",
                    crate::diagnostics::bounded_worker_diagnostic(
                        &format!("community prediction failed: {error}"),
                        WORKER_ERROR_LIMIT,
                    )
                );
            }
            return checked_community_response(&self.model_id, request, &value);
        }
        let mut worker = { self.worker.lock() };
        worker.send(worker_request)?;
        let line = worker.read(Duration::from_secs(180))?;
        let value: serde_json::Value = serde_json::from_str(&line).map_err(|error| {
            worker.unavailable(format!("invalid decision worker response: {error}"))
        })?;
        if let Some(error) = value["error"].as_str() {
            if value["kind"] != "invalid_request" {
                return Err(
                    worker.unavailable(format!("decision worker inference failed: {error}"))
                );
            }
            bail!(
                "{}",
                crate::diagnostics::bounded_worker_diagnostic(
                    &format!("community prediction failed: {error}"),
                    WORKER_ERROR_LIMIT,
                )
            )
        }
        let checked = checked_community_response(&self.model_id, request, &value);
        checked
            .map_err(|error| worker.unavailable(format!("invalid decision worker result: {error}")))
    }

    fn vision_choice(
        &self,
        request: &crate::tasks::VisionChoiceRequest,
    ) -> Result<crate::tasks::VisionChoiceResponse> {
        if self.model_id != VISION_MPS_ID {
            bail!("this model does not support vision_choice")
        }
        request.validate()?;
        if request
            .model
            .as_deref()
            .is_some_and(|id| id != self.model_id)
        {
            bail!("requested model is not loaded")
        }
        let mut worker = self.worker.lock();
        worker.send(request)?;
        let line = worker.read(Duration::from_secs(30))?;
        let value: serde_json::Value = serde_json::from_str(&line)
            .map_err(|e| worker.unavailable(format!("invalid Vision worker response: {e}")))?;
        if let Some(error) = value["error"].as_str() {
            if value["kind"] == "invalid_request" {
                bail!(
                    "{}",
                    crate::diagnostics::bounded_worker_diagnostic(
                        &format!("Vision prediction failed: {error}"),
                        WORKER_ERROR_LIMIT,
                    )
                )
            }
            return Err(worker.unavailable(format!("Vision inference failed: {error}")));
        }
        let response: crate::tasks::VisionChoiceResponse =
            serde_json::from_value(value["ok"].clone())
                .map_err(|e| worker.unavailable(format!("invalid Vision result: {e}")))?;
        let valid = response.model == self.model_id
            && response.probabilities.len() == request.options.len()
            && response.choice.index < request.options.len()
            && response.choice.option == request.options[response.choice.index]
            && response.probabilities.iter().enumerate().all(|(i, p)| {
                p.index == i
                    && p.option == request.options[i]
                    && p.probability.is_finite()
                    && (0.0..=1.0).contains(&p.probability)
            })
            && (response
                .probabilities
                .iter()
                .map(|p| p.probability)
                .sum::<f64>()
                - 1.0)
                .abs()
                < 1e-5
            && response.usage.input_tokens <= 1536
            && response.usage.output_tokens == 0;
        if !valid {
            return Err(worker.unavailable("Vision worker returned an invalid distribution".into()));
        }
        let best = response
            .probabilities
            .iter()
            .enumerate()
            .max_by(|(i, a), (j, b)| {
                a.probability
                    .total_cmp(&b.probability)
                    .then_with(|| j.cmp(i))
            })
            .map(|(i, _)| i);
        if best != Some(response.choice.index) {
            return Err(worker.unavailable("Vision choice does not match its distribution".into()));
        }
        Ok(response)
    }

    fn model_card(&self) -> ModelCard {
        let mut card = worker_card(&self.model_id, &self.runtime, &self.child, &self.failure);
        if self
            .batches
            .as_ref()
            .is_some_and(|queue| !queue.is_running())
        {
            card.loaded = false;
            card.error = Some("request queue worker stopped; restart with decfit up".into());
            card.runtime.compatible = false;
            card.runtime.error = card.error.clone();
        }
        card
    }

    fn execution_settings(&self) -> serde_json::Value {
        self.settings.clone()
    }

    fn batching(&self) -> Option<serde_json::Value> {
        self.batches.as_ref().map(|queue| queue.metrics.snapshot())
    }
}

// The public API accepts choice arrays and an omitted model. The fixed CPU SDKs
// require an option map and a concrete model name. Use the public label renderer
// so values such as numbers and objects retain their original answer labels.
fn linux_cpu_payload(model: &str, request: &SystemOneRequest) -> Result<SystemOneRequest> {
    let mut payload = request.clone();
    payload.model = Some(model.to_owned());
    for (id, question) in &mut payload.questions {
        let normalized = NormalizedQuestion::from_api(id.clone(), question)?;
        question.instructions = serde_json::Value::String(normalized.instructions);
        if question.kind == "choice" && question.criteria.as_ref().is_some_and(|v| v.is_array()) {
            question.criteria = Some(serde_json::Value::Object(
                normalized
                    .labels
                    .into_iter()
                    .map(|label| (label, serde_json::Value::Null))
                    .collect(),
            ));
        }
    }
    Ok(payload)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCard {
    pub id: String,
    pub loaded: bool,
    pub runtime: RuntimeInfo,
    pub error: Option<String>,
}

pub struct UnavailableDecisionModel {
    model_id: String,
    runtime: RuntimeInfo,
    error: String,
}

impl UnavailableDecisionModel {
    pub fn new(model_id: String, runtime: RuntimeInfo, error: String) -> Arc<Self> {
        Arc::new(Self {
            model_id,
            runtime,
            error,
        })
    }
}

impl DecisionModel for UnavailableDecisionModel {
    fn decide(&self, _request: &SystemOneRequest) -> Result<SystemOneResponse> {
        bail!("model `{}` is unavailable: {}", self.model_id, self.error)
    }

    fn model_card(&self) -> ModelCard {
        ModelCard {
            id: self.model_id.clone(),
            loaded: false,
            runtime: self.runtime.clone(),
            error: Some(self.error.clone()),
        }
    }
}
