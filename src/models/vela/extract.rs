use super::text_spans;
use super::{Contract, Vela, load_contract, text};
use crate::{
    cache,
    diagnostics::Fault,
    domain::Usage,
    service::RuntimeUnavailable,
    tasks::{ExtractKind, ExtractRequest, ExtractResponse, ExtractedSet, VELA_EXTRACT_LIMITS},
};
use anyhow::{Context, Result, bail};
use indexmap::IndexMap;
use ort::{
    session::{RunOptions, Session},
    value::Tensor,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const PROCESSING_LIMIT: Duration = Duration::from_secs(30);
fn remaining(started: Instant) -> Result<Duration> {
    PROCESSING_LIMIT
        .checked_sub(started.elapsed())
        .filter(|time| !time.is_zero())
        .ok_or_else(|| {
            RuntimeUnavailable::error(
                Fault::RequestTimeout,
                "Vela extraction exceeded its 30 second processing limit; reduce input",
            )
        })
}

struct SetPlan {
    id: String,
    names: Vec<String>,
    start: usize,
    threshold: Option<f64>,
}
struct SpanPlan {
    id: String,
    names: Vec<String>,
    offsets: Vec<(usize, usize)>,
    threshold: Option<f64>,
    state_tokens: usize,
}
struct Row {
    ids: Vec<i64>,
    qi: Vec<i64>,
    oi: Vec<i64>,
    ui: Vec<i64>,
    ei: Vec<i64>,
    sets: Vec<SetPlan>,
    span: Option<SpanPlan>,
}
fn option(name: &str, value: &Value) -> String {
    if value.is_null() {
        name.into()
    } else {
        let description = text(value);
        if description.is_empty() {
            name.into()
        } else {
            format!("{name}: {description}")
        }
    }
}
fn prepare(contract: &Contract, request: &ExtractRequest, started: Instant) -> Result<Vec<Row>> {
    request.validate()?;
    remaining(started)?;
    if request
        .model
        .as_deref()
        .is_some_and(|id| id != cache::VELA_CPU_ID)
    {
        bail!("extract model differs from the loaded Vela binding")
    }
    let encoding = contract
        .tokenizer
        .encode(request.state.as_str(), false)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    remaining(started)?;
    // Four row markers are required even before schema/entity tokens. Reject
    // oversized states before building character/word indices or row copies.
    if encoding.len() + 4 > VELA_EXTRACT_LIMITS.row_tokens {
        bail!("Vela extraction schema and state exceed 8192 tokens; no input was truncated")
    }
    let spans = request
        .questions
        .iter()
        .filter(|(_, q)| q.kind == ExtractKind::Span)
        .collect::<Vec<_>>();
    let count = spans.len().max(1);
    let mut rows = Vec::new();
    let mut total = 0;
    for index in 0..count {
        let mut row = Row {
            ids: vec![2],
            qi: Vec::new(),
            oi: Vec::new(),
            ui: Vec::new(),
            ei: Vec::new(),
            sets: Vec::new(),
            span: None,
        };
        if index == 0 {
            for (id, q) in request
                .questions
                .iter()
                .filter(|(_, q)| q.kind == ExtractKind::Set)
            {
                let q_position = row.ids.len() as i64;
                row.ids.push(256000);
                row.ids
                    .extend(contract.encode(&if q.instructions.is_null() {
                        String::new()
                    } else {
                        text(&q.instructions)
                    })?);
                let own = row.sets.len() as i64;
                let start = row.oi.len() / 3;
                for (name, value) in &q.criteria {
                    row.oi.extend([0, row.ids.len() as i64, own]);
                    row.ids.push(256001);
                    row.ids.extend(contract.encode(&option(name, value))?);
                }
                row.qi.extend([0, q_position, 0, 0]);
                row.sets.push(SetPlan {
                    id: id.clone(),
                    names: q.criteria.keys().cloned().collect(),
                    start,
                    threshold: q.threshold,
                });
            }
        }
        if let Some((id, q)) = spans.get(index) {
            for (name, value) in &q.criteria {
                row.ei.extend([0, row.ids.len() as i64]);
                row.ids.push(256006);
                row.ids.extend(contract.encode(&option(name, value))?);
            }
            row.span = Some(SpanPlan {
                id: (*id).clone(),
                names: q.criteria.keys().cloned().collect(),
                offsets: Vec::new(),
                threshold: q.threshold,
                state_tokens: encoding.len(),
            });
        }
        row.ids.push(256003);
        let start = row.ids.len() as i64;
        row.ids.push(256004);
        row.ids
            .extend(encoding.get_ids().iter().map(|id| *id as i64));
        let end = row.ids.len() as i64;
        row.ids.push(1);
        if row.ids.len() > VELA_EXTRACT_LIMITS.row_tokens {
            bail!("Vela extraction schema and state exceed 8192 tokens; no input was truncated")
        }
        total += row.ids.len();
        if total > VELA_EXTRACT_LIMITS.request_tokens {
            bail!("Vela extraction exceeds 32768 encoded request tokens; no input was truncated")
        }
        for q in row.qi.chunks_mut(4) {
            q[2] = start;
            q[3] = end;
        }
        remaining(started)?;
        rows.push(row);
    }
    // Set-only extraction does not use word indices. Build Span indices only
    // after every encoded row and the total request passed their token bounds.
    if rows.iter().any(|row| row.span.is_some()) {
        let offsets = text_spans::token_offsets(&request.state, encoding.get_offsets())?;
        remaining(started)?;
        let words = text_spans::first_tokens(&request.state, &offsets);
        remaining(started)?;
        for row in &mut rows {
            if let Some(span) = &mut row.span {
                span.offsets = words.iter().map(|(offset, _)| *offset).collect();
                let state_start = (row.ids.len() - encoding.len() - 1) as i64;
                for (_, token) in &words {
                    row.ui.extend([0, state_start + *token as i64]);
                }
            }
        }
    }
    remaining(started)?;
    Ok(rows)
}
pub(super) fn validate(body: &Value) -> Result<()> {
    let request: ExtractRequest = serde_json::from_value(body.clone())?;
    request.validate()
}
pub(super) fn integrity(root: &Path, body: &Value) -> Result<Value> {
    let request: ExtractRequest = serde_json::from_value(body.clone())?;
    let rows = prepare(&load_contract(root)?, &request, Instant::now())?;
    Ok(
        json!({"status":"verified_no_truncation","source":"fixed Vela marker-safe tokenizer and exact Set/Span schema, entity and original-codepoint word indices","row_tokens":rows.iter().map(|r|r.ids.len()).collect::<Vec<_>>(),"request_encoded_tokens":rows.iter().map(|r|r.ids.len()).sum::<usize>(),"offsets":"original Unicode code points; exact UTF-8 boundary mapping","input_strategy":"raw text state; each additional Span question has its own row; no windows or truncation"}),
    )
}
fn sigmoid(value: f64) -> f64 {
    if value >= 0. {
        1. / (1. + (-value).exp())
    } else {
        let e = value.exp();
        e / (1. + e)
    }
}
fn threshold(cal: &Value, key: &str, fallback: &str) -> Result<f64> {
    cal["thresholds"][key]
        .as_f64()
        .or_else(|| cal["thresholds"][fallback].as_f64())
        .context("missing fixed extraction threshold")
}
fn pii(cal: &Value, q: &SpanPlan) -> bool {
    q.id == "pii"
        || q.names.iter().all(|name| {
            cal["pii_types"]
                .as_array()
                .is_some_and(|types| types.iter().any(|v| v == name))
        })
}
fn span_threshold(cal: &Value, q: &SpanPlan) -> Result<(f64, String)> {
    if let Some(threshold) = q.threshold {
        return Ok((threshold, "request".into()));
    }
    if pii(cal, q) {
        let anchors = cal["pii_length_rule"]["anchors"]
            .as_array()
            .context("missing PII length anchors")?;
        let n = q.state_tokens.max(1) as f64;
        let points = anchors
            .iter()
            .map(|a| {
                Ok((
                    a["n_tokens"]
                        .as_f64()
                        .context("invalid PII anchor length")?,
                    a["threshold"]
                        .as_f64()
                        .context("invalid PII anchor threshold")?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let first = points.first().context("empty PII anchors")?;
        let last = points.last().unwrap();
        let mut value = if n <= first.0 { first.1 } else { last.1 };
        for pair in points.windows(2) {
            if n >= pair[0].0 && n <= pair[1].0 {
                let t = (n.ln() - pair[0].0.ln()) / (pair[1].0.ln() - pair[0].0.ln());
                value = (pair[0].1.ln() + (pair[1].1.ln() - pair[0].1.ln()) * t).exp();
                break;
            }
        }
        return Ok((value, "author pii:length".into()));
    }
    Ok((
        threshold(cal, &format!("span:{}", q.id), "span:*")?,
        "author calibration".into(),
    ))
}
fn run_row(
    session: &mut Session,
    row: &Row,
    request: &ExtractRequest,
    cal: &Value,
    options: &RunOptions,
    response: &mut ExtractResponse,
) -> Result<()> {
    let qi = if row.qi.is_empty() {
        vec![0i64, 0, 0, 1]
    } else {
        row.qi.clone()
    };
    let oi = if row.oi.is_empty() {
        vec![0i64, 0, 0]
    } else {
        row.oi.clone()
    };
    let ui = if row.ui.is_empty() {
        vec![0i64, 0]
    } else {
        row.ui.clone()
    };
    let ei = if row.ei.is_empty() {
        vec![0i64, 0]
    } else {
        row.ei.clone()
    };
    let result=session.run_with_options(ort::inputs!["input_ids"=>Tensor::from_array(([1,row.ids.len()],row.ids.clone()))?,"attention_mask"=>Tensor::from_array(([1,row.ids.len()],vec![1i64;row.ids.len()]))?,"q_index"=>Tensor::from_array(([qi.len()/4,4],qi))?,"opt_index"=>Tensor::from_array(([oi.len()/3,3],oi))?,"unit_index"=>Tensor::from_array(([ui.len()/2,2],ui.clone()))?,"ent_index"=>Tensor::from_array(([ei.len()/2,2],ei.clone()))?],options)?;
    let (shape, logits) = result["opt_logits"].try_extract_tensor::<f32>()?;
    if shape.to_vec() != vec![(row.oi.len() / 3).max(1) as i64]
        || logits.iter().any(|v| !v.is_finite())
    {
        bail!("Vela returned invalid extraction option logits")
    }
    let set_temperature = cal["temperature"]["set"]
        .as_f64()
        .context("missing Vela Set temperature")?;
    for q in &row.sets {
        let p = q
            .names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                (
                    name.clone(),
                    sigmoid(logits[q.start + i] as f64 / set_temperature),
                )
            })
            .collect::<IndexMap<_, _>>();
        let t = match q.threshold {
            Some(v) => v,
            None => threshold(cal, &format!("set:{}", q.id), "set:*")?,
        };
        response.sets.insert(
            q.id.clone(),
            ExtractedSet {
                selected: p
                    .iter()
                    .filter(|(_, v)| **v > t)
                    .map(|(k, _)| k.clone())
                    .collect(),
                probabilities: p,
            },
        );
        response.thresholds.insert(q.id.clone(), t);
        response.over.insert(q.id.clone(), "state".into());
        response.threshold_sources.insert(
            q.id.clone(),
            if q.threshold.is_some() {
                "request"
            } else {
                "author calibration"
            }
            .into(),
        );
    }
    if let Some(q) = &row.span {
        let (shape, logits) = result["span_logits"].try_extract_tensor::<f32>()?;
        if shape.to_vec() != vec![(row.ui.len() / 2).max(1) as i64, q.names.len() as i64]
            || logits.iter().any(|v| !v.is_finite())
        {
            bail!("Vela returned invalid extraction span logits")
        }
        let temperature = cal["temperature"]["span"]
            .as_f64()
            .context("missing Vela Span temperature")?;
        let probabilities = logits
            .chunks(q.names.len())
            .take(q.offsets.len())
            .map(|row| {
                row.iter()
                    .map(|v| sigmoid(*v as f64 / temperature) as f32)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let (mut t, mut source) = span_threshold(cal, q)?;
        if q.threshold.is_none() && pii(cal, q) && !q.offsets.is_empty() {
            let gate = &cal["pii_sparse_gate"];
            let sparse = gate["t_sparse"]
                .as_f64()
                .context("missing sparse PII threshold")?;
            let k = gate["K"].as_i64().context("missing sparse PII count")?;
            if k >= 0
                && t < sparse
                && text_spans::decode(
                    &probabilities,
                    &q.offsets,
                    &q.names,
                    &request.state,
                    gate["probe_threshold"].as_f64().unwrap_or(0.5),
                )?
                .len()
                    <= k as usize
            {
                t = sparse;
                source.push_str("+sparse");
            }
        }
        let spans = text_spans::decode(&probabilities, &q.offsets, &q.names, &request.state, t)?;
        response.spans.insert(q.id.clone(), spans);
        response.thresholds.insert(q.id.clone(), t);
        response.over.insert(q.id.clone(), "state".into());
        response.threshold_sources.insert(q.id.clone(), source);
    }
    response.usage.input_tokens += row.ids.len();
    Ok(())
}
impl Vela {
    pub(super) fn extract_inner(&self, request: &ExtractRequest) -> Result<ExtractResponse> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(Fault::ServiceDegraded, error));
        }
        let started = Instant::now();
        let rows = prepare(&self.contract, request, started)?;
        let mut session = self
            .session
            .try_lock_for(Duration::from_secs(1))
            .ok_or_else(|| {
                RuntimeUnavailable::error(Fault::RequestBusy, "Vela session is busy; retry")
            })?;
        let result = crate::models::onnx::with_deadline(remaining(started)?, |options| {
            let mut response = ExtractResponse {
                model: cache::VELA_CPU_ID.into(),
                spans: IndexMap::new(),
                sets: IndexMap::new(),
                thresholds: IndexMap::new(),
                threshold_sources: IndexMap::new(),
                over: IndexMap::new(),
                usage: Usage {
                    input_tokens: 0,
                    output_tokens: 0,
                },
            };
            for row in &rows {
                run_row(
                    &mut session,
                    row,
                    request,
                    &self.contract.calibration,
                    options,
                    &mut response,
                )?;
            }
            Ok(response)
        });
        match result {
            Ok(response) => Ok(response),
            Err(error) if error.is::<crate::models::onnx::DeadlineExceeded>() => {
                Err(RuntimeUnavailable::error(
                    Fault::RequestTimeout,
                    "Vela extraction exceeded its 30 second processing limit; reduce input",
                ))
            }
            Err(error) => {
                let message = format!("Vela extraction failed: {error:#}; restart with decfit up");
                *self.failure.lock() = Some(message.clone());
                Err(RuntimeUnavailable::error(Fault::ServiceDegraded, message))
            }
        }
    }
}
