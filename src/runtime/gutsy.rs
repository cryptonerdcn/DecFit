//! Gutsy v0.4 protocol, adapted from Apache-2.0 kouhxp/gutsy
//! db5c2ec62fc81703938adbd714915b53a9fb0de1 (prompt.py/schema.py/engine.py).
//! First route: <=16 options, <=64 questions, no shortlist or prefix reuse.
use super::decider::{python_json, rounded};
use super::llama::{LlamaDecoder, LlamaLibrary};
use crate::domain::{JsonMap, QuestionKind, SystemOneRequest, SystemOneResponse, Usage};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::path::Path;

const SYSTEM: &str = "You are a decision model. Read the state, then answer the question by choosing exactly one of the options. Reply with only the letter of your choice.";
pub const MAX_TOKENS: usize = 8192;
#[derive(Debug)]
pub struct Row {
    pub id: String,
    pub kind: QuestionKind,
    pub keys: Vec<String>,
    pub prompt: String,
}
fn py_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c))
}
fn text(value: &Value) -> String {
    match value {
        Value::String(s) => py_strip(s).to_owned(),
        other => python_json(other),
    }
}
fn omitted(value: &Value) -> bool {
    value.is_null() || value == "" || value == &json!({}) || value == &json!([])
}
fn object_options(value: &Value) -> Result<(Vec<String>, Vec<String>)> {
    let object = value
        .as_object()
        .context("criteria must be an object or list")?;
    let mut keys = Vec::new();
    let mut options = Vec::new();
    for (key, value) in object {
        let name = py_strip(key);
        if name.is_empty() {
            bail!("criteria has an empty option name")
        }
        let description = if value.is_null() {
            String::new()
        } else {
            text(value)
        };
        keys.push(key.clone());
        options.push(if description.is_empty() || description == name {
            name.to_owned()
        } else {
            format!("{name}: {description}")
        });
    }
    Ok((keys, options))
}
/// Validation and exact prompt construction happen before the first model evaluation.
pub fn plan(request: &SystemOneRequest) -> Result<Vec<Row>> {
    if !matches!(
        request.state,
        Value::String(_) | Value::Object(_) | Value::Array(_)
    ) {
        bail!("Gutsy state must be a string, object or array")
    }
    if request.questions.is_empty() || request.questions.len() > 64 {
        bail!("Gutsy requires 1 to 64 questions")
    }
    let state = text(&request.state);
    let state = if state.is_empty() { "(none)" } else { &state };
    let mut rows = Vec::new();
    for (id, q) in &request.questions {
        if id.is_empty() {
            bail!("question ids must not be empty")
        }
        if !matches!(
            q.instructions,
            Value::String(_) | Value::Object(_) | Value::Array(_)
        ) {
            bail!("Gutsy instructions must be a non-empty string, object or array")
        }
        let mut instruction = text(&q.instructions);
        if ["", "{}", "[]"].contains(&instruction.as_str()) {
            bail!("Gutsy instructions must not be empty")
        }
        let kind = QuestionKind::parse(&q.kind)?;
        let criteria = q.criteria.as_ref().unwrap_or(&Value::Null);
        let (keys, options) = match kind {
            QuestionKind::Noul => {
                if !criteria.is_null() {
                    let object = criteria
                        .as_object()
                        .context("noul criteria must be an object")?;
                    if object.keys().any(|key| key != "true" && key != "false") {
                        bail!("noul criteria supports true and false only")
                    }
                    for (key, label) in [("true", "Yes"), ("false", "No")] {
                        if let Some(value) = object.get(key).filter(|v| !omitted(v)) {
                            instruction.push_str(&format!("\n{label} means: {}", text(value)));
                        }
                    }
                }
                (
                    vec!["yes".into(), "no".into()],
                    vec!["Yes".into(), "No".into()],
                )
            }
            QuestionKind::Choice => {
                if let Some(list) = criteria.as_array() {
                    let mut keys = Vec::new();
                    let mut opts = Vec::new();
                    for item in list {
                        let key = item
                            .as_str()
                            .filter(|s| !py_strip(s).is_empty())
                            .context("choice list requires non-empty string names")?;
                        if keys.iter().any(|x| x == key) {
                            bail!("choice criteria has duplicate options")
                        }
                        keys.push(key.to_owned());
                        opts.push(py_strip(key).to_owned());
                    }
                    (keys, opts)
                } else {
                    object_options(criteria)?
                }
            }
            QuestionKind::Score => {
                if let Some(list) = criteria.as_array() {
                    let opts = list.iter().map(text).collect::<Vec<_>>();
                    if opts.iter().any(|s| s.is_empty()) {
                        bail!("score criteria has an empty level")
                    }
                    ((0..list.len()).map(|i| i.to_string()).collect(), opts)
                } else {
                    let (keys, opts) = object_options(criteria)?;
                    // Python's Unicode isdigit/int corner cases are outside this first route.
                    if keys
                        .iter()
                        .any(|k| !k.is_ascii() && k.chars().any(|c| c.is_numeric()))
                    {
                        bail!("Gutsy numeric score keys require ASCII digits")
                    }
                    if keys.iter().all(|k| k.bytes().all(|b| b.is_ascii_digit()))
                        && keys.iter().any(|k| k.parse::<u64>().is_err())
                    {
                        bail!("Gutsy numeric score key exceeds u64")
                    }
                    (keys, opts)
                }
            }
        };
        if !(2..=16).contains(&keys.len()) {
            bail!(
                "Gutsy first route requires 2 to 16 options; upstream shortlist is not integrated"
            )
        }
        let mut rendered = options
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{}. {s}", (b'A' + i as u8) as char))
            .collect::<Vec<_>>()
            .join("\n");
        if kind != QuestionKind::Noul {
            rendered.push_str("\nZ. None of the options fits, or the state does not say");
        }
        let prompt = format!(
            "<|im_start|>system\n{SYSTEM}<|im_end|>\n<|im_start|>user\nState:\n{state}\n\nQuestion: {}\n\nOptions:\n{rendered}\n\nAnswer with a single letter.<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n",
            py_strip(&instruction)
        );
        rows.push(Row {
            id: id.clone(),
            kind,
            keys,
            prompt,
        });
    }
    Ok(rows)
}
fn answer(row: &Row, logits: &[f32], temperature: f64) -> Result<Value> {
    let reject = row.kind != QuestionKind::Noul;
    if logits.len() != row.keys.len() + usize::from(reject) || logits.iter().any(|x| !x.is_finite())
    {
        bail!("invalid Gutsy logits")
    }
    let scaled = logits
        .iter()
        .map(|x| f64::from(*x) / temperature)
        .collect::<Vec<_>>();
    let max = scaled.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exp = scaled.iter().map(|x| (x - max).exp()).collect::<Vec<_>>();
    let sum: f64 = exp.iter().sum();
    let probabilities = exp.iter().map(|x| x / sum).collect::<Vec<_>>();
    if !reject {
        return Ok(json!({"type":"noul","noul":rounded(probabilities[0],6)}));
    }
    let pr = probabilities[row.keys.len()];
    let p = probabilities[..row.keys.len()]
        .iter()
        .map(|p| p / (1.0 - pr).max(1e-12))
        .collect::<Vec<_>>();
    let mut best = 0;
    for i in 1..p.len() {
        if p[i] > p[best] {
            best = i
        }
    }
    let mut sorted = p.clone();
    sorted.sort_by(f64::total_cmp);
    let n = p.len() as f64;
    let probs = Value::Object(
        row.keys
            .iter()
            .zip(&p)
            .map(|(k, p)| (k.clone(), json!(rounded(*p, 6))))
            .collect(),
    );
    let mut result = json!({"type":row.kind.as_str(),"probabilities":probs,"confidence":rounded(((n*p[best]-1.0)/(n-1.0)).clamp(0.0,1.0),6),"margin":rounded(sorted[p.len()-1]-sorted[p.len()-2],6),"reject":rounded(pr,6)});
    if row.kind == QuestionKind::Choice {
        result["choice"] = json!(row.keys[best]);
    } else {
        result["level"] = json!(row.keys[best]);
        if row
            .keys
            .iter()
            .all(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))
        {
            let expected = row
                .keys
                .iter()
                .zip(&p)
                .map(|(k, p)| k.parse::<u64>().map(|k| k as f64 * p))
                .collect::<std::result::Result<Vec<_>, _>>()?
                .iter()
                .sum();
            result["expected"] = json!(rounded(expected, 6));
        }
    }
    Ok(result)
}
fn emit(value: Value) -> Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &value)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}
pub fn run_worker(root: &Path, gguf: &Path, library: &Path, model: &str) -> Result<()> {
    let calibration: Value = serde_json::from_slice(&std::fs::read(
        root.join("gutsy-0.8b-v04.calibration.json"),
    )?)?;
    let temps = ["choice", "yes_no", "score"].map(|key| {
        calibration["temperatures"][key]
            .as_f64()
            .unwrap_or(f64::NAN)
    });
    if temps.iter().any(|x| !x.is_finite() || *x <= 0.0) {
        bail!("invalid Gutsy calibration")
    }
    #[cfg(windows)]
    let dependencies = super::windows::bundle_for_native_openmp(
        library.parent().context("native DLL has no parent")?,
    )?;
    #[cfg(not(windows))]
    let dependencies = Value::Null;
    let library = LlamaLibrary::load_gutsy_windows(library)?;
    let mut decoder = LlamaDecoder::load_gutsy(library, gguf)?;
    let mut labels = Vec::new();
    for label in ('A'..='P').chain(std::iter::once('Z')) {
        let ids = decoder.tokenize(&label.to_string(), false)?;
        if ids.len() != 1 || labels.contains(&ids[0]) {
            bail!("Gutsy labels require distinct single native tokens")
        }
        labels.push(ids[0]);
    }
    let mut settings = decoder.execution_settings();
    settings["request_batch_policy"] =
        json!("one request; questions evaluated in order as independent full rows");
    settings["prefix_reuse"] = json!(false);
    settings["native_dependencies"] = dependencies;
    emit(
        json!({"ready":true,"model":model,"device":decoder.actual_device(),"runtime":"native-gutsy-035","gpu_layers_requested":0,"execution_settings":settings}),
    )?;
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    loop {
        let mut line = Vec::new();
        let n = (&mut input)
            .take(16 * 1024 * 1024 + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(());
        }
        if n > 16 * 1024 * 1024 {
            bail!("Gutsy worker input exceeds 16 MiB")
        }
        let prepared = (|| -> Result<_> {
            let value: Value = serde_json::from_slice(&line)?;
            let audit = value.get("audit_plan").is_some();
            let request: SystemOneRequest = serde_json::from_value(if audit {
                value["audit_plan"].clone()
            } else {
                value
            })?;
            if request.model.as_deref().is_some_and(|id| id != model) {
                bail!("requested model is not loaded")
            }
            let rows = plan(&request)?;
            let ids = rows
                .iter()
                .map(|row| decoder.tokenize(&row.prompt, true))
                .collect::<Result<Vec<_>>>()?;
            if ids
                .iter()
                .any(|ids| ids.is_empty() || ids.len() > MAX_TOKENS)
            {
                bail!("Gutsy prompt exceeds 8192 tokens; no truncation")
            }
            Ok((rows, ids, audit))
        })();
        let (rows, ids, audit) = match prepared {
            Ok(x) => x,
            Err(error) => {
                emit(json!({"error":error.to_string(),"kind":"invalid_request"}))?;
                continue;
            }
        };
        if audit {
            emit(
                json!({"plan":rows.iter().zip(&ids).map(|(row,ids)|json!({"id":row.id,"prompt":row.prompt,"token_ids":ids,"label_ids":if row.kind==QuestionKind::Noul {labels[..2].to_vec()}else{labels[..row.keys.len()].iter().copied().chain(std::iter::once(labels[16])).collect::<Vec<_>>()}})).collect::<Vec<_>>()}),
            )?;
            continue;
        }
        let prediction = (|| -> Result<SystemOneResponse> {
            let mut answers = JsonMap::new();
            for (row, ids) in rows.iter().zip(&ids) {
                let selected = if row.kind == QuestionKind::Noul {
                    labels[..2].to_vec()
                } else {
                    labels[..row.keys.len()]
                        .iter()
                        .copied()
                        .chain(std::iter::once(labels[16]))
                        .collect()
                };
                let logits = decoder.gutsy_logits(ids, &selected)?;
                let temp = temps[match row.kind {
                    QuestionKind::Choice => 0,
                    QuestionKind::Noul => 1,
                    QuestionKind::Score => 2,
                }];
                answers.insert(row.id.clone(), answer(row, &logits, temp)?);
            }
            Ok(SystemOneResponse {
                model: model.into(),
                answers,
                usage: Usage {
                    input_tokens: ids.iter().map(Vec::len).sum(),
                    output_tokens: 0,
                },
            })
        })();
        match prediction {
            Ok(value) => emit(json!({"ok":value}))?,
            Err(error) => {
                emit(json!({"error":error.to_string(),"kind":"runtime_unavailable"}))?;
                return Err(error);
            }
        }
    }
}
