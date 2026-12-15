//! Private JSONL bridge for engines formerly loaded in the API parent.
use super::{Access, SandboxScope};
use crate::{
    cache::{self, CacheManager},
    config::{AppConfig, Device},
    diagnostics::Fault,
    domain::{SystemOneRequest, SystemOneResponse},
    service::{DecisionModel, ModelCard},
    tasks::*,
    worker_io::{RuntimeUnavailable, WorkerIo},
};
use anyhow::{Context, Result, bail, ensure};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

const FRAME_LIMIT: u64 = crate::worker_io::WORKER_REQUEST_LIMIT as u64;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    cache_dir: PathBuf,
    model: String,
    device: String,
    explicit_home: Option<PathBuf>,
}
impl Spec {
    fn config(&self) -> Result<AppConfig> {
        let device = match self.device.as_str() {
            "cpu" => Device::Cpu,
            "metal" => Device::Metal,
            _ => bail!("unsupported isolated engine device"),
        };
        ensure!(
            self.cache_dir.is_absolute(),
            "worker cache must be absolute"
        );
        Ok(AppConfig {
            cache_dir: self.cache_dir.clone(),
            isolation: crate::config::IsolationMode::Require,
            model: self.model.clone(),
            device,
            llama_cpp_home: self.explicit_home.clone(),
            offline: true,
            host: "127.0.0.1".into(),
            port: 0,
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    method: String,
    body: Value,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ready {
    ok: Option<Value>,
    error: Option<String>,
    fault: Option<String>,
    card: ModelCard,
    settings: serde_json::Map<String, Value>,
    diagnostics: Option<Value>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DiagnosticsChange {
    Clear,
    Value(Value),
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    #[serde(skip_serializing_if = "Option::is_none")]
    ok: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fault: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    card: Option<ModelCard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostics: Option<DiagnosticsChange>,
}
struct Facts {
    card: ModelCard,
    settings: serde_json::Map<String, Value>,
    diagnostics: Option<Value>,
}
impl Facts {
    fn capture(model: &dyn DecisionModel) -> Result<Self> {
        Ok(Self {
            card: model.model_card(),
            // These adapters' execution settings are fixed for this loaded
            // engine. Dynamic diagnostics and health are tracked separately.
            settings: model
                .execution_settings()
                .as_object()
                .context("model execution settings must be an object")?
                .clone(),
            diagnostics: model.diagnostics(),
        })
    }
    fn ready(&self) -> Ready {
        Ready {
            ok: Some(json!("ready")),
            error: None,
            fault: None,
            card: self.card.clone(),
            settings: self.settings.clone(),
            diagnostics: self.diagnostics.clone(),
        }
    }
    fn apply(&mut self, reply: &mut Reply) -> Result<()> {
        if let Some(card) = reply.card.take() {
            ensure!(
                card.id == self.card.id,
                "isolated worker returned another model"
            );
            self.card = card;
        }
        if let Some(change) = reply.diagnostics.take() {
            self.diagnostics = match change {
                DiagnosticsChange::Clear => None,
                DiagnosticsChange::Value(value) => Some(value),
            };
        }
        Ok(())
    }
}

fn read_startup(worker: &mut WorkerIo, expected_model: &str) -> Result<Ready> {
    let line = worker.read(Duration::from_secs(300))?;
    let ready: Ready = serde_json::from_str(&line)
        .map_err(|error| worker.unavailable(format!("invalid isolated worker startup: {error}")))?;
    if ready.error.is_some()
        || ready.fault.is_some()
        || ready.ok != Some(json!("ready"))
        || ready.card.id != expected_model
        || !ready.card.loaded
    {
        return Err(worker.unavailable("isolated model did not confirm readiness".into()));
    }
    Ok(ready)
}

pub struct IsolatedModel {
    worker: Mutex<WorkerIo>,
    facts: Mutex<Facts>,
    _scope: SandboxScope,
}

impl IsolatedModel {
    pub fn load(
        config: &AppConfig,
        model_root: PathBuf,
        runtime_root: PathBuf,
    ) -> Result<Arc<Self>> {
        let reads = [model_root, runtime_root];
        let mut command = Command::new(std::env::current_exe()?);
        crate::process_env::apply(&mut command);
        command.arg("__isolated-model-worker");
        let (mut command, scope) = super::wrap_with_access(
            command,
            &reads,
            Access {
                metal: config.device == Device::Metal,
                ..Access::default()
            },
        )?;
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting OS-isolated model worker")?;
        let mut worker = WorkerIo::new(child)?;
        worker.send(&Spec {
            cache_dir: config.cache_dir.clone(),
            model: config.model.clone(),
            device: config.device.as_str().into(),
            explicit_home: config.llama_cpp_home.clone(),
        })?;
        let ready = read_startup(&mut worker, &config.model)?;
        Ok(Arc::new(Self {
            worker: Mutex::new(worker),
            facts: Mutex::new(Facts {
                card: ready.card,
                settings: ready.settings,
                diagnostics: ready.diagnostics,
            }),
            _scope: scope,
        }))
    }
    fn call<T: Serialize, U: DeserializeOwned>(&self, method: &str, body: &T) -> Result<U> {
        let mut worker = self.worker.lock();
        worker.send(&Call {
            method: method.into(),
            body: serde_json::to_value(body)?,
        })?;
        let line = worker.read(Duration::from_secs(180))?;
        let mut reply: Reply = serde_json::from_str(&line).map_err(|error| {
            worker.unavailable(format!("invalid isolated worker response: {error}"))
        })?;
        if reply.ok.is_some() == reply.error.is_some()
            || (reply.fault.is_some() && reply.error.is_none())
        {
            return Err(worker.unavailable("invalid isolated result envelope".into()));
        }
        self.facts
            .lock()
            .apply(&mut reply)
            .map_err(|error| worker.unavailable(error.to_string()))?;
        if let Some(error) = reply.error {
            let fault = match reply.fault.as_deref() {
                Some("request_busy") => Some(Fault::RequestBusy),
                Some("request_timeout") => Some(Fault::RequestTimeout),
                Some("service_degraded") => Some(Fault::ServiceDegraded),
                _ => None,
            };
            if let Some(fault) = fault {
                return Err(RuntimeUnavailable::error(fault, error));
            }
            bail!("{error}")
        }
        let value = reply
            .ok
            .ok_or_else(|| worker.unavailable("isolated worker omitted its result".into()))?;
        serde_json::from_value(value)
            .map_err(|error| worker.unavailable(format!("invalid isolated result shape: {error}")))
    }
}
impl DecisionModel for IsolatedModel {
    fn decide(&self, r: &SystemOneRequest) -> Result<SystemOneResponse> {
        self.call("decide", r)
    }
    fn extract(&self, r: &ExtractRequest) -> Result<ExtractResponse> {
        self.call("extract", r)
    }
    fn rerank(&self, r: &RerankRequest) -> Result<RerankResponse> {
        #[derive(Deserialize)]
        struct Item {
            index: usize,
            relevance_score: f64,
        }
        #[derive(Deserialize)]
        struct Response {
            model: String,
            results: Vec<Item>,
            score_type: String,
            usage: crate::domain::Usage,
        }
        let v: Response = self.call("rerank", r)?;
        ensure!(
            v.score_type == "relevance_logit",
            "invalid isolated rerank score type"
        );
        Ok(RerankResponse {
            model: v.model,
            results: v
                .results
                .into_iter()
                .map(|x| RankedDocument {
                    index: x.index,
                    relevance_score: x.relevance_score,
                })
                .collect(),
            score_type: "relevance_logit",
            usage: v.usage,
        })
    }
    fn classify(&self, r: &ClassifyRequest) -> Result<ClassifyResponse> {
        #[derive(Deserialize)]
        struct Item {
            index: usize,
            label: String,
            score: f64,
        }
        #[derive(Deserialize)]
        struct Response {
            model: String,
            results: Vec<Item>,
            multi_label: bool,
            score_type: String,
            hypothesis_template: String,
            usage: crate::domain::Usage,
        }
        let v: Response = self.call("classify", r)?;
        let expected = if r.multi_label {
            "independent_entailment"
        } else {
            "exclusive_entailment"
        };
        ensure!(
            v.score_type == expected && v.multi_label == r.multi_label,
            "invalid isolated classification score type"
        );
        Ok(ClassifyResponse {
            model: v.model,
            results: v
                .results
                .into_iter()
                .map(|x| ClassifiedLabel {
                    index: x.index,
                    label: x.label,
                    score: x.score,
                })
                .collect(),
            multi_label: v.multi_label,
            score_type: expected,
            hypothesis_template: v.hypothesis_template,
            usage: v.usage,
        })
    }
    fn model_card(&self) -> ModelCard {
        let mut card = self.facts.lock().card.clone();
        if let Some(error) = self.worker.try_lock().and_then(|w| w.health_error()) {
            card.loaded = false;
            card.runtime.compatible = false;
            card.runtime.error = Some(error.clone());
            card.error = Some(error);
        }
        card
    }
    fn execution_settings(&self) -> Value {
        let mut settings = self.facts.lock().settings.clone();
        settings.insert("worker_isolation".into(), super::support());
        Value::Object(settings)
    }
    fn diagnostics(&self) -> Option<Value> {
        self.facts.lock().diagnostics.clone()
    }
}

fn read_frame(reader: &mut impl BufRead) -> Result<Option<String>> {
    let mut line = String::new();
    let n = std::io::Read::take(&mut *reader, FRAME_LIMIT + 1).read_line(&mut line)?;
    if n == 0 {
        return Ok(None);
    }
    ensure!(
        n as u64 <= FRAME_LIMIT && line.ends_with('\n'),
        "invalid isolated worker frame"
    );
    Ok(Some(line))
}
fn reply(model: &dyn DecisionModel, facts: &mut Facts, result: Result<Value>) -> Reply {
    let (ok, error, fault) = match result {
        Ok(value) => (Some(value), None, None),
        Err(error) => {
            let fault = error.downcast_ref::<Fault>().map(|f| f.as_str().to_owned());
            (None, Some(format!("{error:#}")), fault)
        }
    };
    let card = model.model_card();
    let changed_card = (card != facts.card).then(|| card.clone());
    facts.card = card;
    let diagnostics = model.diagnostics();
    let changed_diagnostics = (diagnostics != facts.diagnostics).then(|| match &diagnostics {
        Some(value) => DiagnosticsChange::Value(value.clone()),
        None => DiagnosticsChange::Clear,
    });
    facts.diagnostics = diagnostics;
    Reply {
        ok,
        error,
        fault,
        card: changed_card,
        diagnostics: changed_diagnostics,
    }
}
/// This special entry runs before tracing, HTTP identities and API state.
pub fn run() -> Result<()> {
    super::require_confined()?;
    let mut input = BufReader::new(std::io::stdin());
    let line = read_frame(&mut input)?.context("isolated worker has no specification")?;
    let spec: Spec = serde_json::from_str(&line)?;
    let config = spec.config()?;
    ensure!(
        !cache::is_community(&config.model)
            && config.model != cache::COREML_MULTILINGUAL_ID
            && !cache::is_native_server(&config.model),
        "unexpected isolated engine binding"
    );
    let manifest = cache::ModelManifest::for_id(&config.model)?;
    let root = config
        .cache_dir
        .join("models")
        .join(&config.model)
        .join(&manifest.revision);
    let model = crate::execution::load_direct(&config, root)?;
    let mut facts = Facts::capture(model.as_ref())?;
    let mut output = std::io::stdout().lock();
    writeln!(output, "{}", serde_json::to_string(&facts.ready())?)?;
    output.flush()?;
    while let Some(line) = read_frame(&mut input)? {
        let call: Call = serde_json::from_str(&line)?;
        let result = (|| -> Result<Value> {
            match call.method.as_str() {
                "decide" => {
                    let r: SystemOneRequest = serde_json::from_value(call.body)?;
                    r.validate()?;
                    serde_json::to_value(model.decide(&r)?).map_err(Into::into)
                }
                "extract" => {
                    let r: ExtractRequest = serde_json::from_value(call.body)?;
                    r.validate()?;
                    serde_json::to_value(model.extract(&r)?).map_err(Into::into)
                }
                "rerank" => {
                    let r: RerankRequest = serde_json::from_value(call.body)?;
                    r.validate()?;
                    serde_json::to_value(model.rerank(&r)?).map_err(Into::into)
                }
                "classify" => {
                    let r: ClassifyRequest = serde_json::from_value(call.body)?;
                    r.validate()?;
                    serde_json::to_value(model.classify(&r)?).map_err(Into::into)
                }
                _ => bail!("unknown isolated worker method"),
            }
        })();
        let bytes = serde_json::to_vec(&reply(model.as_ref(), &mut facts, result))?;
        ensure!(
            bytes.len() <= crate::worker_io::WORKER_RESPONSE_LIMIT,
            "isolated response exceeds protocol limit"
        );
        output.write_all(&bytes)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InputSpec {
    spec: Spec,
    body: Value,
}
/// Tokenizer/head validation uses the same isolation boundary as inference.
pub fn input_integrity(config: &AppConfig, model: &str, body: &Value) -> Result<Value> {
    if config.isolation == crate::config::IsolationMode::Managed {
        return crate::benchmark::input_integrity_local(config, model, body);
    }
    let mut selected = config.clone();
    selected.model = model.into();
    let root = CacheManager::new(&selected)?.model_root(model)?;
    let mut command = Command::new(std::env::current_exe()?);
    crate::process_env::apply(&mut command);
    command.arg("__isolated-input-worker");
    let (mut command, _scope) = super::wrap(command, &[root], None)?;
    let child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut worker = WorkerIo::new(child)?;
    worker.send(&InputSpec {
        spec: Spec {
            cache_dir: config.cache_dir.clone(),
            model: model.into(),
            device: config.device.as_str().into(),
            explicit_home: config.llama_cpp_home.clone(),
        },
        body: body.clone(),
    })?;
    let line = worker.read(Duration::from_secs(180))?;
    let result: Value = serde_json::from_str(&line)?;
    if let Some(error) = result["error"].as_str() {
        bail!("isolated input validation failed: {error}")
    }
    result
        .get("ok")
        .cloned()
        .context("isolated input validation omitted its result")
}
pub fn run_input() -> Result<()> {
    super::require_confined()?;
    let mut input = BufReader::new(std::io::stdin());
    let line = read_frame(&mut input)?.context("input worker has no specification")?;
    let request: InputSpec = serde_json::from_str(&line)?;
    let config = request.spec.config()?;
    let result =
        match crate::benchmark::input_integrity_local(&config, &config.model, &request.body) {
            Ok(v) => json!({"ok":v}),
            Err(e) => json!({"error":format!("{e:#}")}),
        };
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
