//! Decima's two ONNX graphs, prompt rendering and ordinal head in native Rust.
//! Adapted from amyrmahdy/decima 9705517e (Apache-2.0); see THIRD_PARTY_NOTICES.md.
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use indexmap::IndexMap;
use ort::{
    session::{RunOptions, Session},
    value::Tensor,
};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use tokenizers::{Encoding, NormalizedString, Normalizer, Tokenizer};

use crate::config::AppConfig;
use crate::domain::{
    Question, QuestionKind, SystemOneRequest, SystemOneResponse, Usage, render_state,
};
use crate::runtime::{RuntimeInfo, onnx::OnnxRuntimeManager};
use crate::service::{DecisionModel, ModelCard, RuntimeUnavailable};

const MAX_QUESTIONS: usize = 32;
const MAX_OPTIONS: usize = 255;
const MAX_REQUEST_TOKENS: usize = 16384;
const CACHE_BYTES: usize = 16 * 1024 * 1024;
const STATE_CACHE_BYTES: usize = 8 * 1024 * 1024;
const STATE_CACHE_ENTRIES: usize = 8;

// Only the measured Mac and Windows x86_64 FP32 routes use the larger cache.
// This is independent of thread count; every graph keeps its original shape.
fn full_state_cache_enabled(model: &str) -> bool {
    cfg!(any(
        target_os = "macos",
        all(target_os = "windows", target_arch = "x86_64")
    )) && model == crate::cache::DECIMA_CLEAN_FP32_ID
}

// Keep the measured four-thread scheduling change separate from cache scope.
// None applies no override; no thread-count request is changed by this policy.
fn session_intra_op_spinning(model: &str, threads: usize, windows_x86_64: bool) -> Option<bool> {
    (windows_x86_64 && model == crate::cache::DECIMA_CLEAN_FP32_ID && threads == 4).then_some(false)
}

// Arena is separate from cache/thread scope. Only a successful automatic
// six-thread managed placement may select it; explicit requests keep old use.
fn session_encoder_arena(
    model: &str,
    managed_up: bool,
    windows_x86_64: bool,
    selected_six: bool,
) -> bool {
    windows_x86_64 && managed_up && model == crate::cache::DECIMA_CLEAN_FP32_ID && selected_six
}

#[derive(Deserialize)]
struct Config {
    backbone: String,
    max_state_tokens: usize,
    max_choice_tokens: usize,
    temperature: f64,
    question_in_state: bool,
    question_in_choices: bool,
    choice_fit: bool,
    state_prefix: String,
    choice_prefix: String,
    ordinal: Ordinal,
}
#[derive(Deserialize)]
struct Ordinal {
    ord_g_w: Vec<f64>,
    ord_g_b: f64,
    ord_gap_w: Vec<f64>,
    ord_gap_b: f64,
}
struct Prepared {
    id: String,
    kind: QuestionKind,
    labels: Vec<String>,
    state: Encoding,
    choices: Vec<Encoding>,
}
#[derive(Clone)]
struct Encoded {
    shape: Vec<i64>,
    states: Vec<f32>,
    mask: Vec<i64>,
}
impl Encoded {
    fn bytes(&self) -> usize {
        self.states.len() * 4 + self.mask.len() * 8
    }

    fn retained_bytes(&self) -> Option<usize> {
        self.states
            .capacity()
            .checked_mul(std::mem::size_of::<f32>())?
            .checked_add(
                self.mask
                    .capacity()
                    .checked_mul(std::mem::size_of::<i64>())?,
            )?
            .checked_add(
                self.shape
                    .capacity()
                    .checked_mul(std::mem::size_of::<i64>())?,
            )?
            .checked_add(std::mem::size_of::<Self>())?
            // The two strong/weak reference counters are retained with the data.
            .checked_add(2 * std::mem::size_of::<usize>())
    }
}
struct StateEntry {
    key: Vec<u32>,
    encoded: Arc<Encoded>,
    bytes: usize,
}
struct StateCache {
    entries: VecDeque<StateEntry>,
    payload_bytes: usize,
    hits: u64,
    misses: u64,
}
impl Default for StateCache {
    fn default() -> Self {
        Self {
            entries: VecDeque::with_capacity(STATE_CACHE_ENTRIES),
            payload_bytes: 0,
            hits: 0,
            misses: 0,
        }
    }
}
impl StateCache {
    fn fixed_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.entries.capacity() * std::mem::size_of::<StateEntry>()
    }
    fn bytes(&self) -> usize {
        self.fixed_bytes() + self.payload_bytes
    }
    fn get(&mut self, key: &[u32]) -> Option<Arc<Encoded>> {
        if let Some(index) = self.entries.iter().position(|entry| entry.key == key) {
            let entry = self.entries.remove(index).unwrap();
            let value = entry.encoded.clone();
            self.entries.push_back(entry);
            self.hits += 1;
            Some(value)
        } else {
            self.misses += 1;
            None
        }
    }
    fn put(&mut self, key: Vec<u32>, encoded: Arc<Encoded>) {
        let Some(bytes) = encoded.retained_bytes().and_then(|n| {
            key.capacity()
                .checked_mul(std::mem::size_of::<u32>())?
                .checked_add(n)
        }) else {
            return;
        };
        if bytes > STATE_CACHE_BYTES.saturating_sub(self.fixed_bytes()) {
            return;
        }
        if let Some(index) = self.entries.iter().position(|entry| entry.key == key) {
            self.payload_bytes -= self.entries.remove(index).unwrap().bytes;
        }
        while self.entries.len() >= STATE_CACHE_ENTRIES || self.bytes() > STATE_CACHE_BYTES - bytes
        {
            let Some(entry) = self.entries.pop_front() else {
                return;
            };
            self.payload_bytes -= entry.bytes;
        }
        self.payload_bytes += bytes;
        self.entries.push_back(StateEntry {
            key,
            encoded,
            bytes,
        });
    }
}
struct Cached {
    key: Vec<Vec<u32>>,
    encoded: Arc<Encoded>,
}
#[derive(Default)]
struct Cache {
    entries: VecDeque<Cached>,
    bytes: usize,
    hits: u64,
    misses: u64,
}
impl Cache {
    fn get(&mut self, key: &[Vec<u32>]) -> Option<Arc<Encoded>> {
        if let Some(index) = self.entries.iter().position(|v| v.key == key) {
            let entry = self.entries.remove(index).unwrap();
            let result = entry.encoded.clone();
            self.entries.push_back(entry);
            self.hits += 1;
            Some(result)
        } else {
            self.misses += 1;
            None
        }
    }
    fn put(&mut self, key: Vec<Vec<u32>>, encoded: Arc<Encoded>) {
        let size = encoded.bytes();
        if size > CACHE_BYTES {
            return;
        }
        while self.bytes + size > CACHE_BYTES || self.entries.len() >= 16 {
            if let Some(v) = self.entries.pop_front() {
                self.bytes -= v.encoded.bytes();
            } else {
                break;
            }
        }
        self.bytes += size;
        self.entries.push_back(Cached { key, encoded });
    }
}
struct Engine {
    encoder: Session,
    scorer: Session,
    choices: Cache,
    last_state: Option<(Vec<u32>, Encoded)>,
    states: Option<StateCache>,
    encoder_runs: u64,
    scorer_runs: u64,
    state_hits: u64,
}
pub struct Decima {
    id: String,
    cfg: Config,
    tokenizer: Tokenizer,
    pad_id: i64,
    engine: Mutex<Engine>,
    runtime: RuntimeInfo,
    failure: Mutex<Option<String>>,
    intra_threads: usize,
    intra_op_spinning: Option<bool>,
    scorer_intra_op_spinning: Option<bool>,
    external_encoder_initializers: bool,
    encoder_cpu_arena: bool,
    // Startup-only placement in a dedicated service process; no global setting.
    cpu_placement: super::decima_windows_cpu::Placement,
}

fn normalized(text: &str) -> String {
    let mut value = NormalizedString::from(text);
    tokenizers::normalizers::unicode::NFC
        .normalize(&mut value)
        .expect("NFC is infallible");
    value.get().trim().to_owned()
}
fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(v) => v.clone(),
        Value::Object(_) | Value::Array(_) => render_state(value).expect("structured state"),
        _ => value.to_string(),
    }
}
fn round4(x: f64) -> f64 {
    (x * 10000.0).round_ties_even() / 10000.0
}
fn softmax(s: &[f64]) -> Vec<f64> {
    let max = s.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exp: Vec<_> = s.iter().map(|x| (x - max).exp()).collect();
    let sum: f64 = exp.iter().sum();
    exp.iter().map(|x| x / sum).collect()
}
fn probabilities(scores: &[f32], z: &[f32], cfg: &Config, kind: QuestionKind) -> Result<Vec<f64>> {
    let n = scores.len();
    let d = cfg.ordinal.ord_g_w.len();
    if n == 0 || z.len() != n * d || !scores.iter().chain(z).all(|x| x.is_finite()) {
        bail!("Decima scorer returned invalid values or dimensions")
    }
    let s: Vec<_> = scores
        .iter()
        .map(|x| (x / cfg.temperature as f32) as f64)
        .collect();
    let p = softmax(&s);
    if kind != QuestionKind::Score {
        return Ok(p);
    }
    let ord = &cfg.ordinal;
    let expected: f64 =
        p.iter().enumerate().map(|(i, p)| i as f64 * p).sum::<f64>() - (n - 1) as f64 / 2.0;
    let mean: Vec<f32> = (0..d)
        .map(|j| (0..n).map(|i| z[i * d + j]).sum::<f32>() / n as f32)
        .collect();
    let g = mean
        .iter()
        .zip(&ord.ord_g_w)
        .map(|(x, w)| *x as f64 * w)
        .sum::<f64>()
        + ord.ord_g_b
        + expected;
    let gaps: Vec<f64> = z
        .chunks_exact(d)
        .map(|row| {
            let x = row
                .iter()
                .zip(&ord.ord_gap_w)
                .map(|(x, w)| *x as f64 * w)
                .sum::<f64>()
                + ord.ord_gap_b;
            x.max(0.0) + (-x.abs()).exp().ln_1p() + 1e-3
        })
        .collect();
    let half = gaps.iter().sum::<f64>() / 2.0;
    let mut cumulative = 0.0;
    let mut previous = 1.0;
    let mut result = Vec::with_capacity(n);
    for gap in gaps.iter().take(n - 1) {
        cumulative += gap;
        let x = g - (cumulative - half);
        let sig = if x >= 0.0 {
            1.0 / (1.0 + (-x).exp())
        } else {
            let e = x.exp();
            e / (1.0 + e)
        };
        result.push((previous - sig).max(1e-7));
        previous = sig;
    }
    result.push(previous.max(1e-7));
    let sum: f64 = result.iter().sum();
    Ok(result.iter().map(|x| x / sum).collect())
}

fn text_contract_directory(root: &Path, model: &str) -> PathBuf {
    let precision = if model == crate::cache::DECIMA_CLEAN_INT8_ID {
        "int8"
    } else {
        "fp32"
    };
    root.join("onnx").join(precision)
}

fn load_text_contract(root: &Path, model: &str) -> Result<(PathBuf, Config, Tokenizer, i64)> {
    let base = text_contract_directory(root, model);
    let cfg: Config = serde_json::from_slice(&std::fs::read(base.join("decima.json"))?)?;
    if cfg.backbone != "jhu-clsp/mmBERT-base"
        || cfg.max_state_tokens != 512
        || cfg.max_choice_tokens != 64
        || !cfg.choice_fit
        || !cfg.question_in_state
        || !cfg.question_in_choices
        || !cfg.temperature.is_finite()
        || cfg.temperature <= 0.0
        || cfg.ordinal.ord_g_w.len() != 768
        || cfg.ordinal.ord_gap_w.len() != 768
        || cfg
            .ordinal
            .ord_g_w
            .iter()
            .chain(&cfg.ordinal.ord_gap_w)
            .any(|x| !x.is_finite())
    {
        bail!("Decima metadata differs from the fixed clean model contract")
    }
    let mut tokenizer = Tokenizer::from_file(base.join("tokenizer/tokenizer.json"))
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    tokenizer
        .with_truncation(None)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    tokenizer.with_padding(None);
    let pad_id = tokenizer
        .token_to_id("<pad>")
        .context("Decima tokenizer has no pad token")? as i64;
    Ok((base, cfg, tokenizer, pad_id))
}

const FP32_EXTERNAL_ENCODER: Option<&[u8]> = if cfg!(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "windows", target_arch = "x86_64")
)) {
    Some(include_bytes!(
        "../../assets/models/decima-clean-fp32-encoder-external.onnx"
    ))
} else {
    None
};
const FP32_EXTERNAL_ENCODER_SOURCE_SHA256: &str =
    "bb8751c4614fd60c2fa7d43edad4ff81b75316620060ec984e86be34978b378f";

fn prepare_external_encoder(base: &Path, model: &str, managed_up: bool) -> Result<Option<PathBuf>> {
    if !managed_up || model != crate::cache::DECIMA_CLEAN_FP32_ID {
        return Ok(None);
    }
    let Some(bytes) = FP32_EXTERNAL_ENCODER else {
        return Ok(None);
    };
    let manifest = crate::cache::ModelManifest::for_id(model)?;
    let original_is_pinned = manifest.assets.iter().any(|asset| {
        asset.name == "onnx/fp32/encoder.onnx"
            && asset.sha256 == FP32_EXTERNAL_ENCODER_SOURCE_SHA256
    });
    if !original_is_pinned {
        return Ok(None);
    }
    // ONNX external data is relative to the model file. The original encoder
    // stays in place and supplies the same fixed weight spans for mapping.
    let graph = base.join(".decfit-encoder-external.onnx");
    crate::safe_fs::atomic_write(&graph, bytes)?;
    Ok(Some(graph))
}

impl Decima {
    pub fn load(config: &AppConfig, root: PathBuf) -> Result<Arc<Self>> {
        Self::load_inner(config, root, false)
    }
    pub(crate) fn load_managed_up(config: &AppConfig, root: PathBuf) -> Result<Arc<Self>> {
        Self::load_inner(config, root, true)
    }
    fn load_inner(config: &AppConfig, root: PathBuf, managed_up: bool) -> Result<Arc<Self>> {
        if config.device != crate::config::Device::Cpu {
            bail!("Decima ONNX requires CPU")
        }
        let manager = OnnxRuntimeManager::new()?;
        let base = text_contract_directory(&root, &config.model);
        let external_encoder = if cfg!(target_os = "windows") {
            None
        } else {
            prepare_external_encoder(&base, &config.model, managed_up)?
        };

        let load_text = || load_text_contract(&root, &config.model);
        std::thread::scope(|scope| {
            // The mapped managed path has already verified the model assets.
            // The worker reads only the Rust text contract. The caller loads ORT.
            let text_worker = if external_encoder.is_some()
                && cfg!(all(target_os = "macos", target_arch = "aarch64"))
            {
                std::thread::Builder::new()
                    .name("decfit-text-loader".into())
                    .spawn_scoped(scope, load_text)
                    .ok()
            } else {
                None
            };

            if let Err(error) = manager.initialize() {
                if let Some(worker) = text_worker {
                    let _ = worker.join();
                }
                return Err(error);
            }
            let serial_text = if text_worker.is_none() {
                Some(load_text()?)
            } else {
                None
            };
            let graphs = (|| -> Result<_> {
                let mac_managed_up =
                    managed_up && cfg!(all(target_os = "macos", target_arch = "aarch64"));
                let default_thread_limit = if mac_managed_up { 6 } else { 4 };
                let default_threads =
                    super::onnx::cpu_threads_with_default_limit(default_thread_limit)?;
                let cpu_placement = if cfg!(all(target_os = "windows", target_arch = "x86_64"))
                    && managed_up
                    && config.model == crate::cache::DECIMA_CLEAN_FP32_ID
                {
                    super::decima_windows_cpu::Placement::for_owned_managed_up(
                        default_threads,
                        std::env::var_os("DECFIT_CPU_THREADS").is_some(),
                    )
                } else {
                    super::decima_windows_cpu::Placement::untouched(
                        default_threads,
                        "outside_managed_up_scope",
                    )
                };
                let encoder_cpu_arena = session_encoder_arena(
                    &config.model,
                    managed_up,
                    cfg!(all(target_os = "windows", target_arch = "x86_64")),
                    cpu_placement.selected_six(),
                );
                let intra_threads = cpu_placement.threads();
                let intra_op_spinning = session_intra_op_spinning(
                    &config.model,
                    intra_threads,
                    cfg!(all(target_os = "windows", target_arch = "x86_64")),
                );
                let intra_op_spinning = if cpu_placement.selected_six() {
                    Some(false)
                } else {
                    intra_op_spinning
                };
                let scorer_intra_op_spinning =
                    if managed_up && cfg!(all(target_os = "linux", target_arch = "x86_64")) {
                        Some(false)
                    } else {
                        intra_op_spinning
                    };
                let intra_op_spinning = if mac_managed_up
                    && intra_threads == 6
                    && std::env::var_os("DECFIT_CPU_THREADS").is_none()
                {
                    Some(false)
                } else {
                    intra_op_spinning
                };

                // On Windows the mapped encoder retains the measured arena policy.
                let external_encoder = if encoder_cpu_arena {
                    prepare_external_encoder(&base, &config.model, managed_up)?
                } else {
                    external_encoder
                };
                let external_encoder_initializers = external_encoder.is_some();
                let encoder_path = external_encoder.unwrap_or_else(|| base.join("encoder.onnx"));
                let encoder = super::onnx::cpu_session_with_spinning_and_arena(
                    &encoder_path,
                    intra_threads,
                    &["input_ids", "attention_mask"],
                    &["token_states"],
                    intra_op_spinning,
                    encoder_cpu_arena,
                )?;

                let scorer = super::onnx::cpu_session_with_spinning(
                    &base.join("scorer.onnx"),
                    intra_threads,
                    &["state_h", "state_mask", "choice_h", "choice_mask"],
                    &["scores", "z"],
                    scorer_intra_op_spinning,
                )?;
                Ok((
                    encoder,
                    scorer,
                    external_encoder_initializers,
                    intra_threads,
                    intra_op_spinning,
                    scorer_intra_op_spinning,
                    cpu_placement,
                    encoder_cpu_arena,
                ))
            })();
            // Keep text-contract failures ahead of session-creation failures.
            let (_, cfg, tokenizer, pad_id) = match text_worker {
                Some(worker) => worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("Decima text loader panicked"))??,
                None => serial_text.expect("serial Decima text loaded"),
            };
            let (
                encoder,
                scorer,
                external_encoder_initializers,
                intra_threads,
                intra_op_spinning,
                scorer_intra_op_spinning,
                cpu_placement,
                encoder_cpu_arena,
            ) = graphs?;
            Ok(Arc::new(Self {
                id: config.model.clone(),
                cfg,
                tokenizer,
                pad_id,
                engine: Mutex::new(Engine {
                    encoder,
                    scorer,
                    choices: Cache::default(),
                    last_state: None,
                    states: full_state_cache_enabled(&config.model).then(StateCache::default),
                    encoder_runs: 0,
                    scorer_runs: 0,
                    state_hits: 0,
                }),
                runtime: manager.info(),
                failure: Mutex::new(None),
                intra_threads,
                intra_op_spinning,
                scorer_intra_op_spinning,
                external_encoder_initializers,
                encoder_cpu_arena,
                cpu_placement,
            }))
        })
    }
    fn prepare(&self, request: &SystemOneRequest) -> Result<Vec<Prepared>> {
        TextContract {
            id: &self.id,
            cfg: &self.cfg,
            tokenizer: &self.tokenizer,
        }
        .prepare(request)
    }
}

struct TextContract<'a> {
    id: &'a str,
    cfg: &'a Config,
    tokenizer: &'a Tokenizer,
}
impl TextContract<'_> {
    fn encode_text(&self, input: &str) -> Result<Encoding> {
        self.tokenizer
            .encode(input, true)
            .map_err(|e| anyhow::anyhow!(e.to_string()))
    }
    fn choice(&self, question: &str, option: &str) -> Result<Encoding> {
        let opt = normalized(option);
        let prefix = &self.cfg.choice_prefix;
        let full = format!("{prefix}{}", normalized(&format!("{question} {option}")));
        let row = self.encode_text(&full)?;
        if row.len() <= self.cfg.max_choice_tokens {
            return Ok(row);
        }
        let words: Vec<_> = question.split_whitespace().collect();
        let (mut lo, mut hi) = (0, words.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let v = format!("{prefix}{} … {opt}", words[..mid].join(" "));
            if self.encode_text(&v)?.len() <= self.cfg.max_choice_tokens {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let rendered = if lo == 0 {
            format!("{prefix}{opt}")
        } else {
            format!("{prefix}{} … {opt}", words[..lo].join(" "))
        };
        let row = self.encode_text(&rendered)?;
        if row.len() > self.cfg.max_choice_tokens {
            bail!("Decima option exceeds 64 tokens; option is not truncated")
        }
        Ok(row)
    }
    fn prepare(&self, request: &SystemOneRequest) -> Result<Vec<Prepared>> {
        request.validate()?;
        if request
            .model
            .as_ref()
            .is_some_and(|m| m.as_str() != self.id)
        {
            bail!("requested model is not loaded")
        }
        if request.questions.len() > MAX_QUESTIONS {
            bail!("Decima accepts at most {MAX_QUESTIONS} questions")
        }
        let state = render_state(&request.state)?;
        let mut tokens = 0;
        let mut out = Vec::new();
        for (id, spec) in &request.questions {
            let (kind, q, labels, choices) = compile_question(id, spec)?;
            let state_text = if self.cfg.question_in_state {
                format!("{q}\n{state}")
            } else {
                state.clone()
            };
            let state = self.encode_text(&format!(
                "{}{}",
                self.cfg.state_prefix,
                normalized(&state_text)
            ))?;
            if state.len() > self.cfg.max_state_tokens {
                bail!("Decima question and state exceed 512 tokens; input is not truncated")
            }
            let choices: Vec<_> = choices
                .iter()
                .map(|c| self.choice(&q, c))
                .collect::<Result<_>>()?;
            tokens += state.len() + choices.iter().map(Encoding::len).sum::<usize>();
            if tokens > MAX_REQUEST_TOKENS {
                bail!(
                    "Decima request exceeds {MAX_REQUEST_TOKENS} encoded tokens; reduce questions/options"
                )
            }
            out.push(Prepared {
                id: id.clone(),
                kind,
                labels,
                state,
                choices,
            });
        }
        Ok(out)
    }
}

/// Use the same tokenizer and request plan as inference, without loading model graphs.
pub fn input_integrity(root: &Path, model: &str, body: &Value) -> Result<Value> {
    let (_, cfg, tokenizer, _) = load_text_contract(root, model)?;
    let contract = TextContract {
        id: model,
        cfg: &cfg,
        tokenizer: &tokenizer,
    };
    let request: SystemOneRequest = serde_json::from_value(body.clone())?;
    let rows = contract.prepare(&request)?;
    for (id, question) in &request.questions {
        let (_, text, _, options) = compile_question(id, question)?;
        for option in options {
            let full = format!(
                "{}{}",
                cfg.choice_prefix,
                normalized(&format!("{text} {option}"))
            );
            if contract.encode_text(&full)?.len() > cfg.max_choice_tokens {
                bail!("fixed Decima workload would fit duplicate question text; no request sent");
            }
        }
    }
    Ok(
        json!({"status":"verified_no_truncation", "source":"installed Decima tokenizer and shared strict request plan before HTTP requests",
        "state_tokens":rows.iter().map(|q|q.state.len()).collect::<Vec<_>>(),
        "option_tokens":rows.iter().map(|q|q.choices.iter().map(Encoding::len).collect::<Vec<_>>()).collect::<Vec<_>>()}),
    )
}

fn compile_question(
    id: &str,
    spec: &Question,
) -> Result<(QuestionKind, String, Vec<String>, Vec<String>)> {
    let kind = QuestionKind::parse(&spec.kind)?;
    let mut q = if spec.instructions.is_null() {
        id.to_owned()
    } else {
        text(&spec.instructions)
    };
    let criteria = spec.criteria.as_ref();
    let (labels, choices) = match kind {
        QuestionKind::Choice => {
            let (labels, choices): (Vec<String>, Vec<String>) = match criteria {
                Some(Value::Object(v)) => v
                    .iter()
                    .map(|(k, v)| {
                        let description = text(v);
                        (
                            k.clone(),
                            if description.trim().is_empty() {
                                k.clone()
                            } else {
                                format!("{k}: {description}")
                            },
                        )
                    })
                    .unzip(),
                Some(Value::Array(v)) => {
                    let v = v.iter().map(text).collect::<Vec<_>>();
                    (v.clone(), v)
                }
                _ => bail!("Decima choice needs criteria"),
            };
            if !(2..=MAX_OPTIONS).contains(&labels.len()) {
                bail!("Decima choice needs 2–255 options")
            }
            (labels, choices)
        }
        QuestionKind::Score => {
            let v = criteria
                .and_then(Value::as_array)
                .context("Decima score needs levels")?;
            if !(2..=10).contains(&v.len()) {
                bail!("Decima score needs 2–10 levels")
            }
            let levels = v.iter().map(text).collect::<Vec<_>>();
            (levels.clone(), levels)
        }
        QuestionKind::Noul => {
            if let Some(Value::Object(v)) = criteria {
                let yes = v
                    .get("true")
                    .map(text)
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let no = v
                    .get("false")
                    .map(text)
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                if !yes.is_empty() || !no.is_empty() {
                    q = format!(
                        "{q}\nTrue if: {}\nFalse if: {}",
                        if yes.is_empty() { "—" } else { &yes },
                        if no.is_empty() { "—" } else { &no }
                    );
                }
            }
            (
                vec!["yes".into(), "no".into()],
                vec!["yes".into(), "no".into()],
            )
        }
    };
    Ok((kind, q, labels, choices))
}

fn encode(
    session: &mut Session,
    rows: &[Encoding],
    pad: i64,
    hidden: usize,
    options: &RunOptions,
) -> Result<Encoded> {
    let width = rows
        .iter()
        .map(Encoding::len)
        .max()
        .context("empty Decima encoding")?;
    let mut ids = vec![pad; rows.len() * width];
    let mut mask = vec![0_i64; ids.len()];
    for (i, row) in rows.iter().enumerate() {
        for (j, id) in row.get_ids().iter().enumerate() {
            ids[i * width + j] = *id as i64;
            mask[i * width + j] = 1;
        }
    }
    let dims = vec![rows.len() as i64, width as i64];
    let result = session.run_with_options(
        ort::inputs!["input_ids"=>Tensor::from_array((dims.clone(),ids))?,
        "attention_mask"=>Tensor::from_array((dims,mask.clone()))?],
        options,
    )?;
    let (shape, data) = result["token_states"].try_extract_tensor::<f32>()?;
    if shape.to_vec() != vec![rows.len() as i64, width as i64, hidden as i64]
        || !data.iter().all(|v| v.is_finite())
    {
        bail!("Decima encoder returned invalid dimensions or values")
    }
    Ok(Encoded {
        shape: shape.to_vec(),
        states: data.to_vec(),
        mask,
    })
}
impl Engine {
    fn execute(
        &mut self,
        prepared: &[Prepared],
        cfg: &Config,
        pad: i64,
        options: &RunOptions,
    ) -> Result<SystemOneResponse> {
        let mut answers = IndexMap::new();
        let mut input_tokens = 0;
        for q in prepared {
            let key: Vec<_> = q.choices.iter().map(|r| r.get_ids().to_vec()).collect();
            let ch = if let Some(v) = self.choices.get(&key) {
                v
            } else {
                let v = Arc::new(encode(
                    &mut self.encoder,
                    &q.choices,
                    pad,
                    cfg.ordinal.ord_g_w.len(),
                    options,
                )?);
                self.encoder_runs += 1;
                self.choices.put(key, v.clone());
                v
            };
            let state_key = q.state.get_ids();
            let (state_shape, state_data, state_mask) = if let Some(cache) = &mut self.states {
                // Keep the retained encoding shared until the scorer's owned
                // inputs are made. Do not copy it into another Encoded value.
                let state = if let Some(value) = cache.get(state_key) {
                    self.state_hits += 1;
                    value
                } else {
                    let value = Arc::new(encode(
                        &mut self.encoder,
                        std::slice::from_ref(&q.state),
                        pad,
                        cfg.ordinal.ord_g_w.len(),
                        options,
                    )?);
                    self.encoder_runs += 1;
                    cache.put(state_key.to_vec(), value.clone());
                    value
                };
                (
                    state.shape.clone(),
                    state.states.clone(),
                    state.mask.clone(),
                )
            } else {
                // The unqualified platform/INT8 routes retain their original
                // latest-state path and owned scorer buffers.
                let state = if let Some((key, v)) = &self.last_state
                    && key == state_key
                {
                    self.state_hits += 1;
                    v.clone()
                } else {
                    let v = encode(
                        &mut self.encoder,
                        std::slice::from_ref(&q.state),
                        pad,
                        cfg.ordinal.ord_g_w.len(),
                        options,
                    )?;
                    self.encoder_runs += 1;
                    self.last_state = Some((state_key.to_vec(), v.clone()));
                    v
                };
                (state.shape, state.states, state.mask)
            };
            let outputs = self.scorer.run_with_options(
                ort::inputs![
                    "state_h"=>Tensor::from_array((state_shape.clone(),state_data))?,
                    "state_mask"=>Tensor::from_array((vec![1,state_shape[1]],state_mask))?,
                    "choice_h"=>Tensor::from_array((ch.shape.clone(),ch.states.clone()))?,
                    "choice_mask"=>Tensor::from_array((ch.shape[..2].to_vec(),ch.mask.clone()))?
                ],
                options,
            )?;
            let (score_shape, scores) = outputs["scores"].try_extract_tensor::<f32>()?;
            let (z_shape, z) = outputs["z"].try_extract_tensor::<f32>()?;
            if score_shape.to_vec() != vec![q.labels.len() as i64]
                || z_shape.to_vec() != vec![q.labels.len() as i64, cfg.ordinal.ord_g_w.len() as i64]
            {
                bail!("Decima scorer output dimensions differ from the request")
            }
            let p = probabilities(scores, z, cfg, q.kind)?;
            answers.insert(q.id.clone(), answer(q, &p));
            self.scorer_runs += 1;
            input_tokens += q.state.len() + q.choices.iter().map(Encoding::len).sum::<usize>();
        }
        Ok(SystemOneResponse {
            model: String::new(),
            answers,
            usage: Usage {
                input_tokens,
                output_tokens: 0,
            },
        })
    }
}
fn answer(q: &Prepared, p: &[f64]) -> Value {
    let top = p
        .iter()
        .enumerate()
        .max_by(|(i, a), (j, b)| a.total_cmp(b).then_with(|| j.cmp(i)))
        .unwrap()
        .0;
    let confidence = ((p.len() as f64 * p[top] - 1.0) / (p.len() - 1) as f64).clamp(0.0, 1.0);
    match q.kind {
        QuestionKind::Noul => json!({"type":"noul","noul":round4(p[0])}),
        QuestionKind::Choice => {
            json!({"type":"choice","choice":q.labels[top],"confidence":round4(confidence),
            "probabilities":q.labels.iter().zip(p).map(|(k,p)| (k.clone(),json!(round4(*p)))).collect::<IndexMap<_,_>>()})
        }
        QuestionKind::Score => {
            json!({"type":"score","score":round4(p.iter().enumerate().map(|(i,p)| i as f64*p).sum()),
            "confidence":round4(confidence),"legend":q.labels.iter().enumerate().map(|(i,v)| (i.to_string(),v)).collect::<IndexMap<_,_>>(),
            "probabilities":p.iter().enumerate().map(|(i,p)| (i.to_string(),round4(*p))).collect::<IndexMap<_,_>>()})
        }
    }
}
impl DecisionModel for Decima {
    fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(
                crate::diagnostics::Fault::ServiceDegraded,
                error,
            ));
        }
        let prepared = self.prepare(request)?;
        let mut engine = self
            .engine
            .try_lock_for(Duration::from_secs(1))
            .ok_or_else(|| {
                RuntimeUnavailable::error(
                    crate::diagnostics::Fault::RequestBusy,
                    "Decima session is busy; retry the request",
                )
            })?;
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(
                crate::diagnostics::Fault::ServiceDegraded,
                error,
            ));
        }
        match super::onnx::with_deadline(Duration::from_secs(30), |options| {
            engine.execute(&prepared, &self.cfg, self.pad_id, options)
        }) {
            Ok(mut result) => {
                result.model = self.id.clone();
                Ok(result)
            }
            Err(error) => {
                if error.is::<super::onnx::DeadlineExceeded>() {
                    return Err(RuntimeUnavailable::error(
                        crate::diagnostics::Fault::RequestTimeout,
                        "Decima request exceeded the 30 second inference limit; retry with fewer questions or options",
                    ));
                }
                let message = format!("Decima inference failed: {error}; restart with decfit up");
                *self.failure.lock() = Some(message.clone());
                Err(RuntimeUnavailable::error(
                    crate::diagnostics::Fault::ServiceDegraded,
                    message,
                ))
            }
        }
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
    fn diagnostics(&self) -> Option<Value> {
        self.engine.try_lock().map(|e| json!({"mode":"native two-stage ONNX CPU; one request graph at a time",
            "question_execution":"independent original shapes; matches upstream decide; upstream multi-question padded batches can differ numerically",
            "threads":self.intra_threads,"encoder_runs":e.encoder_runs,"scorer_runs":e.scorer_runs,"exact_state_hits":e.state_hits,
            "option_cache":{"hits":e.choices.hits,"misses":e.choices.misses,"bytes":e.choices.bytes,"limit_bytes":CACHE_BYTES},
            "state_cache":{"active":e.states.is_some(),
                "hits":e.states.as_ref().map_or(0,|cache|cache.hits),
                "misses":e.states.as_ref().map_or(0,|cache|cache.misses),
                "entries":e.states.as_ref().map_or(0,|cache|cache.entries.len()),
                "bytes":e.states.as_ref().map_or(0,StateCache::bytes),
                "entry_limit":STATE_CACHE_ENTRIES,"limit_bytes":STATE_CACHE_BYTES,
                "accounting":"complete key and tensor/mask/shape allocation capacities, cache/entry and Arc bookkeeping; allocator overhead and input buffers are not measured"},
            "limits":{"questions":MAX_QUESTIONS,"choice_options":MAX_OPTIONS,"state_with_question_tokens":512,
                "option_tokens":64,"request_encoded_tokens":MAX_REQUEST_TOKENS,"inference_seconds":30},
            "truncation":"state and options rejected on overflow; only the duplicate question in an option is fitted at a word boundary"}))
    }
    fn execution_settings(&self) -> Value {
        json!({"evidence":"successful_session_builder", "environment":crate::config::execution_environment(),
            "provider":"CPUExecutionProvider", "n_threads":self.intra_threads,"parallel_execution":false,
            "cpu_placement":self.cpu_placement.settings(),
            "cpu_sessions":{
                "encoder":{"intra_op_spinning_override":self.intra_op_spinning,
                    "arena_allocator_enabled":self.encoder_cpu_arena,
                    "initializer_storage":if self.external_encoder_initializers {
                        "fixed_external_spans"
                    } else {
                        "inline_graph"
                    }},
                "scorer":{"intra_op_spinning_override":self.scorer_intra_op_spinning,
                    "arena_allocator_enabled":false},
                "null_policy":"runtime default; no override applied",
                "selection_scope":if self.cpu_placement.selected_six() {
                    "ticket-verified managed up Windows x86_64 FP32; automatic six threads after successful highest-class process affinity set"
                } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) && self.intra_op_spinning.is_some() {
                    "ticket-verified managed up macOS ARM64 Decima clean FP32 CPU, automatic six threads, encoder intra-op spinning disabled, scorer runtime default"
                } else if self.intra_op_spinning.is_some() {
                    "Windows x86_64 Decima clean FP32 CPU; effective n_threads=4"
                } else if self.scorer_intra_op_spinning.is_some() {
                    "ticket-verified managed up Linux x86_64 Decima clean FP32 CPU, scorer intra-op spinning disabled, encoder runtime default"
                } else { "runtime defaults" }
            },
            "request_batch_policy":"one request at a time; each question keeps its independent original graph shape",
            "cache_policy":if full_state_cache_enabled(&self.id) {
                "complete option encodings LRU 16 entries / 16 MiB; exact complete state IDs LRU 8 entries / 8 MiB including key and tensor allocation capacities"
            } else {
                "complete option encodings only, LRU 16 entries / 16 MiB; latest complete state only; exact token identity"
            },
            "inference_seconds":30,"deadline_policy":"bounded 503 for this request; later requests use fresh RunOptions"})
    }
}
