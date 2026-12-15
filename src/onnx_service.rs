//! One CPU session adapter for ranking and NLI classification.
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ort::{
    session::{RunOptions, Session},
    value::Tensor,
};
use parking_lot::Mutex;
use tokenizers::{Encoding, Tokenizer};

use crate::cache::{BGE_ONNX_ID, MINILM_INT8_ONNX_ID, MINILM_ONNX_ID, MODERNBERT_ONNX_ID};
use crate::config::AppConfig;
use crate::diagnostics::Fault;
use crate::domain::{SystemOneRequest, SystemOneResponse, Usage};
use crate::runtime::RuntimeInfo;
use crate::runtime::onnx::OnnxRuntimeManager;
use crate::service::{DecisionModel, ModelCard, RuntimeUnavailable};
use crate::tasks::*;

pub struct OnnxService {
    id: String,
    tokenizer: Tokenizer,
    session: Mutex<Session>,
    runtime: RuntimeInfo,
    failure: Mutex<Option<String>>,
    pad_id: i64,
    token_types: bool,
    classes: usize,
    intra_threads: usize,
}

// Fixed graph/tokenizer/head contracts. New checkpoints select a contract;
// graph names alone do not establish task or score compatibility.
#[derive(Clone, Copy)]
struct GraphContract {
    pad_id: i64,
    token_types: bool,
    classes: usize,
    classify: bool,
    graph: &'static str,
}

impl GraphContract {
    fn for_id(id: &str) -> Result<Self> {
        match id {
            MINILM_ONNX_ID => Ok(Self {
                pad_id: 0,
                token_types: true,
                classes: 1,
                classify: false,
                graph: "onnx/model.onnx",
            }),
            MINILM_INT8_ONNX_ID => Ok(Self {
                pad_id: 0,
                token_types: true,
                classes: 1,
                classify: false,
                graph: if cfg!(any(
                    windows,
                    all(target_os = "linux", target_arch = "x86_64")
                )) {
                    "onnx/model_quint8_avx2.onnx"
                } else {
                    "onnx/model_qint8_arm64.onnx"
                },
            }),
            BGE_ONNX_ID => Ok(Self {
                pad_id: 1,
                token_types: false,
                classes: 1,
                classify: false,
                graph: "onnx/model.onnx",
            }),
            MODERNBERT_ONNX_ID => Ok(Self {
                pad_id: 50283,
                token_types: false,
                classes: 2,
                classify: true,
                graph: "onnx/model.onnx",
            }),
            _ => bail!("unknown ONNX model"),
        }
    }
}

impl OnnxService {
    pub fn load(config: &AppConfig, root: PathBuf) -> Result<Arc<Self>> {
        let manager = OnnxRuntimeManager::new()?;
        manager.initialize()?;
        Self::load_session(config, root, manager.info())
    }

    // The research caller initializes and verifies its platform library first.
    #[cfg(feature = "research-container")]
    pub fn load_research(
        config: &AppConfig,
        root: PathBuf,
        runtime: RuntimeInfo,
    ) -> Result<Arc<Self>> {
        Self::load_session(config, root, runtime)
    }

    fn load_session(config: &AppConfig, root: PathBuf, runtime: RuntimeInfo) -> Result<Arc<Self>> {
        let mut tokenizer = Tokenizer::from_file(root.join("tokenizer.json"))
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        tokenizer
            .with_truncation(None)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        tokenizer.with_padding(None);
        let contract = GraphContract::for_id(&config.model)?;
        let metadata: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join("config.json"))?)?;
        let pad_id = contract.pad_id;
        if metadata["pad_token_id"].as_i64() != Some(pad_id) {
            bail!("ONNX model padding differs from this adapter")
        }
        if contract.classify
            && (metadata["id2label"]["0"] != "entailment"
                || metadata["id2label"]["1"] != "not_entailment")
        {
            bail!("NLI label mapping differs from this adapter")
        }
        if config.model == BGE_ONNX_ID
            && (metadata["model_type"] != "xlm-roberta"
                || metadata["id2label"].as_object().map(|labels| labels.len()) != Some(1))
        {
            bail!("BGE scalar relevance head differs from the fixed contract")
        }
        let started = Instant::now();
        let intra_threads = {
            #[cfg(target_os = "linux")]
            {
                crate::platform::linux::threads()?
            }
            #[cfg(not(target_os = "linux"))]
            {
                4
            }
        };
        let session = crate::models::onnx::cpu_session_builder(intra_threads, None, false)?
            .commit_from_file(root.join(contract.graph))
            .map_err(builder_error)?;
        let expected_inputs = if contract.token_types {
            vec!["input_ids", "attention_mask", "token_type_ids"]
        } else {
            vec!["input_ids", "attention_mask"]
        };
        let names: Vec<_> = session.inputs().iter().map(|i| i.name()).collect();
        if names != expected_inputs
            || session.outputs().len() != 1
            || session.outputs()[0].name() != "logits"
        {
            bail!("ONNX graph inputs or outputs differ from the fixed adapter")
        }
        tracing::info!(model=%config.model, device="cpu", provider="CPUExecutionProvider", load_ms=started.elapsed().as_secs_f64()*1000.0, "ONNX session loaded");
        Ok(Arc::new(Self {
            id: config.model.clone(),
            tokenizer,
            session: Mutex::new(session),
            runtime,
            failure: Mutex::new(None),
            pad_id,
            token_types: contract.token_types,
            classes: contract.classes,
            intra_threads,
        }))
    }

    fn logits(&self, pairs: Vec<(&str, String)>) -> Result<(Vec<Vec<f32>>, usize)> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(Fault::ServiceDegraded, error));
        }
        let mut encoded = Vec::with_capacity(pairs.len());
        let mut tokens = 0;
        for (text, hypothesis) in pairs {
            let row = self
                .tokenizer
                .encode((text, hypothesis.as_str()), true)
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            if row.len() > MAX_PAIR_TOKENS {
                bail!(
                    "input pair has {} tokens; limit is {MAX_PAIR_TOKENS}; input is not truncated",
                    row.len()
                )
            }
            tokens += row.len();
            if tokens > MAX_REQUEST_TOKENS {
                bail!(
                    "request exceeds {MAX_REQUEST_TOKENS} tokens; reduce candidate count or text length"
                )
            }
            encoded.push(row);
        }
        let mut session = self
            .session
            .try_lock_for(Duration::from_secs(1))
            .ok_or_else(|| {
                RuntimeUnavailable::error(
                    Fault::RequestBusy,
                    "ONNX session is busy; retry the request",
                )
            })?;
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(Fault::ServiceDegraded, error));
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut results = Vec::with_capacity(encoded.len());
        for rows in encoded.chunks(8) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return self
                    .fail("ONNX inference exceeded 30 seconds; restart with decfit up".into());
            }
            let result = run_batch(
                &mut session,
                rows,
                self.pad_id,
                self.token_types,
                self.classes,
                remaining,
            );
            match result {
                Ok(logits) => results.extend(logits),
                Err(error) => {
                    return self.fail(format!(
                        "ONNX inference failed: {error}; restart with decfit up"
                    ));
                }
            }
        }
        Ok((results, tokens))
    }

    fn fail<T>(&self, message: String) -> Result<T> {
        *self.failure.lock() = Some(message.clone());
        Err(RuntimeUnavailable::error(Fault::ServiceDegraded, message))
    }
}

// Builder errors include a recoverable builder which is not Send + Sync.
fn builder_error<T: std::fmt::Display>(error: T) -> anyhow::Error {
    anyhow::anyhow!(error.to_string())
}

fn run_batch(
    session: &mut Session,
    rows: &[Encoding],
    pad_id: i64,
    types: bool,
    classes: usize,
    timeout: Duration,
) -> Result<Vec<Vec<f32>>> {
    let width = rows
        .iter()
        .map(Encoding::len)
        .max()
        .context("empty batch")?;
    let mut ids = vec![pad_id; rows.len() * width];
    let mut mask = vec![0_i64; ids.len()];
    let mut type_ids = vec![0_i64; ids.len()];
    for (r, row) in rows.iter().enumerate() {
        for i in 0..row.len() {
            ids[r * width + i] = row.get_ids()[i] as i64;
            mask[r * width + i] = row.get_attention_mask()[i] as i64;
            type_ids[r * width + i] = row.get_type_ids()[i] as i64;
        }
    }
    let shape = vec![rows.len() as i64, width as i64];
    let ids = Tensor::from_array((shape.clone(), ids))?;
    let mask = Tensor::from_array((shape.clone(), mask))?;
    let type_ids = Tensor::from_array((shape, type_ids))?;
    let options = Arc::new(RunOptions::new()?);
    let timed_out = Arc::new(AtomicBool::new(false));
    let signal = options.clone();
    let expired = timed_out.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let watchdog = std::thread::spawn(move || {
        if matches!(
            rx.recv_timeout(timeout),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            expired.store(true, Ordering::Release);
            let _ = signal.terminate();
        }
    });
    let outputs = if types {
        session.run_with_options(
            ort::inputs!["input_ids"=>ids,"attention_mask"=>mask,"token_type_ids"=>type_ids],
            &options,
        )
    } else {
        session.run_with_options(
            ort::inputs!["input_ids"=>ids,"attention_mask"=>mask],
            &options,
        )
    };
    let _ = tx.send(());
    watchdog
        .join()
        .map_err(|_| anyhow::anyhow!("ONNX timeout monitor exited"))?;
    if timed_out.load(Ordering::Acquire) {
        bail!("inference deadline exceeded")
    }
    let outputs = outputs?;
    let (shape, logits) = outputs
        .get("logits")
        .context("missing logits")?
        .try_extract_tensor::<f32>()?;
    if shape.to_vec() != vec![rows.len() as i64, classes as i64]
        || !logits.iter().all(|v| v.is_finite())
    {
        bail!("invalid output shape or non-finite logits")
    }
    Ok(logits.chunks(classes).map(|r| r.to_vec()).collect())
}

fn softmax(values: &[f32]) -> Vec<f64> {
    let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max) as f64;
    let exps: Vec<_> = values.iter().map(|v| (*v as f64 - max).exp()).collect();
    let sum: f64 = exps.iter().sum();
    exps.iter().map(|v| v / sum).collect()
}

impl DecisionModel for OnnxService {
    fn execution_settings(&self) -> serde_json::Value {
        serde_json::json!({"evidence":"successful_session_builder", "environment":crate::config::execution_environment(), "provider":"CPUExecutionProvider", "n_threads":self.intra_threads, "parallel_execution":false,
            "request_batch_policy":"up to 8 dynamic padded text pairs per graph run; bounded total tokens", "pair_batch_limit":8, "cache_policy":"no application output cache"})
    }
    fn decide(&self, _: &SystemOneRequest) -> Result<SystemOneResponse> {
        bail!(
            "this specialist model does not support System One; use {}",
            capabilities(&self.id).endpoint
        )
    }
    fn rerank(&self, request: &RerankRequest) -> Result<RerankResponse> {
        if GraphContract::for_id(&self.id)?.classify {
            bail!("this model does not support rerank")
        }
        request.validate()?;
        let pairs = request
            .documents
            .iter()
            .map(|doc| (request.query.as_str(), doc.clone()))
            .collect();
        let (logits, input_tokens) = self.logits(pairs)?;
        let mut results: Vec<_> = logits
            .iter()
            .enumerate()
            .map(|(index, row)| RankedDocument {
                index,
                relevance_score: row[0] as f64,
            })
            .collect();
        results.sort_by(|a, b| {
            b.relevance_score
                .total_cmp(&a.relevance_score)
                .then(a.index.cmp(&b.index))
        });
        results.truncate(request.top_n.unwrap_or(results.len()));
        Ok(RerankResponse {
            model: self.id.clone(),
            results,
            score_type: "relevance_logit",
            usage: Usage {
                input_tokens,
                output_tokens: 0,
            },
        })
    }
    fn classify(&self, request: &ClassifyRequest) -> Result<ClassifyResponse> {
        if !GraphContract::for_id(&self.id)?.classify {
            bail!("this model does not support classify")
        }
        request.validate()?;
        let pairs = request
            .labels
            .iter()
            .map(|label| {
                (
                    request.text.as_str(),
                    request.hypothesis_template.replacen("{}", label, 1),
                )
            })
            .collect();
        let (logits, input_tokens) = self.logits(pairs)?;
        let scores = if request.multi_label {
            logits.iter().map(|r| softmax(r)[0]).collect()
        } else {
            softmax(&logits.iter().map(|r| r[0]).collect::<Vec<_>>())
        };
        let mut results: Vec<_> = request
            .labels
            .iter()
            .zip(scores)
            .enumerate()
            .map(|(index, (label, score))| ClassifiedLabel {
                index,
                label: label.clone(),
                score,
            })
            .collect();
        results.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.index.cmp(&b.index)));
        Ok(ClassifyResponse {
            model: self.id.clone(),
            results,
            multi_label: request.multi_label,
            score_type: if request.multi_label {
                "independent_entailment"
            } else {
                "exclusive_entailment"
            },
            hypothesis_template: request.hypothesis_template.clone(),
            usage: Usage {
                input_tokens,
                output_tokens: 0,
            },
        })
    }
    fn model_card(&self) -> ModelCard {
        let error = self.failure.lock().clone();
        let mut runtime = self.runtime.clone();
        runtime.compatible = error.is_none();
        runtime.error = error.clone();
        ModelCard {
            id: self.id.clone(),
            loaded: error.is_none(),
            runtime,
            error,
        }
    }
}
