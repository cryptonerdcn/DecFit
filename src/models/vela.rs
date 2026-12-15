//! Vela 2.0's schema-conditioned FP32 graph and strict C/N/S contract.
//! Adapted from the pinned Apache-2.0 author engine; see THIRD_PARTY_NOTICES.md.
mod extract;
mod text_spans;
use crate::{
    cache,
    config::{AppConfig, Device},
    diagnostics::Fault,
    domain::{NormalizedQuestion, QuestionKind, SystemOneRequest, SystemOneResponse, Usage},
    runtime::{RuntimeInfo, onnx::OnnxRuntimeManager},
    service::{DecisionModel, ModelCard, RuntimeUnavailable},
};
use anyhow::{Context, Result, bail};
use indexmap::IndexMap;
use ort::{
    session::{RunOptions, Session},
    value::Tensor,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokenizers::Tokenizer;

const MAX_LENGTH: usize = 8192;
const MARKERS: [(&str, i64); 8] = [
    ("[Q]", 256000),
    ("[O]", 256001),
    ("[ABS]", 256002),
    ("[SEP_SCHEMA]", 256003),
    ("[SEG_user]", 256004),
    ("[SEG_answer]", 256005),
    ("[E]", 256006),
    ("[SEG_context]", 256007),
];
#[derive(Clone)]
struct QuestionPlan {
    id: String,
    kind: QuestionKind,
    labels: Vec<String>,
    criteria: Option<Value>,
    start: usize,
    count: usize,
    temperature: f64,
}
struct Prepared {
    ids: Vec<i64>,
    q_index: Vec<i64>,
    opt_index: Vec<i64>,
    questions: Vec<QuestionPlan>,
}
struct Contract {
    tokenizer: Tokenizer,
    calibration: Value,
}
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys = map.keys().collect::<Vec<_>>();
            keys.sort();
            let mut result = serde_json::Map::new();
            for key in keys {
                result.insert(key.clone(), canonical(&map[key]));
            }
            Value::Object(result)
        }
        Value::Array(values) => Value::Array(values.iter().map(canonical).collect()),
        _ => value.clone(),
    }
}
fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        _ => canonical(value).to_string(),
    }
}
fn role(key: &str) -> Option<&'static str> {
    match key.to_lowercase().as_str() {
        "request" | "user" | "prompt" => Some("user"),
        "source" | "context" | "document" | "tools" | "previous_answer" => Some("context"),
        "answer" | "response" => Some("answer"),
        _ => None,
    }
}
fn parts(state: &Value) -> Result<Vec<(&'static str, String)>> {
    let parsed = if let Value::String(s) = state {
        if s.trim().starts_with('{') {
            serde_json::from_str::<Value>(s)
                .ok()
                .filter(Value::is_object)
        } else {
            None
        }
    } else {
        None
    };
    let state = parsed.as_ref().unwrap_or(state);
    match state {
        Value::String(s) if !s.trim().is_empty() => Ok(vec![("user", s.clone())]),
        Value::Array(_) => Ok(vec![("user", text(state))]),
        Value::Object(values) if !values.is_empty() => {
            let mut result = Vec::new();
            for r in ["user", "context", "answer"] {
                let grouped = values
                    .iter()
                    .filter(|(key, _)| role(key).unwrap_or("context") == r)
                    .collect::<Vec<_>>();
                if grouped.is_empty() {
                    continue;
                }
                let content = if grouped.len() == 1 && role(grouped[0].0).is_some() {
                    text(grouped[0].1)
                } else {
                    grouped
                        .iter()
                        .map(|(k, v)| format!("{k}:\n{}", text(v)))
                        .collect::<Vec<_>>()
                        .join("\n\n")
                };
                if content.trim().is_empty() {
                    bail!("Vela state contains an empty {r} part")
                }
                result.push((r, content));
            }
            Ok(result)
        }
        _ => bail!("Vela state must be non-empty text, a JSON object or an array"),
    }
}
fn load_contract(root: &Path) -> Result<Contract> {
    let config: Value = serde_json::from_slice(&std::fs::read(root.join("config.json"))?)?;
    if config["max_length"] != 8192 || config["bos_token_id"] != 2 || config["eos_token_id"] != 1 {
        bail!("Vela metadata differs from the fixed contract")
    }
    for (name, id) in MARKERS {
        if config["marker_ids"][name] != id {
            bail!("Vela schema marker differs: {name}")
        }
    }
    let calibration: Value =
        serde_json::from_slice(&std::fs::read(root.join("calibration.json"))?)?;
    for kind in ["choice", "score", "set", "span"] {
        let t = calibration["temperature"][kind]
            .as_f64()
            .context("missing Vela type temperature")?;
        if !t.is_finite() || t <= 0. {
            bail!("invalid Vela temperature")
        }
    }
    let mut source: Value = serde_json::from_slice(&std::fs::read(root.join("tokenizer.json"))?)?;
    source["added_tokens"]
        .as_array_mut()
        .context("missing Vela added tokens")?
        .retain(|entry| !MARKERS.iter().any(|(name, _)| entry["content"] == *name));
    let mut tokenizer =
        Tokenizer::from_bytes(serde_json::to_vec(&source)?).map_err(|e| anyhow::anyhow!("{e}"))?;
    tokenizer
        .with_truncation(None)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    tokenizer.with_padding(None);
    Ok(Contract {
        tokenizer,
        calibration,
    })
}
impl Contract {
    fn encode(&self, value: &str) -> Result<Vec<i64>> {
        Ok(self
            .tokenizer
            .encode(value, false)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .get_ids()
            .iter()
            .map(|v| *v as i64)
            .collect())
    }
    fn prepare(&self, request: &SystemOneRequest) -> Result<Prepared> {
        request.validate()?;
        if request
            .model
            .as_deref()
            .is_some_and(|m| m != cache::VELA_CPU_ID)
        {
            bail!("request model differs from the loaded Vela binding")
        }
        if request.questions.len() > 32 {
            bail!("Vela supports at most 32 questions per request")
        }
        let parts = parts(&request.state)?;
        let mut ids = vec![2];
        let mut q_index = Vec::new();
        let mut opt_index = Vec::new();
        let mut questions = Vec::new();
        for (id, q) in &request.questions {
            let normalized = NormalizedQuestion::from_api(id, q)?;
            let instruction = if q.instructions.is_null() {
                String::new()
            } else {
                text(&q.instructions)
            };
            if !q.instructions.is_null() && instruction.trim().is_empty() {
                bail!("Vela instructions must not be empty")
            }
            let mut opts: Vec<(String, String)> = Vec::new();
            match normalized.kind {
                QuestionKind::Choice => {
                    if normalized.labels.len() < 2 {
                        bail!("Vela choice needs at least two options")
                    }
                    for key in &normalized.labels {
                        if key.trim().is_empty() {
                            bail!("Vela option name must not be blank")
                        }
                        let desc = q
                            .criteria
                            .as_ref()
                            .and_then(Value::as_object)
                            .and_then(|v| v.get(key));
                        let desc = match desc {
                            Some(v) if !v.is_null() => text(v),
                            _ => String::new(),
                        };
                        if !desc.is_empty() && desc.trim().is_empty() {
                            bail!("Vela option description must not be blank")
                        }
                        opts.push((
                            key.clone(),
                            if desc.is_empty() {
                                key.clone()
                            } else {
                                format!("{key}: {desc}")
                            },
                        ));
                    }
                }
                QuestionKind::Noul => {
                    for (key, label, fallback) in [
                        (
                            "false",
                            "no",
                            "No. The statement or question is not satisfied.",
                        ),
                        (
                            "true",
                            "yes",
                            "Yes. The statement or question is satisfied.",
                        ),
                    ] {
                        let value = q
                            .criteria
                            .as_ref()
                            .and_then(Value::as_object)
                            .and_then(|m| m.get(key));
                        let description = match value {
                            None | Some(Value::Null) => fallback.into(),
                            Some(v) => text(v),
                        };
                        if description.trim().is_empty() {
                            bail!("Vela noul criterion must not be blank")
                        }
                        opts.push((label.into(), format!("{label}: {description}")));
                    }
                }
                QuestionKind::Score => {
                    let levels = q
                        .criteria
                        .as_ref()
                        .and_then(Value::as_array)
                        .context("Vela score needs a level array")?;
                    if !(2..=10).contains(&levels.len()) {
                        bail!("Vela score needs 2 to 10 levels")
                    }
                    for value in levels {
                        if value.is_null() {
                            bail!("Vela score level must not be null")
                        };
                        let s = text(value);
                        if s.trim().is_empty() || opts.iter().any(|(name, _)| name == &s) {
                            bail!("Vela score levels must be non-blank and distinct")
                        };
                        opts.push((s.clone(), s));
                    }
                }
            }
            if opts.len() > 255 {
                bail!("Vela supports at most 255 options")
            }
            let q_pos = ids.len() as i64;
            ids.push(256000);
            ids.extend(self.encode(&instruction)?);
            let index = questions.len() as i64;
            let start = opt_index.len() / 3;
            for (_, description) in &opts {
                opt_index.extend([0, ids.len() as i64, index]);
                ids.push(256001);
                ids.extend(self.encode(description)?);
            }
            if normalized.kind != QuestionKind::Score {
                opt_index.extend([0, ids.len() as i64, index]);
                ids.push(256002);
            }
            q_index.extend([0, q_pos, 0, 0]);
            let key = if normalized.kind == QuestionKind::Score {
                "score"
            } else {
                "choice"
            };
            questions.push(QuestionPlan {
                id: id.clone(),
                kind: normalized.kind,
                labels: opts.iter().map(|(name, _)| name.clone()).collect(),
                criteria: q.criteria.clone(),
                start,
                count: opts.len(),
                temperature: self.calibration["temperature"][key].as_f64().unwrap(),
            });
            if ids.len() > MAX_LENGTH {
                bail!("Vela schema exceeds 8192 tokens; no input was truncated")
            }
        }
        ids.push(256003);
        let start = ids.len() as i64;
        for (r, value) in parts {
            ids.push(match r {
                "user" => 256004,
                "answer" => 256005,
                _ => 256007,
            });
            ids.extend(self.encode(&value)?);
            if ids.len() + 1 > MAX_LENGTH {
                bail!("Vela schema and state exceed 8192 tokens; no input was truncated")
            }
        }
        let end = ids.len() as i64;
        ids.push(1);
        for q in q_index.chunks_mut(4) {
            q[2] = start;
            q[3] = end;
        }
        Ok(Prepared {
            ids,
            q_index,
            opt_index,
            questions,
        })
    }
}
pub fn input_integrity(root: &Path, body: &Value) -> Result<Value> {
    if body["questions"].as_object().is_some_and(|q| {
        q.values()
            .any(|q| q["type"] == "span" || q["type"] == "set")
    }) {
        return extract_input_integrity(root, body);
    }
    let request = serde_json::from_value(body.clone())?;
    let plan = load_contract(root)?.prepare(&request)?;
    Ok(
        json!({"status":"verified_no_truncation","source":"fixed Vela tokenizer, unmodified text tokenizer markers and exact schema/part/index assembly","row_tokens":[plan.ids.len()],"input_strategy":"author typed state parts; no windows or truncation"}),
    )
}
pub fn validate_extract_request(body: &Value) -> Result<()> {
    extract::validate(body)
}
pub fn extract_input_integrity(root: &Path, body: &Value) -> Result<Value> {
    extract::integrity(root, body)
}
pub struct Vela {
    contract: Contract,
    session: Mutex<Session>,
    runtime: RuntimeInfo,
    failure: Mutex<Option<String>>,
    threads: usize,
}
impl Vela {
    pub fn load(config: &AppConfig, root: PathBuf) -> Result<Arc<Self>> {
        if config.device != Device::Cpu {
            bail!("Vela ONNX requires CPU")
        }
        let manager = OnnxRuntimeManager::new()?;
        manager.initialize()?;
        let contract = load_contract(&root)?;
        let threads = super::onnx::cpu_threads()?;
        let session = super::onnx::cpu_session(
            &root.join("onnx/model.onnx"),
            threads,
            &[
                "input_ids",
                "attention_mask",
                "q_index",
                "opt_index",
                "unit_index",
                "ent_index",
            ],
            &["opt_logits", "span_logits"],
        )?;
        Ok(Arc::new(Self {
            contract,
            session: Mutex::new(session),
            runtime: manager.info(),
            failure: Mutex::new(None),
            threads,
        }))
    }
}
fn execute(
    session: &mut Session,
    prepared: &Prepared,
    options: &RunOptions,
) -> Result<SystemOneResponse> {
    let result=session.run_with_options(ort::inputs![
        "input_ids"=>Tensor::from_array(([1,prepared.ids.len()],prepared.ids.clone()))?,
        "attention_mask"=>Tensor::from_array(([1,prepared.ids.len()],vec![1i64;prepared.ids.len()]))?,
        "q_index"=>Tensor::from_array(([prepared.questions.len(),4],prepared.q_index.clone()))?,
        "opt_index"=>Tensor::from_array(([prepared.opt_index.len()/3,3],prepared.opt_index.clone()))?,
        "unit_index"=>Tensor::from_array(([1,2],vec![0i64,0]))?,
        "ent_index"=>Tensor::from_array(([1,2],vec![0i64,0]))?],options)?;
    let (shape, logits) = result["opt_logits"].try_extract_tensor::<f32>()?;
    if shape.to_vec() != vec![(prepared.opt_index.len() / 3) as i64]
        || logits.iter().any(|v| !v.is_finite())
    {
        bail!("Vela returned invalid option logits")
    }
    let mut answers = IndexMap::new();
    for q in &prepared.questions {
        let values = &logits[q.start..q.start + q.count];
        let max = values
            .iter()
            .map(|v| *v as f64 / q.temperature)
            .fold(f64::NEG_INFINITY, f64::max);
        let mut p = values
            .iter()
            .map(|v| (*v as f64 / q.temperature - max).exp())
            .collect::<Vec<_>>();
        let sum = p.iter().sum::<f64>();
        for value in &mut p {
            *value /= sum;
        }
        let answer = match q.kind {
            QuestionKind::Noul => json!({"type":"noul","noul":p[1]}),
            QuestionKind::Choice => {
                let index = p
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(b.1).then_with(|| b.0.cmp(&a.0)))
                    .unwrap()
                    .0;
                let mut sorted = p.clone();
                sorted.sort_by(|a, b| b.total_cmp(a));
                json!({"type":"choice","choice":q.labels[index],"confidence":(sorted[0]-sorted[1]).clamp(0.,1.),"probabilities":q.labels.iter().cloned().zip(p.iter().copied()).collect::<IndexMap<_,_>>()})
            }
            QuestionKind::Score => {
                let mean = p.iter().enumerate().map(|(i, p)| i as f64 * p).sum::<f64>();
                let var = p
                    .iter()
                    .enumerate()
                    .map(|(i, p)| p * (i as f64 - mean).powi(2))
                    .sum::<f64>();
                let confidence = (1. - var / ((p.len() * p.len() - 1) as f64 / 12.)).clamp(0., 1.);
                let levels = q.criteria.as_ref().and_then(Value::as_array).unwrap();
                json!({"type":"score","score":mean,"confidence":confidence,"legend":levels.iter().enumerate().map(|(i,v)|(i.to_string(),v)).collect::<IndexMap<_,_>>(),"probabilities":p.iter().enumerate().map(|(i,p)|(i.to_string(),*p)).collect::<IndexMap<_,_>>()})
            }
        };
        answers.insert(q.id.clone(), answer);
    }
    Ok(SystemOneResponse {
        model: cache::VELA_CPU_ID.into(),
        answers,
        usage: Usage {
            input_tokens: prepared.ids.len(),
            output_tokens: 0,
        },
    })
}
impl DecisionModel for Vela {
    fn extract(
        &self,
        request: &crate::tasks::ExtractRequest,
    ) -> Result<crate::tasks::ExtractResponse> {
        self.extract_inner(request)
    }
    fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(Fault::ServiceDegraded, error));
        }
        let prepared = self.contract.prepare(request)?;
        let mut session = self
            .session
            .try_lock_for(Duration::from_secs(1))
            .ok_or_else(|| {
                RuntimeUnavailable::error(Fault::RequestBusy, "Vela session is busy; retry")
            })?;
        match super::onnx::with_deadline(Duration::from_secs(30), |options| {
            execute(&mut session, &prepared, options)
        }) {
            Ok(result) => Ok(result),
            Err(error) if error.is::<super::onnx::DeadlineExceeded>() => {
                Err(RuntimeUnavailable::error(
                    Fault::RequestTimeout,
                    "Vela exceeded its 30 second CPU inference limit; retry with less input",
                ))
            }
            Err(error) => {
                let message = format!("Vela inference failed: {error:#}; restart with decfit up");
                *self.failure.lock() = Some(message.clone());
                Err(RuntimeUnavailable::error(Fault::ServiceDegraded, message))
            }
        }
    }
    fn model_card(&self) -> ModelCard {
        let error = self.failure.lock().clone();
        let mut runtime = self.runtime.clone();
        runtime.compatible = error.is_none();
        runtime.error = error.clone();
        ModelCard {
            id: cache::VELA_CPU_ID.into(),
            loaded: error.is_none(),
            runtime,
            error,
        }
    }
    fn execution_settings(&self) -> Value {
        json!({"evidence":"successful_session_builder","n_threads":self.threads,"environment":crate::config::execution_environment(),"actual_device":"cpu","provider":"CPUExecutionProvider only; environment providers disabled","request_batch_policy":"one complete schema-conditioned request graph, at most 32 questions and 8192 tokens; no inter-request batching","cache_policy":"no cross-request computation reuse","input_policy":"author typed-state parts and marker-safe tokenizer; overflow rejected; windowing not integrated","extract_policy":{"state":"raw text; over=state; original Unicode code points","row_tokens":8192,"request_tokens":32768,"questions":32,"labels":64,"http_admissions":2,"threshold_source":"fixed author calibration or explicit request; local calibration quality unknown"},"numeric_reference":"fixed author Python ONNX engine; independent Torch parity and general quality unknown"})
    }
}
