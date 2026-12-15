//! Labeled local task suites. Results apply to the exact suite and tested host.
use crate::{
    config::AppConfig,
    domain::{NormalizedQuestion, QuestionKind, SystemOneRequest},
};
use anyhow::{Context, Result, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::Path,
    time::{Duration, Instant},
};

pub const REPORT_SCHEMA_VERSION: u64 = 2;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    schema_version: u32,
    id: String,
    description: String,
    cases: Vec<Case>,
    rejections: Vec<Rejection>,
    #[serde(default)]
    split: Option<Value>,
}
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Counts {
    pub choice: usize,
    pub noul: usize,
    pub score: usize,
}
impl Counts {
    fn add(&mut self, expected: &Expected) {
        match expected {
            Expected::Choice { .. } => self.choice += 1,
            Expected::Noul { .. } => self.noul += 1,
            Expected::Score { .. } => self.score += 1,
        }
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct SuiteScope {
    pub id: String,
    pub sha256: String,
    pub cases: usize,
    pub rejections: usize,
    pub counts: Counts,
    pub languages: IndexMap<String, Counts>,
}
pub fn scope(path: &Path) -> Result<SuiteScope> {
    let bytes = fs::read(path).context("reading task suite")?;
    scope_from_bytes(&bytes)
}
pub(crate) fn scope_from_bytes(bytes: &[u8]) -> Result<SuiteScope> {
    validate_source_fields(bytes)?;
    let suite: Suite = serde_json::from_slice(bytes).context("parsing task suite")?;
    validate_suite(&suite)?;
    let mut counts = Counts::default();
    let mut languages = IndexMap::<String, Counts>::new();
    for case in &suite.cases {
        let language = languages.entry(case.language.clone()).or_default();
        for expected in case.expected.values() {
            counts.add(expected);
            language.add(expected);
        }
    }
    Ok(SuiteScope {
        id: suite.id,
        sha256: hex::encode(Sha256::digest(bytes)),
        cases: suite.cases.len(),
        rejections: suite.rejections.len(),
        counts,
        languages,
    })
}
fn validate_source_fields(bytes: &[u8]) -> Result<()> {
    let raw: Value = serde_json::from_slice(bytes)?;
    crate::task_split::validate(&raw)?;
    if let Some(cases) = raw["cases"].as_array() {
        for case in cases {
            crate::domain::validate_request_fields(&case["request"])?;
        }
    }
    Ok(())
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    language: String,
    rationale: String,
    request: SystemOneRequest,
    expected: IndexMap<String, Expected>,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Expected {
    Choice { label: String },
    Noul { value: bool },
    Score { level: usize },
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rejection {
    id: String,
    request: Value,
    status: u16,
}
#[derive(Debug, Default, Serialize)]
struct Metrics {
    choice_count: usize,
    choice_correct: usize,
    choice_brier_sum: f64,
    noul_count: usize,
    noul_correct: usize,
    noul_brier_sum: f64,
    score_count: usize,
    score_normalized_absolute_error_sum: f64,
}
impl Metrics {
    fn report(&self) -> Value {
        let ratio = |sum: f64, n: usize| {
            if n == 0 {
                Value::Null
            } else {
                json!(sum / n as f64)
            }
        };
        json!({
            "choice": {"count": self.choice_count, "correct": self.choice_correct,
                "accuracy": ratio(self.choice_correct as f64, self.choice_count),
                "multiclass_brier": ratio(self.choice_brier_sum, self.choice_count)},
            "noul": {"count": self.noul_count, "correct_at_0_5": self.noul_correct,
                "accuracy_at_0_5": ratio(self.noul_correct as f64, self.noul_count),
                "binary_brier": ratio(self.noul_brier_sum, self.noul_count)},
            "score": {"count": self.score_count,
                "normalized_mae": ratio(self.score_normalized_absolute_error_sum, self.score_count)},
        })
    }
}
fn validate_suite(suite: &Suite) -> Result<()> {
    if suite.schema_version != 1 || suite.id.is_empty() || suite.cases.is_empty() {
        bail!("suite requires schema_version 1, an id and labeled cases")
    }
    let mut ids = HashSet::new();
    for case in &suite.cases {
        if case.id.is_empty()
            || !ids.insert(&case.id)
            || case.language.is_empty()
            || case.rationale.is_empty()
        {
            bail!("cases require unique nonempty ids, language and label rationale")
        }
        if case.request.model.is_some() {
            bail!("suite requests must omit model; eval binds the running model")
        }
        case.request.validate()?;
        if case.expected.len() != case.request.questions.len() {
            bail!("{}: label count differs", case.id)
        }
        for (id, question) in &case.request.questions {
            let normalized = NormalizedQuestion::from_api(id, question)?;
            match (case.expected.get(id), normalized.kind) {
                (Some(Expected::Choice { label }), QuestionKind::Choice)
                    if normalized.labels.contains(label) => {}
                (Some(Expected::Noul { .. }), QuestionKind::Noul) => {}
                (Some(Expected::Score { level }), QuestionKind::Score)
                    if *level < normalized.option_count() => {}
                _ => bail!("{}/{id}: label does not match the question", case.id),
            }
        }
    }
    for case in &suite.rejections {
        if case.id.is_empty()
            || !ids.insert(&case.id)
            || !(400..500).contains(&case.status)
            || !case.request.is_object()
        {
            bail!("rejection cases require unique ids, object requests and a 4xx status")
        }
    }
    Ok(())
}
fn probability(value: &Value) -> Result<f64> {
    value
        .as_f64()
        .filter(|p| p.is_finite() && (0.0..=1.0).contains(p))
        .context("missing or invalid probability")
}
fn check_response(case: &Case, response: &Value, model: &str) -> Result<Metrics> {
    if response["model"] != model {
        bail!("response model differs")
    }
    let answers = response["answers"].as_object().context("missing answers")?;
    if answers.len() != case.expected.len() {
        bail!("answer count differs")
    }
    if response["usage"]["input_tokens"].as_u64().is_none()
        || response["usage"]["output_tokens"].as_u64().is_none()
    {
        bail!("missing token usage")
    }
    let mut metrics = Metrics::default();
    for (id, expected) in &case.expected {
        let question = NormalizedQuestion::from_api(id, &case.request.questions[id])?;
        let answer = answers.get(id).context("missing question id")?;
        if answer["type"] != question.kind.as_str() {
            bail!("{id}: answer type differs")
        }
        // The official protocol requires confidence for choice/score only.
        // Action is a Laya/Von extension; Decider has no action head. Preserve
        // upstream semantics instead of inventing missing confidence/action.
        if question.kind != QuestionKind::Noul || answer.get("confidence").is_some() {
            probability(&answer["confidence"])?;
        }
        if let Some(action) = answer.get("action") {
            probability(&action["act_probability"])?;
        }
        if let Expected::Noul { value } = expected {
            let p = probability(&answer["noul"])?;
            metrics.noul_count += 1;
            metrics.noul_correct += usize::from((p >= 0.5) == *value);
            metrics.noul_brier_sum += (p - if *value { 1.0 } else { 0.0 }).powi(2);
            continue;
        }
        let gutsy = model == crate::cache::GUTSY_CPU_ID;
        if gutsy {
            probability(&answer["reject"])?;
            probability(&answer["margin"])?;
        }
        let probabilities = answer["probabilities"]
            .as_object()
            .context("missing probabilities")?;
        if probabilities.len() != question.labels.len() {
            bail!("{id}: probability label count differs")
        }
        let ps = question
            .labels
            .iter()
            .map(|label| {
                probability(
                    probabilities
                        .get(label)
                        .context("missing probability label")?,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        // Public answers round each probability to four places.
        if (ps.iter().sum::<f64>() - 1.0).abs() > (ps.len() as f64 * 0.000051).max(0.0001) {
            bail!("{id}: probabilities do not sum to one")
        }
        match expected {
            Expected::Choice { label } => {
                let selected = answer["choice"].as_str().context("missing choice")?;
                let index = question
                    .labels
                    .iter()
                    .position(|l| l == selected)
                    .context("choice is not a label")?;
                if ps[index] + 0.0001 < ps.iter().copied().fold(0.0, f64::max) {
                    bail!("choice is not an argmax")
                }
                metrics.choice_count += 1;
                metrics.choice_correct += usize::from(selected == label);
                metrics.choice_brier_sum += question
                    .labels
                    .iter()
                    .zip(&ps)
                    .map(|(l, p)| (p - if l == label { 1.0 } else { 0.0 }).powi(2))
                    .sum::<f64>();
            }
            Expected::Score { level } => {
                // The labeled suite defines score levels by array position. Gutsy's
                // author expected value has that same meaning only for this contract.
                // Named/nonordinal score objects are not valid inputs to this suite.
                let score = answer[if gutsy { "expected" } else { "score" }]
                    .as_f64()
                    .filter(|x| x.is_finite())
                    .context("missing finite score/ordinal expected value")?;
                if gutsy {
                    let selected = answer["level"].as_str().context("missing Gutsy level")?;
                    let index = question
                        .labels
                        .iter()
                        .position(|l| l == selected)
                        .context("Gutsy level is not an ordinal suite label")?;
                    if ps[index] + 0.000001 < ps.iter().copied().fold(0.0, f64::max) {
                        bail!("Gutsy level is not an argmax")
                    }
                }
                let weighted = ps
                    .iter()
                    .enumerate()
                    .map(|(i, p)| i as f64 * p)
                    .sum::<f64>();
                // Decider rounds score to two decimals and probabilities to
                // four; accumulate both rounding bounds, including level weights.
                let rounding_bound = if gutsy {
                    0.0000005 + (ps.len() * (ps.len() - 1) / 2) as f64 * 0.00000051
                } else {
                    0.005 + (ps.len() * (ps.len() - 1) / 2) as f64 * 0.000051
                };
                if !(0.0..=(ps.len() - 1) as f64).contains(&score)
                    || (score - weighted).abs() > rounding_bound
                {
                    bail!("score differs from its distribution")
                }
                if !gutsy {
                    let legend = answer["legend"]
                        .as_object()
                        .context("missing score legend")?;
                    let levels = question
                        .criteria
                        .as_ref()
                        .and_then(Value::as_array)
                        .unwrap();
                    if legend.len() != levels.len()
                        || levels
                            .iter()
                            .enumerate()
                            .any(|(i, v)| legend.get(&i.to_string()) != Some(v))
                    {
                        bail!("score legend differs from criteria")
                    }
                }
                metrics.score_count += 1;
                metrics.score_normalized_absolute_error_sum +=
                    (score - *level as f64).abs() / (ps.len() - 1) as f64;
            }
            Expected::Noul { .. } => unreachable!(),
        }
    }
    Ok(metrics)
}
fn add_metrics(total: &mut Metrics, next: &Metrics) {
    total.choice_count += next.choice_count;
    total.choice_correct += next.choice_correct;
    total.choice_brier_sum += next.choice_brier_sum;
    total.noul_count += next.noul_count;
    total.noul_correct += next.noul_correct;
    total.noul_brier_sum += next.noul_brier_sum;
    total.score_count += next.score_count;
    total.score_normalized_absolute_error_sum += next.score_normalized_absolute_error_sum;
}
async fn request(client: &crate::auth::Client, url: &str, body: &Value) -> Result<(u16, Value)> {
    let response = client.post(url).json(body).send().await?;
    let status = response.status().as_u16();
    let text = response.text().await?;
    Ok((
        status,
        serde_json::from_str(&text).unwrap_or_else(|_| json!({"non_json_body": text})),
    ))
}
pub async fn run(config: &AppConfig, suite_path: &Path, output: &Path) -> Result<()> {
    run_with_output(config, suite_path, output, true).await
}

pub async fn run_with_output(
    config: &AppConfig,
    suite_path: &Path,
    output: &Path,
    print_summary: bool,
) -> Result<()> {
    run_checked(config, suite_path, output, print_summary, None).await
}
pub(crate) async fn run_frozen(
    config: &AppConfig,
    suite_path: &Path,
    output: &Path,
    expected_sha: &str,
) -> Result<()> {
    run_checked(config, suite_path, output, false, Some(expected_sha)).await
}
fn suite_digest(bytes: &[u8], expected: Option<&str>) -> Result<String> {
    let sha = hex::encode(Sha256::digest(bytes));
    if let Some(expected) = expected {
        anyhow::ensure!(
            sha == expected,
            "frozen comparison suite changed; use a new comparison directory"
        );
    }
    Ok(sha)
}
async fn run_checked(
    config: &AppConfig,
    suite_path: &Path,
    output: &Path,
    print_summary: bool,
    expected_sha: Option<&str>,
) -> Result<()> {
    let bytes = fs::read(suite_path).context("reading evaluation suite")?;
    let suite_sha = suite_digest(&bytes, expected_sha)?;
    validate_source_fields(&bytes)?;
    let suite: Suite = serde_json::from_slice(&bytes).context("parsing evaluation suite")?;
    validate_suite(&suite)?;
    let _lock = crate::operation::OperationLock::acquire(&config.cache_dir)?;
    let state = crate::application::read_server(&config.cache_dir.join("server.json"))?
        .context("start a managed model with `decfit up` first")?;
    // Check the recorded device and policy, even if the command uses defaults.
    crate::diagnostics::binding_device_runtime_admission_for(
        std::env::consts::OS,
        &state.model,
        &state.device,
        state.isolation,
    )?;
    if !crate::application::owned_process(&state, &config.cache_dir)? {
        bail!("managed server is not running")
    }
    let binary_hash = crate::application::executable_sha256()?;
    if state.binary_sha256.as_deref() != Some(&binary_hash) {
        bail!("server binary differs or is unknown; rerun `decfit up` before eval")
    }
    let health = crate::application::healthy(&config.cache_dir, state.port, &state.model).await?;
    let (execution_identity, identity_error) =
        match crate::benchmark::identity(config, &state.model, &health) {
            Ok(identity) => (identity, None),
            Err(error) => (Value::Null, Some(format!("{error:#}"))),
        };
    if health["runtime"]["backend"].as_str() != Some(&state.device) {
        bail!("server device differs from its recorded configuration")
    }
    let client =
        crate::auth::client(&config.cache_dir, state.port, Duration::from_secs(180)).await?;
    let url = format!("https://127.0.0.1:{}/v1/systemone", state.port);
    let mut cases = Vec::new();
    let mut total = Metrics::default();
    let mut by_language = IndexMap::<String, Metrics>::new();
    let mut failures = 0usize;
    for case in &suite.cases {
        let mut body = serde_json::to_value(&case.request)?;
        body["model"] = json!(state.model);
        let start = Instant::now();
        let result = request(&client, &url, &body).await;
        let (status, response, error) = match result {
            Ok((status, response)) => {
                let metrics = if status == 200 {
                    check_response(case, &response, &state.model)
                } else {
                    Err(anyhow::anyhow!("expected HTTP 200, got {status}"))
                };
                let error = match metrics {
                    Ok(metrics) => {
                        add_metrics(
                            by_language.entry(case.language.clone()).or_default(),
                            &metrics,
                        );
                        add_metrics(&mut total, &metrics);
                        None
                    }
                    Err(e) => Some(e.to_string()),
                };
                (Some(status), response, error)
            }
            Err(e) => (None, Value::Null, Some(e.to_string())),
        };
        failures += usize::from(error.is_some());
        cases.push(
            json!({"id":case.id, "language":case.language, "rationale":case.rationale,
            "request":body, "expected":case.expected, "status":status, "response":response, "contract_error":error,
            "elapsed_ms":start.elapsed().as_secs_f64()*1000.0}),
        );
    }
    let mut rejections = Vec::new();
    for case in &suite.rejections {
        let mut body = case.request.clone();
        if body.get("model").is_none() {
            body["model"] = json!(state.model);
        }
        let result = request(&client, &url, &body).await;
        let (status, response, error) = match result {
            Ok((status, response)) => {
                let error = if status != case.status || !response["error"]["code"].is_string() {
                    Some("rejection status or error shape differs".to_owned())
                } else {
                    None
                };
                (Some(status), response, error)
            }
            Err(e) => (None, Value::Null, Some(e.to_string())),
        };
        failures += usize::from(error.is_some());
        rejections.push(
            json!({"id":case.id, "request":body, "expected_status":case.status,
            "status":status,"response":response,"contract_error":error}),
        );
    }
    // Refuse to present a mixed run if the service was replaced midway.
    let ending = crate::application::read_server(&config.cache_dir.join("server.json"))?
        .context("server disappeared during eval")?;
    if ending.pid != state.pid
        || ending.model != state.model
        || ending.binary_sha256 != state.binary_sha256
    {
        bail!("server changed during eval")
    }
    crate::application::healthy(&config.cache_dir, state.port, &state.model).await?;
    if expected_sha.is_some() {
        suite_digest(
            &fs::read(suite_path).context("rechecking frozen comparison suite")?,
            expected_sha,
        )?;
    }
    let feedback = crate::task_feedback::report(&cases, suite.split.as_ref());
    let report = json!({
        "schema_version":REPORT_SCHEMA_VERSION, "suite_id":suite.id, "split":suite.split, "feedback":feedback,
        "execution_identity":execution_identity, "identity_error":identity_error, "description":suite.description,
        "suite_sha256":suite_sha, "binary_sha256":binary_hash,
        "model_manifest":crate::cache::ModelManifest::for_id(&state.model)?,
        "hardware":crate::hardware::detect(&config.cache_dir), "health":health,
        "created_unix_secs":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs(),
        "boundary":"one warm localhost HTTP request per labeled case; sequential; excludes installation and startup",
        "evidence_scope":"results for the supplied labels and exact suite only; optional request-group split records local partition provenance, not representative quality or calibrated probabilities; upstream parity and full SDK compatibility need separate evidence",
        "summary":{"metrics":total.report(), "metrics_by_language":by_language.iter().map(|(language, metrics)| (language.clone(), metrics.report())).collect::<IndexMap<_,_>>(), "cases":cases.len(), "rejections":rejections.len(), "contract_failures":failures},
        "cases":cases, "rejections":rejections,
    });
    // The shared writer creates missing private parents, but does not change
    // permissions on an existing user-selected report directory.
    crate::application::write_json(output, &report)?;
    crate::task_evidence::record(config, &report)?;
    if print_summary {
        println!("{}", serde_json::to_string_pretty(&report["summary"])?);
        println!("Saved {}", output.display());
    }
    if failures > 0 {
        bail!("{failures} contract failures; raw evidence saved")
    }
    Ok(())
}
