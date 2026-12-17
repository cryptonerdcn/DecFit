//! Explicit task contracts; specialist scores are not System One answers.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::cache::{
    BGE_ONNX_ID, MINILM_INT8_ONNX_ID, MINILM_ONNX_ID, MODERNBERT_ONNX_ID, VISION_MPS_ID,
};
use crate::domain::{JsonMap, Usage};

pub const MAX_PAIRS: usize = 32;
pub const MAX_PAIR_TOKENS: usize = 512;
pub const MAX_REQUEST_TOKENS: usize = 8192;
pub const DEFAULT_TEMPLATE: &str = "This text is about {}.";
pub const JULIA_ROW_TOKENS: usize = 512;
pub const JULIA_REQUEST_TOKENS: usize = 32 * JULIA_ROW_TOKENS;
pub const JULIA_UPSTREAM_CONTEXT_TOKENS: usize = 8192;

pub const COBA_LIMITS: DecisionLimits = DecisionLimits {
    context_tokens: Some(512),
    row_tokens: Some(512),
    question_tokens: None,
    head_tokens: Some(192),
    option_tokens: Some(48),
    questions: Some(32),
    options: Some(64),
    score_levels: Some(10),
    request_encoded_tokens: Some(16384),
    inference_seconds: Some(30),
    overflow: "rejects all row/head/option overflow and reserved special tokens; no truncation",
    source: "src/models/coba.rs; fixed author decision.json and ONNX graph",
};
pub const COBA_CAPABILITIES: Capabilities = Capabilities {
    language: "English; other languages are unmeasured",
    language_scope: &["en"],
    language_source: "https://huggingface.co/ollaya-dev/coba-150m-ternary/tree/b5f7c77b93bc83559b1549c32026ee834a23280f",
    score_semantics: "ordinal expected level index; confidence is normalized top probability, not accuracy; noul=P(true); fixed author type temperatures",
    ..Capabilities::decision(
        true,
        "https://huggingface.co/ollaya-dev/coba-150m-ternary/tree/b5f7c77b93bc83559b1549c32026ee834a23280f",
        COBA_LIMITS,
    )
};

pub fn request_command(
    model: &str,
    port: u16,
    windows: bool,
    cache: Option<&std::path::Path>,
) -> String {
    let binary = if windows { ".\\decfit.exe" } else { "decfit" };
    let cache = cache
        .map(|path| {
            let text = path.to_string_lossy();
            let quoted = if windows {
                text.replace('\'', "''")
            } else {
                text.replace('\'', "'\\''")
            };
            format!(" --cache-dir '{quoted}'")
        })
        .unwrap_or_default();
    format!("{binary}{cache} --model {model} --port {port} request")
}

/// Use the selected private cache for authentication and TLS. No user language
/// environment, certificate flags, or credential preparation is needed.
pub async fn send_request(
    config: &crate::config::AppConfig,
    request: Option<serde_json::Value>,
    task: Option<&str>,
) -> Result<serde_json::Value> {
    let caps = capabilities(&config.model);
    let mut body = request.unwrap_or_else(|| {
        if task == Some("extract") {
            extract_example(&config.model)
        } else {
            example(&config.model)
        }
    });
    if !body.is_object() {
        bail!("request must be a JSON object")
    }
    if body
        .get("model")
        .is_some_and(|model| !model.is_null() && model.as_str() != Some(config.model.as_str()))
    {
        bail!("request model differs from the selected binding")
    }
    body["model"] = serde_json::json!(config.model);
    let endpoint = match task {
        None => crate::fit_plan::request_endpoint(&config.model, &body)?,
        Some("extract") => caps
            .extraction_endpoint
            .ok_or_else(|| anyhow::anyhow!("selected binding does not support extract"))?,
        Some("decision" | "systemone") if caps.endpoint == "/v1/systemone" => caps.endpoint,
        Some("rerank") if caps.endpoint == "/v1/rerank" => caps.endpoint,
        Some("classify") if caps.endpoint == "/v1/classify" => caps.endpoint,
        Some("vision" | "vision-choice") if caps.endpoint == "/v1/vision/choice" => caps.endpoint,
        Some(task) => bail!("selected binding does not support task `{task}`"),
    };
    let client = crate::auth::client(
        &config.cache_dir,
        config.port,
        std::time::Duration::from_secs(180),
    )
    .await?;
    let response = client
        .post(format!("https://127.0.0.1:{}{endpoint}", config.port))
        .json(&body)
        .send()
        .await?;
    let status = response.status();
    let value: serde_json::Value = response.json().await?;
    if !status.is_success() {
        bail!("local API HTTP {status}: {value}")
    }
    Ok(value)
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Capabilities {
    pub tasks: &'static [&'static str],
    pub input: &'static str,
    pub modalities: &'static [&'static str],
    pub language: &'static str,
    pub language_scope: &'static [&'static str],
    pub language_source: &'static str,
    pub endpoint: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extraction_endpoint: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_context: Option<UpstreamContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extract_limits: Option<ExtractLimits>,
    pub score_semantics: &'static str,
    pub limits: Option<TaskLimits>,
    pub decision_limits: Option<DecisionLimits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision_limits: Option<VisionLimits>,
}
#[derive(Debug, Clone, Copy, Serialize)]
pub struct UpstreamContext {
    pub tokens: usize,
    pub source: &'static str,
    pub scope: &'static str,
}
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ExtractLimits {
    pub questions: usize,
    pub labels: usize,
    pub row_tokens: usize,
    pub request_tokens: usize,
    pub state_bytes: usize,
    pub inference_seconds: u64,
    pub offsets: &'static str,
    pub overflow: &'static str,
}
pub const VELA_EXTRACT_LIMITS: ExtractLimits = ExtractLimits {
    questions: 32,
    labels: 64,
    row_tokens: 8192,
    request_tokens: 32768,
    state_bytes: 1024 * 1024,
    inference_seconds: 30,
    offsets: "Unicode code points in the original text; start inclusive, end exclusive",
    overflow: "rejects overflow; no truncation or windows",
};

/// None means the binding's bound is unknown, never unlimited.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct DecisionLimits {
    pub context_tokens: Option<usize>,
    pub row_tokens: Option<usize>,
    pub question_tokens: Option<usize>,
    pub head_tokens: Option<usize>,
    pub option_tokens: Option<usize>,
    pub questions: Option<usize>,
    pub options: Option<usize>,
    pub score_levels: Option<usize>,
    pub request_encoded_tokens: Option<usize>,
    pub inference_seconds: Option<u64>,
    pub overflow: &'static str,
    pub source: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct VisionLimits {
    pub image_bytes: usize,
    pub image_pixels: usize,
    pub image_min_edge: usize,
    pub image_max_edge: usize,
    pub context_tokens: usize,
    pub input_tokens: usize,
    pub options: usize,
    pub inference_seconds: u64,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct TaskLimits {
    pub pairs: usize,
    pub pair_tokens: usize,
    pub request_tokens: usize,
    pub inference_seconds: u64,
}

pub const LAYA_LIMITS: DecisionLimits = DecisionLimits {
    context_tokens: None,
    row_tokens: Some(1024),
    question_tokens: None,
    head_tokens: Some(256),
    option_tokens: Some(48),
    questions: None,
    options: None,
    score_levels: None,
    request_encoded_tokens: None,
    inference_seconds: None,
    overflow: "binding token budget can truncate input",
    source: "src/models/laya/mod.rs; src/models/laya/tokenizer.rs",
};
pub const JULIA_LIMITS: DecisionLimits = DecisionLimits {
    context_tokens: Some(JULIA_ROW_TOKENS),
    row_tokens: Some(JULIA_ROW_TOKENS),
    question_tokens: None,
    head_tokens: Some(256),
    option_tokens: Some(48),
    questions: Some(32),
    options: Some(64),
    score_levels: Some(10),
    request_encoded_tokens: Some(JULIA_REQUEST_TOKENS),
    inference_seconds: Some(30),
    overflow: "rejects overflow and reserved special tokens; canonical text; no truncation",
    source: "src/models/native_server.rs; Julia fixed GGUF decision metadata and llama.cpp b11946",
};
pub const JULIA_CAPABILITIES: Capabilities = Capabilities {
    language: "publisher multilingual scope (52 MASSIVE locales); independent per-language task quality unknown",
    language_source: "https://huggingface.co/SupersonicLabs/Julia-1/tree/a85b127321d580d65176c89ced8273f305745d85",
    upstream_context: Some(UpstreamContext {
        tokens: JULIA_UPSTREAM_CONTEXT_TOKENS,
        source: "https://huggingface.co/ggml-org/Julia-1-GGUF/tree/1e6b48a6983d7467f8eedc2cb0d21267b5fc052d",
        scope: "GGUF architecture/training context; distinct from the fixed 512-row small CPU route; higher-context deployment remains research",
    }),
    score_semantics: "ordinal expected level index; native type-specific confidence is distribution concentration, not measured accuracy; noul=P(true)",
    ..Capabilities::decision(
        true,
        "https://huggingface.co/ggml-org/Julia-1-GGUF/tree/1e6b48a6983d7467f8eedc2cb0d21267b5fc052d",
        JULIA_LIMITS,
    )
};
pub const VELA_LIMITS: DecisionLimits = DecisionLimits {
    context_tokens: Some(8192),
    row_tokens: Some(8192),
    question_tokens: None,
    head_tokens: None,
    option_tokens: None,
    questions: Some(32),
    options: Some(255),
    score_levels: Some(10),
    request_encoded_tokens: Some(8192),
    inference_seconds: Some(30),
    overflow: "rejects complete schema/state overflow; no truncation or windows",
    source: "src/models/vela.rs; Vela d6f03aa9baca4f9017fa8f8e9c2764d3bed3f409 author schema contract",
};
pub const VELA_CAPABILITIES: Capabilities = Capabilities {
    tasks: &["choice", "noul", "score", "extract"],
    extraction_endpoint: Some("/v1/extract"),
    extract_limits: Some(VELA_EXTRACT_LIMITS),
    score_semantics: "expected ordinal level; choice confidence=top-two margin; score confidence=one minus normalized variance; noul=P(yes); calibration quality unknown",
    ..Capabilities::decision(
        false,
        "https://huggingface.co/vllm-sr/Vela-2.0-0.3B/tree/d6f03aa9baca4f9017fa8f8e9c2764d3bed3f409",
        VELA_LIMITS,
    )
};
pub const COREML_LIMITS: DecisionLimits = DecisionLimits {
    context_tokens: None,
    row_tokens: Some(1024),
    question_tokens: None,
    head_tokens: None,
    option_tokens: None,
    questions: None,
    options: None,
    score_levels: None,
    request_encoded_tokens: None,
    inference_seconds: None,
    overflow: "unknown",
    source: "docs/guides/tui-spec.md; assets/coreml/worker.py",
};
pub const BRANCH_LIMITS: DecisionLimits = DecisionLimits {
    context_tokens: Some(3072),
    row_tokens: Some(4096),
    question_tokens: None,
    head_tokens: None,
    option_tokens: None,
    questions: None,
    options: None,
    score_levels: None,
    request_encoded_tokens: None,
    inference_seconds: None,
    overflow: "rejects overflow",
    source: "src/runtime/decider.rs; assets/community/kev/worker.py; assets/linux/kev/worker.py",
};
pub const GUTSY_LIMITS: DecisionLimits = DecisionLimits {
    context_tokens: Some(8192),
    row_tokens: Some(8192),
    question_tokens: None,
    head_tokens: None,
    option_tokens: None,
    questions: Some(64),
    options: Some(16),
    score_levels: None,
    request_encoded_tokens: None,
    inference_seconds: None,
    overflow: "rejects overflow; no truncation; upstream shortlist is not integrated",
    source: "src/runtime/gutsy.rs; kouhxp/gutsy db5c2ec62fc81703938adbd714915b53a9fb0de1",
};
pub const GUTSY_CAPABILITIES: Capabilities = Capabilities {
    score_semantics: "author level and optional numeric expected; conditional option probabilities plus separate reject; noul=P(Yes); confidence is distribution concentration, not measured accuracy",
    ..Capabilities::decision(
        false,
        "https://github.com/kouhxp/gutsy/tree/db5c2ec62fc81703938adbd714915b53a9fb0de1",
        GUTSY_LIMITS,
    )
};
pub const DECIMA_LIMITS: DecisionLimits = DecisionLimits {
    context_tokens: Some(512),
    row_tokens: Some(512),
    question_tokens: None,
    head_tokens: None,
    option_tokens: Some(64),
    questions: Some(32),
    options: Some(255),
    score_levels: Some(10),
    request_encoded_tokens: Some(16384),
    inference_seconds: Some(30),
    overflow: "state/option/request overflow rejected; only duplicate question text can be fitted in choices",
    source: "src/models/decima.rs; amyrmahdy/decima-base-clean a37e006fd4015c3c96176c341f3d6620f8a101f3",
};

pub const UNKNOWN_DECISION_LIMITS: DecisionLimits = DecisionLimits {
    context_tokens: None,
    row_tokens: None,
    question_tokens: None,
    head_tokens: None,
    option_tokens: None,
    questions: None,
    options: None,
    score_levels: None,
    request_encoded_tokens: None,
    inference_seconds: None,
    overflow: "unknown",
    source: "unknown",
};

impl Capabilities {
    pub const fn unknown() -> Self {
        Self {
            tasks: &[],
            input: "unknown",
            modalities: &[],
            language: "unknown",
            language_scope: &[],
            language_source: "unknown",
            endpoint: "unknown",
            extraction_endpoint: None,
            upstream_context: None,
            extract_limits: None,
            score_semantics: "unknown",
            limits: None,
            decision_limits: None,
            vision_limits: None,
        }
    }
    pub const fn decision(
        multilingual: bool,
        source: &'static str,
        limits: DecisionLimits,
    ) -> Self {
        Self {
            tasks: &["choice", "noul", "score"],
            input: "text",
            modalities: &["text"],
            language: if multilingual {
                "upstream multilingual checkpoint; general per-language quality unknown"
            } else {
                "English checkpoint/examples; general language quality unknown"
            },
            language_scope: if multilingual {
                &["en", "zh", "ja", "multi"]
            } else {
                &["en"]
            },
            language_source: source,
            endpoint: "/v1/systemone",
            extraction_endpoint: None,
            upstream_context: None,
            extract_limits: None,
            score_semantics: "model-specific typed decision distribution",
            limits: None,
            decision_limits: Some(limits),
            vision_limits: None,
        }
    }
    pub const fn specialist(classify: bool, multilingual: bool, source: &'static str) -> Self {
        Self {
            tasks: if classify { &["classify"] } else { &["rerank"] },
            input: "text",
            modalities: &["text"],
            language: if multilingual {
                "multilingual checkpoint scope; general quality unknown"
            } else {
                "English checkpoint; other languages unvalidated"
            },
            language_scope: if multilingual {
                &["en", "zh", "ja", "multi"]
            } else {
                &["en"]
            },
            language_source: source,
            endpoint: if classify {
                "/v1/classify"
            } else {
                "/v1/rerank"
            },
            extraction_endpoint: None,
            upstream_context: None,
            extract_limits: None,
            score_semantics: if classify {
                "NLI entailment: exclusive labels or independent multi-label"
            } else {
                "raw relevance logit; not a probability"
            },
            limits: Some(TaskLimits {
                pairs: MAX_PAIRS,
                pair_tokens: MAX_PAIR_TOKENS,
                request_tokens: MAX_REQUEST_TOKENS,
                inference_seconds: 30,
            }),
            decision_limits: None,
            vision_limits: None,
        }
    }
    pub const fn vision(source: &'static str, managed: bool) -> Self {
        Self {
            tasks: &["vision_choice"],
            input: "image and text",
            modalities: &["image", "text"],
            language: "unknown",
            language_scope: &[],
            language_source: source,
            endpoint: "/v1/vision/choice",
            extraction_endpoint: None,
            upstream_context: None,
            extract_limits: None,
            score_semantics: "letter-logit softmax; temperature 1; correctness uncalibrated",
            limits: None,
            decision_limits: None,
            vision_limits: if managed {
                Some(VisionLimits {
                    image_bytes: 2 * 1024 * 1024,
                    image_pixels: 262144,
                    image_min_edge: 32,
                    image_max_edge: 1024,
                    context_tokens: 512,
                    input_tokens: 1536,
                    options: 10,
                    inference_seconds: 30,
                })
            } else {
                None
            },
        }
    }
    pub fn primitives(&self) -> String {
        if self.tasks.is_empty() {
            "unknown".into()
        } else {
            self.tasks.join(",")
        }
    }
    pub fn limit_summary(&self) -> String {
        let number = |n: Option<usize>| n.map_or_else(|| "unknown".into(), |n| n.to_string());
        if let Some(v) = self.vision_limits {
            format!(
                "context {} / input {} tokens; options 2..{}; image {} bytes/{} pixels",
                v.context_tokens, v.input_tokens, v.options, v.image_bytes, v.image_pixels
            )
        } else if let Some(v) = self.limits {
            format!(
                "pairs/labels {}; pair {} / request {} tokens; overflow rejected",
                v.pairs, v.pair_tokens, v.request_tokens
            )
        } else if let Some(v) = self.decision_limits {
            format!(
                "context {} / row {} tokens; head {} / question {} / option {} tokens; questions {}; options {}; {}",
                number(v.context_tokens),
                number(v.row_tokens),
                number(v.head_tokens),
                number(v.question_tokens),
                number(v.option_tokens),
                number(v.questions),
                number(v.options),
                v.overflow
            )
        } else {
            "unknown".into()
        }
    }
}

pub fn capabilities(id: &str) -> Capabilities {
    crate::catalog::binding(id).map_or_else(Capabilities::unknown, |binding| binding.capabilities)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExtractKind {
    Span,
    Set,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtractQuestion {
    #[serde(rename = "type")]
    pub kind: ExtractKind,
    #[serde(default)]
    pub instructions: serde_json::Value,
    pub criteria: JsonMap<serde_json::Value>,
    #[serde(default)]
    pub over: Option<String>,
    #[serde(default)]
    pub threshold: Option<f64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtractRequest {
    #[serde(default)]
    pub model: Option<String>,
    pub state: String,
    pub questions: JsonMap<ExtractQuestion>,
}
impl ExtractRequest {
    pub fn validate(&self) -> Result<()> {
        let limits = VELA_EXTRACT_LIMITS;
        if self.state.trim().is_empty() || self.state.len() > limits.state_bytes {
            bail!(
                "extract state must be non-blank text of at most {} bytes",
                limits.state_bytes
            )
        }
        if self.questions.is_empty() || self.questions.len() > limits.questions {
            bail!("extract needs 1 to {} questions", limits.questions)
        }
        for (id, q) in &self.questions {
            if id.trim().is_empty() {
                bail!("extract question id must not be blank")
            }
            if q.over.as_deref().is_some_and(|v| v != "state") {
                bail!("extract over must be state; structured-field mapping is not integrated")
            }
            if q.threshold
                .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
            {
                bail!("extract threshold must be finite and in [0, 1]")
            }
            if q.instructions.as_str().is_some_and(|v| v.trim().is_empty()) {
                bail!("extract instructions must not be blank")
            }
            if q.criteria.is_empty() || q.criteria.len() > limits.labels {
                bail!("extract criteria need 1 to {} labels", limits.labels)
            }
            for (label, description) in &q.criteria {
                if label.trim().is_empty()
                    || description.as_str().is_some_and(|v| v.trim().is_empty())
                {
                    bail!(
                        "extract labels and descriptions must not be blank; null descriptions use the label"
                    )
                }
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedSpan {
    pub label: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub probability: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedSet {
    pub selected: Vec<String>,
    pub probabilities: JsonMap<f64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractResponse {
    pub model: String,
    pub spans: JsonMap<Vec<ExtractedSpan>>,
    pub sets: JsonMap<ExtractedSet>,
    pub thresholds: JsonMap<f64>,
    pub threshold_sources: JsonMap<String>,
    pub over: JsonMap<String>,
    pub usage: Usage,
}
pub fn extract_example(model: &str) -> serde_json::Value {
    serde_json::json!({"model":model,"state":"Alice paid twice. Contact alice@example.com about the missing parcel.","questions":{"pii":{"type":"span","instructions":"Which spans are personal information?","criteria":{"PERSON":null,"EMAIL_ADDRESS":null},"over":"state"},"issues":{"type":"set","instructions":"Which issues are reported?","criteria":{"billing":"duplicate payments or charges","shipping":"missing parcels","login":"account access"},"over":"state"}}})
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RerankRequest {
    #[serde(default)]
    pub model: Option<String>,
    pub query: String,
    pub documents: Vec<String>,
    #[serde(default)]
    pub top_n: Option<usize>,
}

impl RerankRequest {
    pub fn validate(&self) -> Result<()> {
        validate_text(&self.query, "query")?;
        validate_count(self.documents.len())?;
        for document in &self.documents {
            validate_text(document, "document")?;
        }
        if let Some(top_n) = self.top_n
            && (top_n == 0 || top_n > self.documents.len())
        {
            bail!("top_n must be between 1 and the document count")
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassifyRequest {
    #[serde(default)]
    pub model: Option<String>,
    pub text: String,
    pub labels: Vec<String>,
    #[serde(default)]
    pub multi_label: bool,
    #[serde(default = "default_template")]
    pub hypothesis_template: String,
}

fn default_template() -> String {
    DEFAULT_TEMPLATE.into()
}

impl ClassifyRequest {
    pub fn validate(&self) -> Result<()> {
        validate_text(&self.text, "text")?;
        validate_count(self.labels.len())?;
        let mut labels = std::collections::HashSet::new();
        for label in &self.labels {
            validate_text(label, "label")?;
            if !labels.insert(label.trim()) {
                bail!("labels must be unique")
            }
        }
        validate_text(&self.hypothesis_template, "hypothesis_template")?;
        if self.hypothesis_template.matches("{}").count() != 1 {
            bail!(
                "hypothesis_template must contain exactly one {} placeholder",
                "{}"
            )
        }
        Ok(())
    }
}

fn validate_text(text: &str, field: &str) -> Result<()> {
    if text.trim().is_empty() || text.len() > 65_536 {
        bail!("{field} must contain text and at most 65536 bytes")
    }
    Ok(())
}
fn validate_count(count: usize) -> Result<()> {
    if count == 0 || count > MAX_PAIRS {
        bail!("request must contain between 1 and {MAX_PAIRS} pairs")
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct RankedDocument {
    pub index: usize,
    pub relevance_score: f64,
}
#[derive(Debug, Clone, Serialize)]
pub struct RerankResponse {
    pub model: String,
    pub results: Vec<RankedDocument>,
    pub score_type: &'static str,
    pub usage: Usage,
}
#[derive(Debug, Clone, Serialize)]
pub struct ClassifiedLabel {
    pub index: usize,
    pub label: String,
    pub score: f64,
}
#[derive(Debug, Clone, Serialize)]
pub struct ClassifyResponse {
    pub model: String,
    pub results: Vec<ClassifiedLabel>,
    pub multi_label: bool,
    pub score_type: &'static str,
    pub hypothesis_template: String,
    pub usage: Usage,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VisionImage {
    pub mime_type: String,
    pub data: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VisionChoiceRequest {
    #[serde(default)]
    pub model: Option<String>,
    pub image: VisionImage,
    pub text: String,
    pub question: String,
    pub options: Vec<String>,
}

impl VisionChoiceRequest {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.image.mime_type.as_str(), "image/png" | "image/jpeg") {
            bail!("image mime_type must be image/png or image/jpeg")
        }
        if self.image.data.is_empty()
            || self.image.data.len() > (2usize * 1024 * 1024).div_ceil(3) * 4
        {
            bail!("image data must be base64 with at most 2097152 decoded bytes")
        }
        if !(2..=10).contains(&self.options.len()) {
            bail!("options must contain between 2 and 10 entries")
        }
        let mut options = std::collections::HashSet::new();
        for (field, text) in [("text", &self.text), ("question", &self.question)]
            .into_iter()
            .chain(self.options.iter().map(|x| ("option", x)))
        {
            validate_text(text, field)?;
            if text.contains("<|") {
                bail!("{field} contains reserved model tokens")
            }
        }
        for option in &self.options {
            if !options.insert(option.trim()) {
                bail!("options must be unique")
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VisionChoice {
    pub index: usize,
    pub option: String,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VisionProbability {
    pub index: usize,
    pub option: String,
    pub probability: f64,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VisionImageUsage {
    pub width: usize,
    pub height: usize,
    pub visual_tokens: usize,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VisionChoiceResponse {
    pub model: String,
    pub choice: VisionChoice,
    pub probabilities: Vec<VisionProbability>,
    pub score_type: String,
    pub image: VisionImageUsage,
    pub usage: Usage,
}

pub fn example(id: &str) -> serde_json::Value {
    match id {
        VISION_MPS_ID | "decider-2b-vision-torch-fp32-cpu" => {
            serde_json::json!({"model":id,"image":{"mime_type":"image/png","data":include_str!("../assets/community/vision/example.base64").trim()},"text":"Look at the image and answer the question.","question":"What color is the large rectangle?","options":["red","blue","green"]})
        }
        MINILM_ONNX_ID | MINILM_INT8_ONNX_ID | BGE_ONNX_ID => {
            serde_json::json!({"model":id,"query":"How can I get a refund for a duplicate charge?","documents":["Contact billing to reverse the duplicate payment.","The weather is sunny today."]})
        }
        MODERNBERT_ONNX_ID => {
            serde_json::json!({"model":id,"text":"I was charged twice and need a refund.","labels":["billing","weather"],"multi_label":false})
        }
        _ => {
            serde_json::json!({"model":id,"state":"A customer asks for a refund.","questions":{"intent":{"type":"choice","instructions":"Choose the best route.","criteria":{"refund":"Refund request","other":"Other request"}}}})
        }
    }
}
