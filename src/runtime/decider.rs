//! Decider plain prompts and readout, adapted from the fixed Apache-2.0 upstream source
//! 23579f7a7e8f10e1045be492af3c1c05a005d67c. This adapter is under comparison.
//! It preserves the model protocol; it does not use Laya's head or rendering.
#![allow(dead_code)]

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use tokenizers::Tokenizer;

use crate::domain::{JsonMap, Question, QuestionKind, SystemOneRequest, SystemOneResponse, Usage};

pub struct DeciderProtocol {
    tokenizer: Tokenizer,
    pub letters: Vec<i32>,
    temperatures: [f32; 3],
}

#[derive(Debug, Serialize)]
pub struct PromptRow {
    pub ids: Vec<i32>,
    pub slots: Vec<usize>,
    pub nopts: Vec<usize>,
    pub temperature: f32,
}

struct RenderedQuestion {
    kind: QuestionKind,
    text: String,
    options: Vec<String>,
    names: Vec<String>,
    legend: Vec<String>,
}

pub struct DeciderPlan {
    questions: JsonMap<RenderedQuestion>,
    // Question id, isolated score, first row, row count.
    index: Vec<(String, bool, usize, usize)>,
    pub rows: Vec<PromptRow>,
}

fn encode(tokenizer: &Tokenizer, text: &str) -> Result<Vec<i32>> {
    let encoded = tokenizer
        .encode(text, false)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    encoded
        .get_ids()
        .iter()
        .map(|id| i32::try_from(*id).context("token id exceeds i32"))
        .collect()
}

impl DeciderProtocol {
    pub fn load(root: &Path) -> Result<Self> {
        let tokenizer = Tokenizer::from_file(root.join("tokenizer.json"))
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let cfg: Value = serde_json::from_slice(&std::fs::read(root.join("decider_config.json"))?)?;
        if cfg["neutralize_none"] != false
            || cfg["isolated_levels"] != true
            || cfg["schema_first"].as_bool().unwrap_or(false)
            || cfg["chat_template"].as_bool().unwrap_or(false)
            || cfg["layout"].as_str().is_some_and(|x| x != "plain")
        {
            bail!("native adapter requires the validated plain, isolated Decider configuration")
        }
        let base = cfg["temperature"]
            .as_f64()
            .context("missing Decider temperature")?;
        let mut temperatures = [base as f32; 3];
        for (i, kind) in ["choice", "noul", "score"].iter().enumerate() {
            if let Some(value) = cfg["temperature_by_type"][kind].as_f64() {
                temperatures[i] = value as f32;
            }
        }
        if temperatures.iter().any(|t| !t.is_finite() || *t <= 0.0) {
            bail!("Decider temperatures must be finite and positive")
        }
        let mut names = ('A'..='Z').map(|c| c.to_string()).collect::<Vec<_>>();
        for a in 'A'..='Z' {
            for b in 'A'..='Z' {
                names.push(format!("{a}{b}"));
            }
        }
        let mut letters = Vec::new();
        for name in names {
            let ids = encode(&tokenizer, &name)?;
            if ids.len() == 1 {
                if letters.contains(&ids[0]) {
                    bail!("Decider label token table is not unique")
                }
                letters.push(ids[0]);
            }
            if letters.len() == 255 {
                break;
            }
        }
        if letters.len() != 255 {
            bail!("tokenizer does not provide 255 single-token Decider labels")
        }
        Ok(Self {
            tokenizer,
            letters,
            temperatures,
        })
    }

    pub fn plan(&self, request: &SystemOneRequest) -> Result<DeciderPlan> {
        request.validate()?;
        let state = match &request.state {
            Value::String(s) => s.clone(),
            value => python_json(&annotate_indices(value)),
        };
        let context = encode(&self.tokenizer, &format!("Context:\n{state}"))?;
        if context.len() > 3072 {
            bail!("state exceeds DecFit's 3072-token GGUF limit")
        }
        let mut plan = DeciderPlan {
            questions: JsonMap::new(),
            index: Vec::new(),
            rows: Vec::new(),
        };
        for (id, question) in &request.questions {
            let rendered = render_question(question)?;
            let first = plan.rows.len();
            let isolated = rendered.kind == QuestionKind::Score;
            if isolated {
                for level in &rendered.legend {
                    let text = format!(
                        "{}\nProposed answer: {}\nDoes the proposed answer fit?",
                        rendered.text,
                        strip_level_number(level)
                    );
                    plan.rows.push(self.row(
                        &context,
                        &text,
                        &["no".to_owned(), "yes".to_owned()],
                        rendered.kind,
                    )?);
                }
            } else {
                plan.rows.push(self.row(
                    &context,
                    &rendered.text,
                    &rendered.options,
                    rendered.kind,
                )?);
            }
            plan.index
                .push((id.clone(), isolated, first, plan.rows.len() - first));
            plan.questions.insert(id.clone(), rendered);
        }
        Ok(plan)
    }

    fn row(
        &self,
        context: &[i32],
        question: &str,
        options: &[String],
        kind: QuestionKind,
    ) -> Result<PromptRow> {
        let head = format!("\n\nQuestion: {question}\nOptions:");
        let tail = "\nAnswer: (";
        let mut ids = context.to_vec();
        if options.len() <= 10 {
            let mut piece = head;
            for (i, text) in options.iter().enumerate() {
                piece.push_str(&format!("\n({}) {text}", (b'A' + i as u8) as char));
            }
            piece.push_str(tail);
            ids.extend(encode(&self.tokenizer, &piece)?);
        } else {
            ids.extend(encode(&self.tokenizer, &head)?);
            let open = encode(&self.tokenizer, "\n(")?;
            for (i, text) in options.iter().enumerate() {
                ids.extend_from_slice(&open);
                ids.push(self.letters[i]);
                ids.extend(encode(&self.tokenizer, &format!(") {text}"))?);
            }
            ids.extend(encode(&self.tokenizer, tail)?);
        }
        if ids.len() > 4096 {
            bail!("a question exceeds DecFit's 4096-token GGUF row limit")
        }
        let slot = ids.len() - 1;
        let temperature = self.temperatures[match kind {
            QuestionKind::Choice => 0,
            QuestionKind::Noul => 1,
            QuestionKind::Score => 2,
        }];
        Ok(PromptRow {
            ids,
            slots: vec![slot],
            nopts: vec![options.len()],
            temperature,
        })
    }
}

fn present(value: Option<&Value>) -> bool {
    value.is_some_and(|v| !v.is_null() && v != "")
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| python_json(value))
}

fn render_question(question: &Question) -> Result<RenderedQuestion> {
    let kind = QuestionKind::parse(&question.kind)?;
    let criteria = question.criteria.as_ref().filter(|v| !v.is_null());
    let mut ins = text(&question.instructions);
    if kind == QuestionKind::Noul
        && (question.instructions.is_null() || question.instructions == "")
    {
        if !present(criteria.and_then(|c| c.get("false")))
            && !present(criteria.and_then(|c| c.get("true")))
        {
            bail!("noul without instructions requires a true or false description")
        }
        ins = "Which answer fits the context?".to_owned();
    }
    if ins.is_empty() {
        bail!("question without instructions")
    }
    let mut names = Vec::new();
    let mut options = Vec::new();
    let mut legend = Vec::new();
    match kind {
        QuestionKind::Choice => match criteria {
            Some(Value::Object(map)) if (2..=255).contains(&map.len()) => {
                for (name, value) in map {
                    names.push(name.clone());
                    options.push(if present(Some(value)) {
                        format!("{name}: {}", text(value))
                    } else {
                        name.clone()
                    });
                }
            }
            Some(Value::Array(values)) if (2..=255).contains(&values.len()) => {
                for value in values {
                    let name = python_str(value);
                    // Python's list-to-map conversion keeps the first key position.
                    if !names.contains(&name) {
                        names.push(name.clone());
                        options.push(name);
                    }
                }
                if names.len() < 2 {
                    bail!("choice requires at least two distinct options")
                }
            }
            _ => bail!("choice requires 2 to 255 options"),
        },
        QuestionKind::Noul => {
            for (key, name) in [("false", "no"), ("true", "yes")] {
                let value = criteria.and_then(|c| c.get(key));
                options.push(if present(value) {
                    format!("{name}: {}", text(value.unwrap()))
                } else {
                    name.to_owned()
                });
            }
        }
        QuestionKind::Score => {
            let levels = criteria
                .and_then(Value::as_array)
                .context("score requires an ordered criteria array")?;
            for (i, value) in levels.iter().enumerate() {
                names.push(i.to_string());
                legend.push(text(value));
                options.push(format!("{i}: {}", text(value)));
            }
        }
    }
    Ok(RenderedQuestion {
        kind,
        text: ins,
        options,
        names,
        legend,
    })
}

fn strip_level_number(value: &str) -> &str {
    static PREFIX: OnceLock<Regex> = OnceLock::new();
    // Python also treats U+001C..U+001F as whitespace. Both engines use
    // Unicode decimal digits for \d; an ASCII-only scan changes Arabic legends.
    let pattern = PREFIX.get_or_init(|| {
        Regex::new(r"^[\s\x{001c}-\x{001f}]*-?\d+[\s\x{001c}-\x{001f}]*:[\s\x{001c}-\x{001f}]*")
            .unwrap()
    });
    pattern
        .find(value)
        .map(|m| &value[m.end()..])
        .unwrap_or(value)
}

fn annotate_indices(value: &Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(
            values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let annotated = annotate_indices(v);
                    if values.len() < 8 {
                        return annotated;
                    }
                    let mut out = Map::new();
                    out.insert("_index".to_owned(), json!(i));
                    if let Value::Object(map) = annotated {
                        out.extend(map);
                    } else {
                        out.insert("value".to_owned(), annotated);
                    }
                    Value::Object(out)
                })
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), annotate_indices(v)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn python_number(value: &serde_json::Number) -> String {
    if !value.is_f64() {
        return value.to_string();
    }
    let number = format!("{:?}", value.as_f64().unwrap());
    if let Some((mantissa, exponent)) = number.split_once('e') {
        let exponent: i32 = exponent.parse().unwrap();
        format!(
            "{mantissa}e{}{:#02}",
            if exponent < 0 { '-' } else { '+' },
            exponent.abs()
        )
    } else {
        number
    }
}

pub(crate) fn python_json(value: &Value) -> String {
    match value {
        Value::Number(v) => python_number(v),
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(python_json)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", serde_json::to_string(k).unwrap(), python_json(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => serde_json::to_string(value).unwrap(),
    }
}

fn python_repr(value: &Value) -> String {
    match value {
        Value::String(s) => {
            static NONPRINTING: OnceLock<Regex> = OnceLock::new();
            let nonprinting = NONPRINTING.get_or_init(|| Regex::new(r"[\p{C}\p{Z}]").unwrap());
            let quote = if s.contains('\'') && !s.contains('"') {
                '"'
            } else {
                '\''
            };
            let mut out = String::from(quote);
            for c in s.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c == quote => {
                        out.push('\\');
                        out.push(c);
                    }
                    c if c != ' ' && nonprinting.is_match(&c.to_string()) => {
                        let code = c as u32;
                        out.push_str(&if code <= 0xff {
                            format!("\\x{code:02x}")
                        } else if code <= 0xffff {
                            format!("\\u{code:04x}")
                        } else {
                            format!("\\U{code:08x}")
                        });
                    }
                    c => out.push(c),
                }
            }
            out.push(quote);
            out
        }
        Value::Null => "None".to_owned(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Value::Number(v) => python_number(v),
        Value::Array(v) => format!(
            "[{}]",
            v.iter().map(python_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(v) => format!(
            "{{{}}}",
            v.iter()
                .map(|(k, v)| format!("{}: {}", python_repr(&json!(k)), python_repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn python_str(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| python_repr(value))
}

pub(crate) fn rounded(value: f64, places: usize) -> f64 {
    // Decimal formatting rounds the original binary float, as Python round does.
    // Multiplication by 10^places can introduce a different tie before rounding.
    format!("{value:.places$}").parse().unwrap()
}

pub fn softmax(logits: &[f32], temperature: f32) -> Result<Vec<f32>> {
    if logits.len() < 2
        || logits.iter().any(|x| !x.is_finite())
        || !temperature.is_finite()
        || temperature <= 0.0
    {
        bail!("invalid Decider logits or temperature")
    }
    let values = logits.iter().map(|x| x / temperature).collect::<Vec<_>>();
    let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let exp = values.iter().map(|x| (x - max).exp()).collect::<Vec<_>>();
    let sum: f32 = exp.iter().sum();
    Ok(exp.iter().map(|x| x / sum).collect())
}

impl DeciderPlan {
    pub fn assemble(&self, model: &str, probabilities: &[Vec<f32>]) -> Result<SystemOneResponse> {
        if probabilities.len() != self.rows.len() {
            bail!("Decider probability row count differs from the prompt plan")
        }
        for (row, p) in self.rows.iter().zip(probabilities) {
            if p.len() != row.nopts[0] || p.iter().any(|x| !x.is_finite() || *x < 0.0 || *x > 1.0) {
                bail!("Decider probability row is invalid")
            }
        }
        let mut answers = JsonMap::new();
        for (id, isolated, start, count) in &self.index {
            let question = &self.questions[id];
            let fit = if *isolated {
                probabilities[*start..*start + count]
                    .iter()
                    .map(|p| p[1] as f64)
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let p = if *isolated {
                fit.clone()
            } else {
                probabilities[*start].iter().map(|x| *x as f64).collect()
            };
            let mass: f64 = p.iter().sum();
            let p = p
                .iter()
                .map(|x| x / if mass == 0.0 { 1e-9 } else { mass })
                .collect::<Vec<_>>();
            let mut answer = format_answer(question, &p);
            if *isolated {
                answer["level_fit"] = Value::Object(
                    fit.iter()
                        .enumerate()
                        .map(|(i, x)| (i.to_string(), json!(rounded(*x, 4))))
                        .collect(),
                );
                answer["fit_mass"] = json!(rounded(if mass == 0.0 { 1e-9 } else { mass }, 4));
            }
            answers.insert(id.clone(), answer);
        }
        let min = self.rows.iter().map(|row| row.ids.len()).min().unwrap_or(0);
        let common = (0..min)
            .take_while(|i| self.rows.iter().all(|r| r.ids[*i] == self.rows[0].ids[*i]))
            .count();
        let tokens = common
            + self
                .rows
                .iter()
                .map(|r| r.ids.len() - common)
                .sum::<usize>();
        Ok(SystemOneResponse {
            model: model.to_owned(),
            answers,
            usage: Usage {
                input_tokens: tokens,
                output_tokens: 0,
            },
        })
    }
}

fn format_answer(question: &RenderedQuestion, probabilities: &[f64]) -> Value {
    let sum = probabilities.iter().sum::<f64>();
    let p = probabilities
        .iter()
        .map(|x| x / if sum == 0.0 { 1.0 } else { sum })
        .collect::<Vec<_>>();
    let mut top = 0;
    for i in 1..p.len() {
        if p[i] > p[top] {
            top = i
        }
    }
    if question.kind == QuestionKind::Noul {
        return json!({"type":"noul","noul":rounded(p[1],4)});
    }
    let n = p.len() as f64;
    let entropy = -p
        .iter()
        .filter(|x| **x > 0.0)
        .map(|x| x * x.ln())
        .sum::<f64>();
    let certainty = (1.0 - entropy / n.ln()).max(0.0);
    let probabilities = Value::Object(
        p.iter()
            .enumerate()
            .map(|(i, x)| (question.names[i].clone(), json!(rounded(*x, 4))))
            .collect(),
    );
    if question.kind == QuestionKind::Choice {
        json!({"type":"choice","choice":question.names[top],"confidence":rounded(((n*p[top]-1.0)/(n-1.0)).clamp(0.0,1.0),4),"x_p_max":rounded(p[top],4),"certainty":rounded(certainty,4),"probabilities":probabilities})
    } else {
        let confidence_p = if sum == 0.0 {
            vec![1.0 / n; p.len()]
        } else {
            p.clone()
        };
        let spread = confidence_p
            .iter()
            .enumerate()
            .map(|(i, x)| x * (i as f64 - top as f64).abs())
            .sum::<f64>();
        let uniform = (0..p.len())
            .map(|i| (i as f64 - (n - 1.0) / 2.0).abs())
            .sum::<f64>()
            / n;
        json!({"type":"score","score":rounded(p.iter().enumerate().map(|(i,x)| i as f64*x).sum(),2),"confidence":rounded((1.0-spread/uniform).clamp(0.0,1.0),4),"x_p_max":rounded(p[top],4),"certainty":rounded(certainty,4),"legend":Value::Object(question.legend.iter().enumerate().map(|(i,x)| (i.to_string(),json!(x))).collect()),"probabilities":probabilities})
    }
}

/// Native worker. The parent owns its process and enforces deadlines.
/// Input errors keep the worker alive; engine failure makes the worker exit.
pub fn run_worker(
    model_root: &Path,
    gguf: &Path,
    library: &Path,
    model: &str,
    device: crate::config::Device,
) -> Result<()> {
    let protocol = DeciderProtocol::load(model_root)?;
    #[cfg(not(any(windows, target_os = "linux")))]
    let library = super::llama::LlamaLibrary::load_portable_decider(library)?;
    #[cfg(any(windows, target_os = "linux"))]
    let library = super::llama::LlamaLibrary::load(library)?;
    let mut decoder = super::llama::LlamaDecoder::load(library, gguf, device, 4096)?;
    fn emit(value: Value) -> Result<()> {
        let mut out = std::io::stdout().lock();
        serde_json::to_writer(&mut out, &value)?;
        out.write_all(b"\n")?;
        out.flush()?;
        Ok(())
    }
    emit(
        json!({"ready":true,"model":model,"device":decoder.actual_device(),"runtime":"native-decider","gpu_layers_requested":if device == crate::config::Device::Cpu {0} else {-1},"execution_settings":decoder.execution_settings()}),
    )?;
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    loop {
        let mut line = Vec::new();
        const LIMIT: u64 = 16 * 1024 * 1024;
        let n = (&mut input).take(LIMIT + 1).read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(());
        }
        if n as u64 > LIMIT {
            emit(
                json!({"error":"native worker input exceeds 16 MiB","kind":"runtime_unavailable"}),
            )?;
            bail!("native worker input exceeds 16 MiB")
        }
        let prepared = (|| -> Result<DeciderPlan> {
            let request: SystemOneRequest = serde_json::from_slice(&line)?;
            if request.model.as_deref().is_some_and(|id| id != model) {
                bail!("requested model is not loaded")
            }
            protocol.plan(&request)
        })();
        let plan = match prepared {
            Ok(plan) => plan,
            Err(error) => {
                emit(json!({"error":error.to_string(),"kind":"invalid_request"}))?;
                continue;
            }
        };
        let prediction = (|| -> Result<SystemOneResponse> {
            let mut probabilities = Vec::with_capacity(plan.rows.len());
            for row in &plan.rows {
                let logits = decoder.option_logits(
                    &row.ids,
                    &row.slots,
                    &protocol.letters[..row.nopts[0]],
                )?;
                probabilities.push(softmax(&logits[0], row.temperature)?);
            }
            plan.assemble(model, &probabilities)
        })();
        match prediction {
            Ok(response) => emit(json!({"ok":response}))?,
            Err(error) => {
                emit(json!({"error":error.to_string(),"kind":"runtime_unavailable"}))?;
                return Err(error.context("native decoder failed"));
            }
        }
    }
}
