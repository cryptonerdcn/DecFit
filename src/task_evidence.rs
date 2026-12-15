//! Host-bound, exact-suite evidence. No general model quality scores are inferred.
use crate::{
    cache::{self, ModelManifest},
    catalog::{Candidate, Profile},
    config::{AppConfig, Device},
    evaluation::{Counts, SuiteScope},
    hardware::Hardware,
    recommendation::{self, Language, Selection, Task},
};
use anyhow::{Context, Result};
use serde_json::{Map, Value, json};
use std::{fs, path::PathBuf};

fn directory(config: &AppConfig, model: &str) -> Result<PathBuf> {
    ModelManifest::for_id(model)?;
    let root = config.cache_dir.join("evaluations");
    cache::reject_symlink(&root)?;
    let directory = root.join(model);
    cache::reject_symlink(&directory)?;
    Ok(directory)
}
fn path(config: &AppConfig, model: &str, suite: &str, device: &str) -> Result<PathBuf> {
    anyhow::ensure!(
        suite.len() == 64 && suite.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid suite identity"
    );
    anyhow::ensure!(
        ["cpu", "metal", "cuda", "vulkan"].contains(&device),
        "invalid evaluation device"
    );
    Ok(directory(config, model)?.join(format!("{suite}-{device}.json")))
}

/// Cache only provenance and descriptive metrics. Raw user inputs stay in the requested report.
pub fn record(config: &AppConfig, report: &Value) -> Result<()> {
    anyhow::ensure!(
        report["schema_version"] == crate::evaluation::REPORT_SCHEMA_VERSION,
        "unsupported evaluation report schema"
    );
    let model = report["model_manifest"]["id"]
        .as_str()
        .context("evaluation model identity")?;
    let suite = report["suite_sha256"]
        .as_str()
        .context("evaluation suite identity")?;
    let device = report["health"]["runtime"]["backend"]
        .as_str()
        .context("evaluation device")?;
    let path = path(config, model, suite, device)?;
    cache::reject_symlink(&path)?;
    if report["summary"]["contract_failures"].as_u64() != Some(0)
        || !report["identity_error"].is_null()
        || !crate::benchmark::identity_consistent(
            &report["execution_identity"],
            &report["model_manifest"],
        )
    {
        if path.exists() {
            fs::remove_file(path)?;
        }
        return Ok(());
    }
    let mut value = Map::new();
    for key in [
        "suite_id",
        "suite_sha256",
        "split",
        "binary_sha256",
        "model_manifest",
        "hardware",
        "health",
        "created_unix_secs",
        "boundary",
        "summary",
        "evidence_scope",
        "execution_identity",
        "identity_error",
    ] {
        value.insert(key.into(), report[key].clone());
    }
    value.insert("schema_version".into(), json!(1));
    value.insert(
        "source_report_schema_version".into(),
        report["schema_version"].clone(),
    );
    crate::safe_fs::create_private_dir_all(path.parent().context("task evidence has no parent")?)?;
    crate::application::write_json(&path, &Value::Object(value))
}

pub fn remove(config: &AppConfig) -> Result<()> {
    cache::remove_owned_dir(&directory(config, &config.model)?)
}

fn metrics_valid(metrics: &Value, counts: &Counts) -> bool {
    for (kind, n, score, maximum) in [
        ("choice", counts.choice, "multiclass_brier", 2.0),
        ("noul", counts.noul, "binary_brier", 1.0),
        ("score", counts.score, "normalized_mae", 1.0),
    ] {
        let value = &metrics[kind];
        if value["count"].as_u64() != Some(n as u64) {
            return false;
        }
        if n == 0 {
            if !value[score].is_null() {
                return false;
            }
            if kind != "score" {
                let (correct, accuracy) = if kind == "choice" {
                    ("correct", "accuracy")
                } else {
                    ("correct_at_0_5", "accuracy_at_0_5")
                };
                if value[correct].as_u64() != Some(0) || !value[accuracy].is_null() {
                    return false;
                }
            }
            continue;
        }
        if !value[score]
            .as_f64()
            .is_some_and(|x| x.is_finite() && (0.0..=maximum).contains(&x))
        {
            return false;
        }
        if kind != "score" {
            let (correct, accuracy) = if kind == "choice" {
                ("correct", "accuracy")
            } else {
                ("correct_at_0_5", "accuracy_at_0_5")
            };
            let Some(correct) = value[correct].as_u64().filter(|c| *c <= n as u64) else {
                return false;
            };
            if !value[accuracy]
                .as_f64()
                .is_some_and(|x| x.is_finite() && (x - correct as f64 / n as f64).abs() < 1e-12)
            {
                return false;
            }
        }
    }
    true
}

fn valid(
    value: &Value,
    scope: &SuiteScope,
    manifest: &Value,
    binary: &str,
    hardware: &Hardware,
    device: Device,
) -> bool {
    value["schema_version"] == 1
        && value["source_report_schema_version"] == crate::evaluation::REPORT_SCHEMA_VERSION
        && value["identity_error"].is_null()
        && crate::benchmark::identity_consistent(&value["execution_identity"], manifest)
        && (value["execution_identity"]["execution_settings"]["environment"].is_null()
            || value["execution_identity"]["execution_settings"]["environment"]
                == crate::config::execution_environment())
        && value["suite_id"].as_str() == Some(&scope.id)
        && value["suite_sha256"].as_str() == Some(&scope.sha256)
        && value["binary_sha256"].as_str() == Some(binary)
        && &value["model_manifest"] == manifest
        && value["health"]["model_id"] == manifest["id"]
        && value["health"]["status"] == "ok"
        && value["health"]["runtime"]["compatible"] == true
        && value["health"]["runtime"]["backend"].as_str() == Some(device.as_str())
        && recommendation::same_host(&value["hardware"], hardware)
        && value["summary"]["contract_failures"].as_u64() == Some(0)
        && value["summary"]["cases"].as_u64() == Some(scope.cases as u64)
        && value["summary"]["rejections"].as_u64() == Some(scope.rejections as u64)
        && metrics_valid(&value["summary"]["metrics"], &scope.counts)
        && value["summary"]["metrics_by_language"]
            .as_object()
            .is_some_and(|by_language| {
                by_language.len() == scope.languages.len()
                    && scope.languages.iter().all(|(language, counts)| {
                        by_language
                            .get(language)
                            .is_some_and(|m| metrics_valid(m, counts))
                    })
            })
}

pub fn load(
    config: &AppConfig,
    hardware: &Hardware,
    list: &[Candidate],
    scope: &SuiteScope,
) -> Result<Map<String, Value>> {
    let binary = crate::application::executable_sha256()?;
    let mut records = Map::new();
    for candidate in list
        .iter()
        .filter(|c| c.compatible && c.capabilities.endpoint == "/v1/systemone")
    {
        let manifest = serde_json::to_value(ModelManifest::for_id(candidate.id)?)?;
        let device = recommendation::preferred_device(candidate.id, config.device);
        let path = path(config, candidate.id, &scope.sha256, device.as_str())?;
        cache::reject_symlink(&path)?;
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if valid(&value, scope, &manifest, &binary, hardware, device) {
            records.insert(candidate.id.into(), value);
        }
    }
    Ok(records)
}

fn metrics<'a>(
    record: &'a Value,
    scope: &SuiteScope,
    language: Language,
) -> Option<(&'a Value, Counts)> {
    match language {
        Language::Any => Some((&record["summary"]["metrics"], scope.counts.clone())),
        Language::Multilingual => (scope.languages.len() > 1)
            .then(|| (&record["summary"]["metrics"], scope.counts.clone())),
        _ => scope.languages.get(language.label()).map(|counts| {
            (
                &record["summary"]["metrics_by_language"][language.label()],
                counts.clone(),
            )
        }),
    }
}

fn losses(record: &Value, scope: &SuiteScope, language: Language) -> Option<Vec<f64>> {
    if language == Language::Multilingual {
        if scope.languages.len() < 2 {
            return None;
        }
        let mut values = Vec::new();
        for (language, counts) in &scope.languages {
            values.extend(metric_losses(
                &record["summary"]["metrics_by_language"][language],
                counts,
            )?);
        }
        return Some(values);
    }
    let (metrics, counts) = metrics(record, scope, language)?;
    metric_losses(metrics, &counts)
}
fn metric_losses(metrics: &Value, counts: &Counts) -> Option<Vec<f64>> {
    let mut values = Vec::new();
    if counts.choice > 0 {
        values.extend([
            1.0 - metrics["choice"]["accuracy"].as_f64()?,
            metrics["choice"]["multiclass_brier"].as_f64()?,
        ]);
    }
    if counts.noul > 0 {
        values.extend([
            1.0 - metrics["noul"]["accuracy_at_0_5"].as_f64()?,
            metrics["noul"]["binary_brier"].as_f64()?,
        ]);
    }
    if counts.score > 0 {
        values.push(metrics["score"]["normalized_mae"].as_f64()?);
    }
    (!values.is_empty()).then_some(values)
}
pub fn describe(record: &Value, scope: &SuiteScope, language: Language) -> Option<String> {
    let (metrics, counts) = metrics(record, scope, language)?;
    let mut parts = Vec::new();
    if counts.choice > 0 {
        parts.push(format!(
            "choice {}/{}; Brier {:.4}",
            metrics["choice"]["correct"],
            counts.choice,
            metrics["choice"]["multiclass_brier"].as_f64()?
        ));
    }
    if counts.noul > 0 {
        parts.push(format!(
            "noul {}/{}; Brier {:.4}",
            metrics["noul"]["correct_at_0_5"],
            counts.noul,
            metrics["noul"]["binary_brier"].as_f64()?
        ));
    }
    if counts.score > 0 {
        parts.push(format!(
            "score n={} nMAE {:.4}",
            counts.score,
            metrics["score"]["normalized_mae"].as_f64()?
        ));
    }
    Some(format!(
        "{} / {}: {}; supplied labels only",
        scope.id,
        language.label(),
        parts.join(" | ")
    ))
}
fn dominates(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| a <= b)
        && a.iter().zip(b).any(|(a, b)| a < b)
}

pub fn apply(
    selection: &mut Selection,
    list: &mut [Candidate],
    profile: Profile,
    task: Task,
    language: Language,
    requested: Device,
    scope: &SuiteScope,
    records: &Map<String, Value>,
) {
    if !matches!(profile, Profile::Quality) {
        return;
    }
    selection.recommended = None;
    selection.recommended_device = None;
    if task != Task::Decision {
        selection.status =
            "this labeled suite compares typed decisions only; no specialist quality winner";
        return;
    }
    let measured: Vec<_> = list
        .iter()
        .filter(|c| c.selection.as_ref().is_some_and(|s| s.eligible))
        .filter_map(|c| {
            records
                .get(c.id)
                .and_then(|r| losses(r, scope, language))
                .map(|v| (c.id, v))
        })
        .collect();
    selection.unmeasured_eligible = list
        .iter()
        .filter(|c| {
            c.selection.as_ref().is_some_and(|s| s.eligible)
                && !measured.iter().any(|(id, _)| *id == c.id)
        })
        .map(|c| c.id)
        .collect();
    let shortlist: Vec<_> = measured
        .iter()
        .filter(|(_, values)| !measured.iter().any(|(_, other)| dominates(other, values)))
        .map(|(id, _)| *id)
        .collect();
    selection.comparison_scope = Some(
        json!({"kind":"exact_local_labeled_suite","suite":scope,"language":language,
        "models":measured.iter().map(|(id,_)|*id).collect::<Vec<_>>(),"shortlist":shortlist,"local_evaluations":records,
        "method":"Pareto comparison: choice/noul error and Brier, score normalized MAE; no weighted aggregate",
        "evidence_scope":"descriptive results for this supplied suite and host only; not general quality, held-out validation or calibration"}),
    );
    selection.status = if measured.len() < 2 {
        "need at least two current local evaluations of this exact suite; no task-suite quality winner"
    } else if shortlist.len() == 1 {
        selection.recommended = Some(shortlist[0]);
        selection.recommended_device =
            Some(recommendation::preferred_device(shortlist[0], requested).as_str());
        "this model dominates the other measured models on this exact task suite; general quality and calibration unknown"
    } else {
        "task-suite metrics have ties or tradeoffs; inspect the shortlist; no single quality winner"
    };
    if measured.len() >= 2 {
        list.sort_by_key(|c| {
            (
                !shortlist.contains(&c.id),
                selection.recommended != Some(c.id),
            )
        });
    }
}
