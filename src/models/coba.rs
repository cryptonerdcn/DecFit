//! Fixed coba ternary ONNX graph, with a strict Laya marker input contract.
//! Sources and independent-reference scope are in THIRD_PARTY_NOTICES.md.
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

const ROW: usize = 512;
const HEAD: usize = 192;
const OPTION: usize = 48;
const QUESTIONS: usize = 32;
const OPTIONS: usize = 64;
const REQUEST: usize = QUESTIONS * ROW;
const SPECIAL: [(&str, u32); 7] = [
    ("<|padding|>", 1),
    ("<|endoftext|>", 50279),
    ("[UNK]", 50280),
    ("[CLS]", 50281),
    ("[SEP]", 50282),
    ("[PAD]", 50283),
    ("[MASK]", 50284),
];
struct Contract {
    tokenizer: Tokenizer,
    temperature: [f64; 3],
}
#[derive(Debug)]
struct Row {
    question: NormalizedQuestion,
    ids: Vec<i64>,
    markers: Vec<i64>,
}
#[derive(Debug)]
struct Plan {
    rows: Vec<Row>,
    sequence: usize,
    markers: usize,
}

fn load_contract(root: &Path) -> Result<Contract> {
    let decision: Value = serde_json::from_slice(&std::fs::read(root.join("decision.json"))?)?;
    let fixed: Value = serde_json::from_str(include_str!("../../assets/coba/decision.json"))?;
    if decision != fixed {
        bail!("coba decision configuration differs from the fixed contract")
    }
    let calibration: Value =
        serde_json::from_slice(&std::fs::read(root.join("calibration.json"))?)?;
    let fixed: Value = serde_json::from_str(include_str!("../../assets/coba/calibration.json"))?;
    if calibration != fixed {
        bail!("coba calibration container differs from the fixed contract")
    }
    let mut tokenizer = Tokenizer::from_file(root.join("tokenizer/tokenizer.json"))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    tokenizer
        .with_truncation(None)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    tokenizer.with_padding(None);
    for (text, id) in SPECIAL.iter() {
        if tokenizer.token_to_id(text) != Some(*id) {
            bail!("coba tokenizer special token differs")
        }
    }
    Ok(Contract {
        tokenizer,
        temperature: [1.02, 0.9, 0.86],
    })
}
impl Contract {
    fn encode(&self, text: &str) -> Result<Vec<i64>> {
        if SPECIAL.iter().any(|(token, _)| text.contains(token)) {
            bail!("coba input contains a reserved special token; input was not changed or sent")
        }
        Ok(self
            .tokenizer
            .encode(text, false)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .get_ids()
            .iter()
            .map(|v| i64::from(*v))
            .collect())
    }
    fn prepare(&self, request: &SystemOneRequest) -> Result<Plan> {
        request.validate_for(cache::COBA_CPU_ID)?;
        if request
            .model
            .as_deref()
            .is_some_and(|id| id != cache::COBA_CPU_ID)
        {
            bail!("request model differs from the loaded coba binding")
        }
        if request.questions.len() > QUESTIONS {
            bail!("coba supports at most {QUESTIONS} questions")
        }
        let state = self.encode(&crate::domain::render_state(&request.state)?)?;
        let mut rows = Vec::with_capacity(request.questions.len());
        for (id, q) in &request.questions {
            if q.kind == "noul"
                && q.criteria
                    .as_ref()
                    .and_then(Value::as_object)
                    .is_some_and(|m| m.keys().any(|k| !["false", "true"].contains(&k.as_str())))
            {
                bail!("coba noul criteria accepts only false and true")
            }
            let question = NormalizedQuestion::from_api(id, q)?;
            if question.instructions.is_empty() {
                bail!("coba instructions must not be empty")
            }
            if !(2..=OPTIONS).contains(&question.option_count()) {
                bail!("coba requires 2 to {OPTIONS} options")
            }
            let head = self.encode(&format!(
                "{} question: {}",
                question.kind.as_str(),
                question.instructions
            ))?;
            let mut options = Vec::with_capacity(question.option_count());
            for option in &question.option_texts {
                let ids = self.encode(&format!(" {option}"))?;
                if ids.len() > OPTION {
                    bail!("coba option exceeds {OPTION} tokens; input was not truncated")
                }
                options.push(ids);
            }
            let option_tokens = options.iter().map(|v| 1 + v.len()).sum::<usize>();
            // The author would shorten options below 16 free head tokens, or
            // shorten instructions to the free head budget. Reject both cases.
            if option_tokens + 16 > HEAD || head.len() > HEAD - option_tokens {
                bail!(
                    "coba question and options exceed the {HEAD} token head budget; input was not truncated"
                )
            }
            let mut ids = vec![50281];
            ids.extend(head);
            ids.push(50282);
            let mut markers = Vec::with_capacity(options.len());
            for option in options {
                markers.push(ids.len() as i64);
                ids.push(50284);
                ids.extend(option);
            }
            ids.push(50282);
            ids.extend_from_slice(&state);
            ids.push(50282);
            if ids.len() > ROW {
                bail!("coba row exceeds {ROW} tokens; input was not truncated")
            }
            rows.push(Row {
                question,
                ids,
                markers,
            });
        }
        let sequence = rows
            .iter()
            .map(|row| row.ids.len())
            .max()
            .context("missing coba rows")?;
        let markers = rows
            .iter()
            .map(|row| row.markers.len())
            .max()
            .context("missing coba markers")?;
        if sequence * rows.len() > REQUEST {
            bail!("coba padded request exceeds {REQUEST} tokens")
        }
        Ok(Plan {
            rows,
            sequence,
            markers,
        })
    }
}

/// Tokenizer-only planning. This does not load the graph or start a service.
pub fn input_integrity(root: &Path, body: &Value) -> Result<Value> {
    crate::domain::validate_request_fields(body)?;
    let plan = load_contract(root)?.prepare(&serde_json::from_value(body.clone())?)?;
    Ok(
        json!({"status":"verified_no_truncation", "source":"fixed coba tokenizer and strict marker/head/option/row planner",
        "input_strategy":"DecFit text/JSON rendering; special tokens and every truncating input rejected",
        "row_limit":ROW,"head_limit":HEAD,"option_limit":OPTION,
        "row_tokens":plan.rows.iter().map(|r|r.ids.len()).collect::<Vec<_>>(),
        "padded_tokens":plan.sequence*plan.rows.len(),"request_limit":REQUEST}),
    )
}
pub struct Coba {
    contract: Contract,
    session: Mutex<Session>,
    runtime: RuntimeInfo,
    failure: Mutex<Option<String>>,
    threads: usize,
}
impl Coba {
    pub fn load(config: &AppConfig, root: PathBuf) -> Result<Arc<Self>> {
        if config.model != cache::COBA_CPU_ID || config.device != Device::Cpu {
            bail!("coba requires its fixed CPU binding")
        }
        let contract = load_contract(&root)?;
        let manager = OnnxRuntimeManager::new()?;
        manager.initialize()?;
        let threads = super::onnx::cpu_threads()?;
        let session = super::onnx::cpu_session(
            &root.join("onnx/model.onnx"),
            threads,
            &[
                "input_ids",
                "attention_mask",
                "marker_pos",
                "marker_mask",
                "qtype",
            ],
            &["logits", "act_logits"],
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
fn softmax(values: &[f32], temperature: f64) -> Vec<f64> {
    let maximum = values.iter().copied().fold(f32::NEG_INFINITY, f32::max) as f64;
    let mut result = values
        .iter()
        .map(|v| ((*v as f64 - maximum) / temperature).exp())
        .collect::<Vec<_>>();
    let sum = result.iter().sum::<f64>();
    for p in &mut result {
        *p /= sum;
    }
    result
}
fn round4(value: f64) -> f64 {
    (value * 10000.0).round_ties_even() / 10000.0
}
fn answer(q: &NormalizedQuestion, p: &[f64]) -> Value {
    let top = p
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1).then_with(|| b.0.cmp(&a.0)))
        .unwrap()
        .0;
    let confidence = (p.len() as f64 * p[top] - 1.0) / (p.len() - 1) as f64;
    let probabilities = q
        .labels
        .iter()
        .cloned()
        .zip(p.iter().map(|p| round4(*p)))
        .collect::<IndexMap<_, _>>();
    match q.kind {
        QuestionKind::Choice => {
            json!({"type":"choice","choice":q.labels[top],"probabilities":probabilities,"confidence":round4(confidence.clamp(0.0,1.0))})
        }
        QuestionKind::Noul => json!({"type":"noul","noul":round4(p[1])}),
        QuestionKind::Score => {
            json!({"type":"score","score":round4(p.iter().enumerate().map(|(i,p)|i as f64 * p).sum()),
            "probabilities":probabilities,"confidence":round4(confidence.clamp(0.0,1.0)),
            "legend":q.criteria.as_ref().unwrap().as_array().unwrap().iter().enumerate().map(|(i,v)|(i.to_string(),v.clone())).collect::<IndexMap<_,_>>()})
        }
    }
}
fn execute(
    session: &mut Session,
    plan: &Plan,
    temperature: &[f64; 3],
    options: &RunOptions,
) -> Result<SystemOneResponse> {
    let n = plan.rows.len();
    let s = plan.sequence;
    let k = plan.markers;
    let mut ids = vec![50283i64; n * s];
    let mut attention = vec![0i64; n * s];
    let mut marker_pos = vec![0i64; n * k];
    let mut marker_mask = vec![false; n * k];
    let mut types = Vec::with_capacity(n);
    for (i, row) in plan.rows.iter().enumerate() {
        ids[i * s..i * s + row.ids.len()].copy_from_slice(&row.ids);
        attention[i * s..i * s + row.ids.len()].fill(1);
        marker_pos[i * k..i * k + row.markers.len()].copy_from_slice(&row.markers);
        marker_mask[i * k..i * k + row.markers.len()].fill(true);
        types.push(i64::from(row.question.kind.code()));
    }
    let output = session.run_with_options(ort::inputs![
        "input_ids"=>Tensor::from_array(([n,s],ids))?,"attention_mask"=>Tensor::from_array(([n,s],attention))?,
        "marker_pos"=>Tensor::from_array(([n,k],marker_pos))?,"marker_mask"=>Tensor::from_array(([n,k],marker_mask))?,
        "qtype"=>Tensor::from_array(([n],types))?],options)?;
    let (shape, logits) = output["logits"].try_extract_tensor::<f32>()?;
    let (act_shape, act) = output["act_logits"].try_extract_tensor::<f32>()?;
    if shape.to_vec() != vec![n as i64, k as i64]
        || act_shape.to_vec() != vec![n as i64, 2]
        || act.iter().any(|v| !v.is_finite())
    {
        bail!("coba output shape or action logits are invalid")
    }
    let mut answers = IndexMap::new();
    for (i, row) in plan.rows.iter().enumerate() {
        let values = &logits[i * k..i * k + row.markers.len()];
        if values.iter().any(|v| !v.is_finite()) {
            bail!("coba returned invalid option logits")
        }
        let p = softmax(values, temperature[row.question.kind.code() as usize]);
        answers.insert(row.question.id.clone(), answer(&row.question, &p));
    }
    Ok(SystemOneResponse {
        model: cache::COBA_CPU_ID.into(),
        answers,
        usage: Usage {
            input_tokens: plan.rows.iter().map(|r| r.ids.len()).sum(),
            output_tokens: 0,
        },
    })
}
impl DecisionModel for Coba {
    fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(Fault::ServiceDegraded, error));
        }
        let plan = self.contract.prepare(request)?;
        let mut session = self
            .session
            .try_lock_for(Duration::from_secs(1))
            .ok_or_else(|| {
                RuntimeUnavailable::error(
                    Fault::RequestBusy,
                    "coba session is busy; retry the request",
                )
            })?;
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(Fault::ServiceDegraded, error));
        }
        match super::onnx::with_deadline(Duration::from_secs(30), |options| {
            execute(&mut session, &plan, &self.contract.temperature, options)
        }) {
            Ok(result) => Ok(result),
            Err(error) if error.is::<super::onnx::DeadlineExceeded>() => {
                Err(RuntimeUnavailable::error(
                    Fault::RequestTimeout,
                    "coba request exceeded 30 seconds; retry with fewer questions",
                ))
            }
            Err(error) => {
                let message = format!("coba inference failed: {error}; restart with decfit up");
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
            id: cache::COBA_CPU_ID.into(),
            loaded: error.is_none(),
            runtime,
            error,
        }
    }
    fn execution_settings(&self) -> Value {
        json!({"evidence":"successful_session_builder","provider":"CPUExecutionProvider","actual_device":"cpu",
            "environment":crate::config::execution_environment(),"n_threads":self.threads,"parallel_execution":false,
            "request_batch_policy":"one request at a time; all original question rows padded together to the request maximum; no cross-request cache",
            "row_tokens":ROW,"head_tokens":HEAD,"option_tokens":OPTION,"questions":QUESTIONS,"options":OPTIONS,
            "request_padded_tokens":REQUEST,"inference_seconds":30,"input_strategy":"strict no-truncation marker planner; reserved special tokens rejected",
            "calibration":"fixed author type temperatures [1.02,0.9,0.86]; domain calibration quality unknown",
            "numeric_reference":"same fixed packed ONNX graph only; float checkpoint parity and task quality unknown"})
    }
}
