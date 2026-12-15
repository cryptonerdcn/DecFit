//! Convert a single labeled question into the existing strict evaluation suite.
use crate::domain::{NormalizedQuestion, Question, QuestionKind};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs, path::Path};

pub struct PreparedSuite {
    pub bytes: Vec<u8>,
    pub provenance: Value,
}

pub fn prepare(
    suite: Option<&Path>,
    input: Option<&Path>,
    question: Option<&Path>,
    language: &str,
) -> Result<PreparedSuite> {
    match (suite, input, question) {
        (Some(path), None, None) => {
            crate::evaluation::scope(path)?;
            let bytes = fs::read(path)?;
            Ok(PreparedSuite {
                provenance: json!({"format":"suite","source_sha256":hash(&bytes),"raw_data":"frozen suite contains supplied private cases"}),
                bytes,
            })
        }
        (None, Some(path), Some(question_path)) => {
            let source = fs::read(path).context("reading labeled input")?;
            let question_bytes = fs::read(question_path).context("reading question template")?;
            let template: Value = serde_json::from_slice(&question_bytes)
                .context("question must be one JSON question with type/instructions/criteria")?;
            let question: Question = serde_json::from_value(template.clone())?;
            crate::domain::validate_request_fields(
                &json!({"state":"example","questions":{"decision":template}}),
            )?;
            let normalized = NormalizedQuestion::from_api("decision", &question)?;
            let extension = path
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let rows = match extension.as_str() {
                "csv" => csv_rows(std::str::from_utf8(&source).context("CSV must be UTF-8")?)?,
                "jsonl" | "ndjson" => {
                    jsonl_rows(std::str::from_utf8(&source).context("JSONL must be UTF-8")?)?
                }
                _ => bail!(
                    "labeled input must end in .csv, .jsonl or .ndjson; use --suite for an existing suite"
                ),
            };
            let bytes = build_suite(&rows, &template, &normalized, language, &hash(&source))?;
            Ok(PreparedSuite {
                bytes,
                provenance: json!({"format":extension,"source_sha256":hash(&source),"question_sha256":hash(&question_bytes),"label_policy":"exact choice labels; boolean yes/no or true/false; zero-based score index or exact level text","raw_data":"source cases remain local; no upload"}),
            })
        }
        _ => bail!("use --suite FILE, or --input FILE --question FILE; do not combine them"),
    }
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn build_suite(
    rows: &[Value],
    template: &Value,
    question: &NormalizedQuestion,
    language: &str,
    source: &str,
) -> Result<Vec<u8>> {
    ensure!(!rows.is_empty(), "labeled input contains no rows");
    ensure!(!language.trim().is_empty(), "language must not be empty");
    let mut cases = Vec::new();
    let mut ids = HashSet::new();
    for (index, row) in rows.iter().enumerate() {
        let object = row
            .as_object()
            .context("each input row must be an object")?;
        for key in object.keys() {
            ensure!(
                ["id", "text", "state", "label", "language", "rationale"].contains(&key.as_str()),
                "unsupported input column `{key}`"
            );
        }
        ensure!(
            object.contains_key("state") != object.contains_key("text"),
            "row {} needs exactly one text or state field",
            index + 1
        );
        let state = object.get("state").or_else(|| object.get("text")).unwrap();
        crate::domain::render_state(state).with_context(|| format!("row {} state", index + 1))?;
        let label = object.get("label").context("each row needs a label")?;
        let expected =
            expected(label, question).with_context(|| format!("row {} label", index + 1))?;
        let id = match object.get("id") {
            None => format!("row-{}", index + 1),
            Some(Value::String(id)) if !id.trim().is_empty() => id.clone(),
            _ => bail!("row {} id must be a nonempty string", index + 1),
        };
        ensure!(ids.insert(id.clone()), "duplicate input id `{id}`");
        let lang = object
            .get("language")
            .map(|v| v.as_str().context("language must be a string"))
            .transpose()?
            .unwrap_or(language);
        ensure!(
            !lang.trim().is_empty(),
            "row {} language must not be empty",
            index + 1
        );
        let rationale = object
            .get("rationale")
            .map(|v| v.as_str().context("rationale must be a string"))
            .transpose()?
            .unwrap_or("Label supplied by the user; DecFit has not independently verified it.");
        ensure!(!rationale.trim().is_empty(), "rationale must not be empty");
        cases.push(json!({"id":id,"language":lang,"rationale":rationale,"request":{"state":state,"questions":{"decision":template}},"expected":{"decision":expected}}));
    }
    Ok(serde_json::to_vec_pretty(
        &json!({"schema_version":1,"id":format!("import-{}",&source[..16]),"description":"User-supplied labels imported locally. Descriptive task evidence, not general quality or calibration.","cases":cases,"rejections":[]}),
    )?)
}

fn expected(label: &Value, q: &NormalizedQuestion) -> Result<Value> {
    match q.kind {
        QuestionKind::Choice => {
            let label = label
                .as_str()
                .context("choice label must be an exact option name")?;
            ensure!(
                q.labels.iter().any(|v| v == label),
                "choice label `{label}` does not name an option"
            );
            Ok(json!({"type":"choice","label":label}))
        }
        QuestionKind::Noul => {
            let value = if let Some(value) = label.as_bool() {
                value
            } else {
                match label
                    .as_str()
                    .map(|v| v.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    Some("true" | "yes" | "1") => true,
                    Some("false" | "no" | "0") => false,
                    _ if label == &json!(1) => true,
                    _ if label == &json!(0) => false,
                    _ => bail!("noul label must be true/false, yes/no, or 1/0"),
                }
            };
            Ok(json!({"type":"noul","value":value}))
        }
        QuestionKind::Score => {
            let levels = q
                .criteria
                .as_ref()
                .and_then(Value::as_array)
                .context("score import needs an array of level names")?;
            let named = levels.iter().position(|v| v == label);
            let level = named
                .or_else(|| label.as_u64().and_then(|n| usize::try_from(n).ok()))
                .or_else(|| label.as_str().and_then(|v| v.parse::<usize>().ok()))
                .context("score label must be an exact level text or zero-based index")?;
            ensure!(
                level < levels.len(),
                "score level is outside the supplied scale"
            );
            Ok(json!({"type":"score","level":level}))
        }
    }
}

fn jsonl_rows(text: &str) -> Result<Vec<Value>> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(i, line)| {
            serde_json::from_str(line).with_context(|| format!("invalid JSONL line {}", i + 1))
        })
        .collect()
}

/// RFC4180-style UTF-8 fields, including quoted commas, line breaks and escaped quotes.
fn csv_records(text: &str) -> Result<Vec<Vec<String>>> {
    let mut records = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut closed = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                    closed = true;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() && !closed => quoted = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                    closed = false;
                }
                '\r' | '\n' => {
                    if ch == '\r' && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                    closed = false;
                }
                '"' => bail!("CSV quote must start a field or escape a quoted quote"),
                _ => {
                    ensure!(!closed, "unexpected data after a closing CSV quote");
                    field.push(ch);
                }
            }
        }
    }
    ensure!(!quoted, "unterminated CSV quoted field");
    if !field.is_empty() || !row.is_empty() || closed {
        row.push(field);
        records.push(row);
    }
    Ok(records)
}
fn csv_rows(text: &str) -> Result<Vec<Value>> {
    let mut records = csv_records(text)?.into_iter();
    let headers = records.next().context("CSV is empty")?;
    let mut unique = HashSet::new();
    for header in &headers {
        ensure!(
            !header.is_empty() && unique.insert(header),
            "CSV headers must be nonempty and unique"
        );
        ensure!(
            ["id", "text", "state", "label", "language", "rationale"].contains(&header.as_str()),
            "unsupported CSV header `{header}`"
        );
    }
    ensure!(
        unique.contains(&"label".to_owned()),
        "CSV needs a label column"
    );
    let mut rows = Vec::new();
    for (index, fields) in records.enumerate() {
        if fields.len() == 1 && fields[0].is_empty() {
            continue;
        }
        ensure!(
            fields.len() == headers.len(),
            "CSV row {} has {} fields; expected {}",
            index + 2,
            fields.len(),
            headers.len()
        );
        let row: serde_json::Map<_, _> = headers
            .iter()
            .cloned()
            .zip(fields.into_iter().map(Value::String))
            .collect();
        rows.push(serde_json::to_value(row)?);
    }
    Ok(rows)
}
