//! A resumable, isolated task comparison. No user service or foreign cache is replaced.
use crate::{
    benchmark,
    cache::{self, ModelManifest},
    catalog,
    config::{AppConfig, Device},
    evaluation, hardware, operation, recommendation, safe_fs, task_input,
};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Args)]
pub struct Options {
    /// Existing schema-version-1 evaluation suite.
    #[arg(long,conflicts_with_all=["input","question"])]
    pub suite: Option<PathBuf>,
    /// UTF-8 CSV or JSONL rows with text/state and label.
    #[arg(long, requires = "question", conflicts_with = "suite")]
    pub input: Option<PathBuf>,
    /// One JSON question shared by every imported row.
    #[arg(long, requires = "input", conflicts_with = "suite")]
    pub question: Option<PathBuf>,
    /// Model binding IDs; omit to compare the two smallest admitted CPU bindings.
    #[arg(long,num_args=1..,value_delimiter=',')]
    pub models: Vec<String>,
    /// Dedicated comparison directory. Raw reports contain supplied private data.
    #[arg(long)]
    pub output_dir: PathBuf,
    /// Default language for imported rows. Does not claim model quality.
    #[arg(long, default_value = "en")]
    pub language: String,
    /// Continue the same owned job. Completed reports and actual file identities are rechecked.
    #[arg(long, conflicts_with = "cancel")]
    pub resume: bool,
    /// Request cancellation of this owned job. No process is killed by this command.
    #[arg(long,conflicts_with_all=["suite","input","question","models","resume","max_memory_mib","max_latency_ms"])]
    pub cancel: bool,
    /// Require matching repeated-workload scoped memory observations for shortlist admission.
    #[arg(long)]
    pub max_memory_mib: Option<u64>,
    /// Require matching repeated-workload latency observations for shortlist admission.
    #[arg(long)]
    pub max_latency_ms: Option<f64>,
    /// Print one shareable JSON summary; progress goes to stderr.
    #[arg(long)]
    pub json: bool,
}

const OWNER: &str = "DecFit task comparison";
const JOB_FILE: &str = "comparison-job.json";
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn digest(value: &Value) -> String {
    hash(&serde_json::to_vec(value).unwrap())
}
fn read_json(path: &Path) -> Result<Value> {
    plain_path(path)?;
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn plain_path(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        cache::reject_symlink(ancestor)?;
    }
    ensure!(
        !path
            .components()
            .any(|p| matches!(p, std::path::Component::ParentDir)),
        "comparison paths must not contain .."
    );
    Ok(())
}
fn write_json(path: &Path, value: &Value) -> Result<()> {
    plain_path(path)?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random)?;
    let tmp = path.with_file_name(format!(".compare-write-{}", hex::encode(random)));
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = (|| -> Result<()> {
        f.write_all(&serde_json::to_vec_pretty(value)?)?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
fn validate_job(job: &Value) -> Result<()> {
    ensure!(
        job["owner"] == OWNER && job["schema_version"] == 1,
        "directory is not an owned DecFit comparison"
    );
    ensure!(
        job["id"]
            .as_str()
            .is_some_and(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit())),
        "invalid comparison identity"
    );
    ensure!(
        job["models"].as_array().is_some_and(|v| !v.is_empty()),
        "comparison has no models"
    );
    let mut ids = HashSet::new();
    for row in job["models"].as_array().unwrap() {
        let id = row["id"].as_str().context("invalid comparison model id")?;
        ensure!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                && ids.insert(id),
            "invalid or duplicate comparison model id"
        );
        ensure!(
            matches!(
                row["status"].as_str(),
                Some("pending" | "running" | "blocked" | "failed" | "cancelled" | "completed")
            ),
            "invalid comparison model status"
        );
        ensure!(
            matches!(
                row["device"].as_str(),
                Some("cpu" | "metal" | "cuda" | "vulkan")
            ),
            "invalid comparison device"
        );
    }
    Ok(())
}
fn cancel_path(root: &Path, job: &Value) -> PathBuf {
    root.join(format!(".cancel-{}", job["id"].as_str().unwrap()))
}
async fn cancelled(path: &Path) {
    loop {
        if path.is_file() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn requested_types(scope: &evaluation::SuiteScope) -> Vec<recommendation::DecisionType> {
    use recommendation::DecisionType::*;
    [
        (Choice, scope.counts.choice),
        (Noul, scope.counts.noul),
        (Score, scope.counts.score),
    ]
    .into_iter()
    .filter_map(|(k, n)| (n > 0).then_some(k))
    .collect()
}
fn eligible(
    row: &catalog::Candidate,
    scope: &evaluation::SuiteScope,
    device: Device,
) -> (bool, String) {
    let fit = recommendation::selection_fit_with_primitives(
        row,
        recommendation::Task::Decision,
        recommendation::Language::Any,
        &requested_types(scope),
    );
    if !fit.eligible {
        return (false, fit.reason.into());
    }
    if !row.devices.contains(&device.as_str()) {
        return (
            false,
            format!(
                "{} is not an admitted device for this binding on this OS",
                device.as_str()
            ),
        );
    }
    let supported = row.capabilities.language_scope;
    let missing: Vec<_> = scope
        .languages
        .keys()
        .filter(|lang| !supported.contains(&"multilingual") && !supported.contains(&lang.as_str()))
        .collect();
    if !missing.is_empty() {
        return (
            false,
            format!(
                "suite language scope is not established for this binding: {}",
                missing.into_iter().cloned().collect::<Vec<_>>().join(",")
            ),
        );
    }
    (true,"task, language and conservative host gates match; request tokens are checked after installation".into())
}

fn new_job(config: &AppConfig, options: &Options, root: &Path) -> Result<Value> {
    let constraints = crate::fit_plan::Constraints {
        max_memory_mib: options.max_memory_mib,
        max_latency_ms: options.max_latency_ms,
    };
    ensure!(
        constraints.max_memory_mib != Some(0)
            && constraints
                .max_latency_ms
                .is_none_or(|n| n.is_finite() && n > 0.0),
        "budget limits must be finite and greater than zero"
    );
    let prepared = task_input::prepare(
        options.suite.as_deref(),
        options.input.as_deref(),
        options.question.as_deref(),
        &options.language,
    )?;
    let hardware = hardware::detect(&config.cache_dir);
    let suite_value: Value = serde_json::from_slice(&prepared.bytes)?;
    let suite_scope = {
        let mut c = evaluation::Counts::default();
        let mut languages = indexmap::IndexMap::<String, evaluation::Counts>::new();
        for case in suite_value["cases"].as_array().context("suite cases")? {
            let lang = languages
                .entry(case["language"].as_str().context("suite language")?.into())
                .or_default();
            for value in case["expected"].as_object().context("expected")?.values() {
                match value["type"].as_str() {
                    Some("choice") => {
                        c.choice += 1;
                        lang.choice += 1
                    }
                    Some("noul") => {
                        c.noul += 1;
                        lang.noul += 1
                    }
                    Some("score") => {
                        c.score += 1;
                        lang.score += 1
                    }
                    _ => bail!("unknown expected type"),
                }
            }
        }
        evaluation::SuiteScope {
            id: suite_value["id"].as_str().context("suite id")?.into(),
            sha256: hash(&prepared.bytes),
            cases: suite_value["cases"].as_array().unwrap().len(),
            rejections: suite_value["rejections"]
                .as_array()
                .context("suite rejections")?
                .len(),
            counts: c,
            languages,
        }
    };
    let device = if config.device == Device::Auto {
        Device::Cpu
    } else {
        config.device
    };
    let mut candidates = catalog::candidates_for(&hardware, config.isolation);
    candidates.sort_by_key(|r| {
        (
            r.minimum_memory_gib.unwrap_or(u64::MAX),
            r.download_bytes.unwrap_or(u64::MAX),
        )
    });
    let mut selected = options.models.clone();
    if selected.is_empty() {
        selected = candidates
            .iter()
            .filter(|r| eligible(r, &suite_scope, device).0)
            .take(2)
            .map(|r| r.id.into())
            .collect();
    }
    ensure!(
        !selected.is_empty(),
        "no binding meets this suite's task, language, device and preliminary host gates"
    );
    let mut unique = HashSet::new();
    let mut models = Vec::new();
    for id in &selected {
        ensure!(unique.insert(id), "duplicate model `{id}`");
        let row = candidates
            .iter()
            .find(|r| r.id == id)
            .with_context(|| format!("unknown binding `{id}`"))?;
        let (admitted, reason) = eligible(row, &suite_scope, device);
        let manifest = if admitted {
            serde_json::to_value(ModelManifest::for_id(id)?)?
        } else {
            Value::Null
        };
        models.push(json!({"id":id,"family":row.family,"device":device.as_str(),"manifest_sha256":(!manifest.is_null()).then(||digest(&manifest)),"status":if admitted{"pending"}else{"blocked"},"admission_reason":reason,"report_sha256":null,"error":null}));
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random)?;
    // Never claim an existing directory, even when it happens to contain a matching file name.
    plain_path(root)?;
    safe_fs::create_new_private_dir(root)
        .context("use a new --output-dir, or --resume for its existing owned job")?;
    safe_fs::create_new_private_dir(&root.join("reports"))?;
    let suite_path = root.join("suite.json");
    fs::write(&suite_path, &prepared.bytes)?;
    evaluation::scope(&suite_path)?;
    let job = json!({"schema_version":1,"owner":OWNER,"id":hex::encode(random),"created_unix_secs":now(),"updated_unix_secs":now(),"status":"pending","binary_sha256":crate::application::executable_sha256()?,"hardware":benchmark::host_identity(&serde_json::to_value(hardware)?),"environment":crate::config::execution_environment(),"suite_sha256":hash(&prepared.bytes),"suite_scope":suite_scope,"input_provenance":prepared.provenance,"requested_device":device.as_str(),"isolation":config.isolation.as_str(),"constraints":constraints,"constraints_sha256":digest(&serde_json::to_value(&constraints)?),"models":models,"catalog":candidates.iter().map(|r|{let(a,reason)=eligible(r,&suite_scope,device);json!({"id":r.id,"family":r.family,"integration":r.integration,"eligible":a,"reason":reason})}).collect::<Vec<_>>(),"scope":"exact local supplied labels; independent per-case timing, not a repeated performance benchmark or general quality/calibration","user_service_policy":"separate owned cache and port; original service state is never read or changed for lifecycle control"});
    write_json(&root.join(JOB_FILE), &job)?;
    Ok(job)
}

fn resume_job(config: &AppConfig, options: &Options, root: &Path) -> Result<Value> {
    let mut job = read_json(&root.join(JOB_FILE))?;
    validate_job(&job)?;
    ensure!(
        job["binary_sha256"] == crate::application::executable_sha256()?,
        "comparison build changed; use a new output directory"
    );
    ensure!(
        job["isolation"] == config.isolation.as_str(),
        "comparison isolation mode changed; use the recorded mode or a new output directory"
    );
    ensure!(
        job["hardware"]
            == benchmark::host_identity(&serde_json::to_value(hardware::detect(
                &config.cache_dir
            ))?),
        "comparison host changed; use a new output directory"
    );
    ensure!(
        job["environment"] == crate::config::execution_environment(),
        "comparison CPU environment changed; use a new output directory"
    );
    let scope = evaluation::scope(&root.join("suite.json"))?;
    ensure!(
        job["suite_sha256"] == scope.sha256,
        "frozen comparison suite changed"
    );
    if options.suite.is_some() || options.input.is_some() {
        let supplied = task_input::prepare(
            options.suite.as_deref(),
            options.input.as_deref(),
            options.question.as_deref(),
            &options.language,
        )?;
        ensure!(
            hash(&supplied.bytes) == scope.sha256,
            "supplied task data differ from the frozen comparison"
        );
    }
    if !options.models.is_empty() {
        let ids: Vec<_> = job["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect();
        ensure!(ids == options.models, "resume model list/order differs");
    }
    ensure!(
        job["constraints_sha256"] == digest(&job["constraints"]),
        "frozen comparison budgets changed"
    );
    if options.max_memory_mib.is_some() || options.max_latency_ms.is_some() {
        ensure!(
            job["constraints"]
                == serde_json::to_value(crate::fit_plan::Constraints {
                    max_memory_mib: options.max_memory_mib,
                    max_latency_ms: options.max_latency_ms
                })?,
            "resume budgets differ; use the frozen budgets or a new output directory"
        );
    }
    let job_binary = job["binary_sha256"].clone();
    for row in job["models"].as_array_mut().unwrap() {
        if row["status"] == "blocked" {
            continue;
        }
        let id = row["id"].as_str().context("invalid model id")?.to_owned();
        let manifest = serde_json::to_value(ModelManifest::for_id(&id)?)?;
        ensure!(
            row["manifest_sha256"] == digest(&manifest),
            "model manifest changed; start a new comparison"
        );
        if row["status"] == "completed" {
            let path = root.join("reports").join(format!("{id}.json"));
            plain_path(&path)?;
            let bytes = fs::read(&path)?;
            ensure!(
                row["report_sha256"] == hash(&bytes),
                "completed report changed: {id}"
            );
            let (r, _) = parse_evaluation(
                &bytes,
                &scope.sha256,
                job_binary.as_str().context("binary identity")?,
                &id,
                row["device"].as_str().context("device identity")?,
            )?;
            ensure!(
                benchmark::execution_identity_current(&r["execution_identity"], &manifest),
                "completed report's actual model/runtime files or environment changed: {id}; use a new comparison"
            );
            row["result"] = report_summary(&r);
        } else {
            row["status"] = json!("pending");
            row["error"] = Value::Null;
        }
    }
    Ok(job)
}

async fn clone_fixed_assets(from: &Path, to: &Path, models: &[String]) -> Result<u64> {
    let mut cloned = 0;
    for id in models {
        let manifest = ModelManifest::for_id(id)?;
        let source = from.join("models").join(id).join(&manifest.revision);
        let target = to.join("models").join(id).join(&manifest.revision);
        for asset in &manifest.assets {
            let src = source.join(&asset.name);
            let dst = target.join(&asset.name);
            plain_path(&src)?;
            plain_path(&dst)?;
            // Each strict hash/copy is synchronous; cancellation is observed between assets.
            tokio::task::yield_now().await;
            if dst.exists() || !src.is_file() || cache::validate_asset(&src, asset).is_err() {
                continue;
            }
            safe_fs::create_private_dir_all(dst.parent().unwrap())?;
            // Links remain inside DecFit-owned caches and only reference verified fixed bytes.
            // The downloader uses replacement files, never in-place modification of a valid asset.
            if fs::hard_link(&src, &dst).is_err() {
                fs::copy(&src, &dst)?;
            }
            cache::validate_asset(&dst, asset)?;
            cloned += asset.size;
        }
        if target.is_dir() {
            write_json(
                &target.join("manifest.json"),
                &serde_json::to_value(manifest)?,
            )?;
        }
    }
    Ok(cloned)
}
fn clone_runtime_archives(config: &AppConfig, to: &Path, models: &[String]) -> Result<u64> {
    let mut paths = HashSet::new();
    for model in models {
        let mut selected = config.clone();
        selected.model = model.clone();
        let path = if cache::is_native_server(model) {
            Some(
                crate::runtime::native_server::NativeServerRuntimeManager::new(&selected)
                    .cached_archive()?,
            )
        } else if matches!(model.as_str(), cache::MODEL_ID | cache::TYPED_MODEL_ID) {
            Some(crate::runtime::RuntimeManager::new(&selected).cached_archive(selected.device)?)
        } else {
            None
        }; // A bundled ORT profile is used directly by the comparison service.
        if let Some(path) = path {
            paths.insert(path);
        }
    }
    let mut bytes = 0;
    for path in paths {
        plain_path(&path)?;
        if !path.is_file() {
            continue;
        }
        let dst = to.join(path.strip_prefix(&config.cache_dir)?);
        plain_path(&dst)?;
        if dst.exists() {
            continue;
        }
        safe_fs::create_private_dir_all(dst.parent().unwrap())?;
        // The runtime manager still verifies the fixed archive before extraction.
        bytes += fs::copy(&path, &dst)?;
    }
    Ok(bytes)
}

// Resolve existing ancestors too: a case alias or a parent symlink must not merge caches.
fn resolved_path(path: &Path) -> Result<PathBuf> {
    let absolute = crate::config::absolute_cache_dir(path.to_owned())?;
    let mut existing = absolute.as_path();
    let mut suffix = Vec::new();
    while !existing.exists() {
        suffix.push(
            existing
                .file_name()
                .context("path has no existing ancestor")?
                .to_owned(),
        );
        existing = existing.parent().context("path has no parent")?;
    }
    let mut resolved = fs::canonicalize(existing)?;
    for name in suffix.into_iter().rev() {
        resolved.push(name);
    }
    #[cfg(any(windows, target_os = "macos"))]
    let resolved = PathBuf::from(resolved.to_string_lossy().to_lowercase());
    Ok(resolved)
}
fn separate_cache(primary: &Path, root: &Path) -> Result<()> {
    let primary = resolved_path(primary)?;
    let root = resolved_path(root)?;
    let isolated = root.join("cache");
    ensure!(
        root != primary && !isolated.starts_with(&primary) && !primary.starts_with(&isolated),
        "comparison cache must be separate from the configured cache, including path aliases and parent directories"
    );
    Ok(())
}

async fn cleanup(config: &AppConfig) -> Result<()> {
    let path = config.cache_dir.join("server.json");
    let Some(state) = crate::application::read_server(&path)? else {
        return Ok(());
    };
    let _lock = operation::OperationLock::acquire(&config.cache_dir)?;
    operation::begin_stderr(&config.cache_dir, &config.model)?;
    let mut result = crate::application::stop(config);
    // stop removes an inactive stale record and reports that condition to the
    // ordinary CLI. In an owned job this is already the required clean state.
    if result.is_err()
        && !path.exists()
        && crate::application::ensure_record_inactive(&state).is_ok()
    {
        result = Ok(());
    }
    operation::finish(&result);
    result
}
struct ModelResult {
    report: Value,
    report_sha256: String,
    input_preservation: Value,
}
fn parse_evaluation(
    bytes: &[u8],
    suite_sha: &str,
    binary_sha: &str,
    model: &str,
    device: &str,
) -> Result<(Value, String)> {
    let report: Value = serde_json::from_slice(bytes)?;
    ensure!(
        report["schema_version"] == evaluation::REPORT_SCHEMA_VERSION
            && report["suite_sha256"] == suite_sha
            && report["binary_sha256"] == binary_sha
            && report["model_manifest"]["id"] == model
            && report["health"]["runtime"]["backend"] == device
            && report["summary"]["contract_failures"] == 0
            && report.get("identity_error").is_some_and(Value::is_null),
        "evaluation report provenance differs from the frozen comparison"
    );
    Ok((report, hash(bytes)))
}
async fn model_run(
    config: &AppConfig,
    suite: &Path,
    report: &Path,
    expected_suite: &str,
    expected_binary: &str,
) -> Result<ModelResult> {
    let plan = crate::fit_plan::plan(config, None, &crate::fit_plan::Constraints::default())?;
    ensure!(
        plan["eligible_for_deployment"] == true,
        "current deployment plan rejects this binding: {}",
        plan["reason"]
    );
    ensure!(
        plan["capacity_review"]["automatic_selection_allowed"] == true,
        "current available memory needs review before automatic comparison: {}",
        plan["capacity_review"]["reason"]
    );
    {
        let _lock = operation::OperationLock::acquire(&config.cache_dir)?;
        operation::begin_stderr(&config.cache_dir, &config.model)?;
        let result = crate::application::up(config).await;
        operation::finish(&result);
        result?;
    }
    let phase_path = config.cache_dir.join("comparison-phase.json");
    write_json(
        &phase_path,
        &json!({"phase":"input_preflight","model":config.model,"boundary":"cancellation after the active synchronous strict check finishes; no inference worker is loaded by this check"}),
    )?;
    plain_path(suite)?;
    let suite_bytes = fs::read(suite)?;
    ensure!(
        hash(&suite_bytes) == expected_suite,
        "frozen comparison suite changed before input checks"
    );
    let suite_json: Value = serde_json::from_slice(&suite_bytes)?;
    let mut checked = 0;
    let mut unique_requests = HashSet::new();
    for case in suite_json["cases"].as_array().context("suite cases")? {
        // Share only exact-request tokenizer checks. Every case still performs HTTP inference.
        if unique_requests.insert(digest(&case["request"])) {
            let integrity = benchmark::input_integrity(config, &config.model, &case["request"])?;
            ensure!(
                integrity["status"] == "verified_no_truncation",
                "input preservation is not verified for case {}: {}",
                case["id"],
                integrity
            );
        }
        checked += 1;
        // Strict planning is synchronous and loads no inference worker. Yield at
        // each case boundary so the outer cancellation branch can drop this future.
        tokio::task::yield_now().await;
    }
    write_json(
        &phase_path,
        &json!({"phase":"task_eval","model":config.model}),
    )?;
    evaluation::run_frozen(config, suite, report, expected_suite).await?;
    plain_path(report)?;
    let report_bytes = fs::read(report)?;
    let (value, report_sha256) = parse_evaluation(
        &report_bytes,
        expected_suite,
        expected_binary,
        &config.model,
        config.device.as_str(),
    )?;
    ensure!(
        hash(&fs::read(suite)?) == expected_suite,
        "frozen comparison suite changed after evaluation"
    );
    Ok(ModelResult {
        report: value,
        report_sha256,
        input_preservation: json!({"input_preservation":"verified_no_truncation","checked_cases":checked,"unique_requests":unique_requests.len(),"deployment_plan":{"eligible_for_deployment":plan["eligible_for_deployment"],"capacity_review_status":plan["capacity_review"]["status"],"disk_fit":plan["disk"]["fits_known_upper_bound"],"quality":"unknown"}}),
    })
}

fn report_summary(report: &Value) -> Value {
    let times: Vec<_> = report["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["elapsed_ms"].as_f64())
        .collect();
    let timing = if times.is_empty() {
        Value::Null
    } else {
        let (p50, p95) = benchmark::quantiles(&times);
        json!({"cases":times.len(),"observed_case_http_p50_ms":p50,"observed_case_http_p95_ms":p95,"boundary":report["boundary"],"scope":"one request per different labeled case; not a stable repeated-workload latency benchmark"})
    };
    json!({"metrics":report["summary"]["metrics"],"metrics_by_language":crate::task_feedback::shareable_languages(&report["summary"]["metrics_by_language"]),"cases":report["summary"]["cases"],"contract_failures":report["summary"]["contract_failures"],"timing":timing,"model_assets_sha256":report["execution_identity"]["model_assets_sha256"],"runtime_assets_sha256":report["execution_identity"]["runtime_assets_sha256"],"precision":report["execution_identity"]["precision"],"calibration":"unknown","general_quality":"unknown","feedback":crate::task_feedback::shareable(&report["feedback"])})
}
fn pareto(rows: &[Value]) -> Vec<String> {
    let losses = |row: &Value| -> Option<Vec<f64>> {
        let m = &row["result"]["metrics"];
        let mut values = Vec::new();
        for (kind, accuracy, brier) in [
            ("choice", "accuracy", "multiclass_brier"),
            ("noul", "accuracy_at_0_5", "binary_brier"),
        ] {
            if m[kind]["count"].as_u64().unwrap_or(0) > 0 {
                values.push(1.0 - m[kind][accuracy].as_f64()?);
                values.push(m[kind][brier].as_f64()?);
            }
        }
        if m["score"]["count"].as_u64().unwrap_or(0) > 0 {
            values.push(m["score"]["normalized_mae"].as_f64()?);
        }
        (!values.is_empty() && values.iter().all(|v| v.is_finite())).then_some(values)
    };
    let measured: Vec<_> = rows
        .iter()
        .filter(|r| r["status"] == "completed")
        .filter(|r| {
            r["constraints"].is_null()
                || matches!(
                    r["constraints"]["status"].as_str(),
                    Some("not_requested" | "observed_pass")
                )
        })
        .filter_map(|r| losses(r).map(|l| (r["id"].as_str().unwrap().to_owned(), l)))
        .collect();
    measured
        .iter()
        .filter(|(a, la)| {
            !measured.iter().any(|(b, lb)| {
                a != b
                    && la.len() == lb.len()
                    && lb.iter().zip(la).all(|(x, y)| x <= y)
                    && lb.iter().zip(la).any(|(x, y)| x < y)
            })
        })
        .map(|(id, _)| id.clone())
        .collect()
}
fn summary(job: &Value) -> Value {
    let rows = job["models"].as_array().unwrap();
    let shortlist = pareto(rows);
    let measured = rows.iter().filter(|r| r["status"] == "completed").count();
    let comparable = rows
        .iter()
        .filter(|r| {
            r["status"] == "completed"
                && (r["constraints"].is_null()
                    || matches!(
                        r["constraints"]["status"].as_str(),
                        Some("not_requested" | "observed_pass")
                    ))
        })
        .count();
    let cleanup = if rows
        .iter()
        .any(|r| r["service_cleanup"] == "cleanup_failed")
    {
        "cleanup_failed"
    } else if rows
        .iter()
        .filter(|r| r["status"] == "completed")
        .all(|r| r["service_cleanup"] == "stopped")
    {
        "stopped"
    } else {
        "unknown"
    };
    json!({"schema_version":1,"status":job["status"],"isolation":job["isolation"],"cancel_phase":job.get("cancel_phase"),"constraints":job["constraints"],"suite_sha256":job["suite_sha256"],"suite_scope":{"cases":job["suite_scope"]["cases"],"rejections":job["suite_scope"]["rejections"],"counts":job["suite_scope"]["counts"],"languages":crate::task_feedback::shareable_languages(&job["suite_scope"]["languages"])},"binary_sha256":job["binary_sha256"],"hardware":{"os":job["hardware"]["os"],"arch":job["hardware"]["arch"],"os_version":job["hardware"]["os_version"],"chip":job["hardware"]["chip"],"memory_gib":job["hardware"]["memory_gib"]},"models":rows.iter().map(|r|json!({"id":r["id"],"family":r["family"],"device":r["device"],"status":r["status"],"manifest_sha256":r["manifest_sha256"],"report_sha256":r["report_sha256"],"error_code":r["error"].get("code"),"result":r.get("result"),"input_preservation":r.get("input_preservation"),"constraints":r.get("constraints")})).collect::<Vec<_>>(),"measured_models":measured,"constraint_eligible_models":comparable,"shortlist":shortlist,"recommended":if comparable>=2&&shortlist.len()==1{Some(shortlist[0].clone())}else{None},"method":"Pareto: Choice/Noul error and Brier, Score normalized MAE; no weighted aggregate","scope":job["scope"],"services":{"comparison":cleanup,"original_cache_lifecycle":"not changed by comparison"},"catalog":job["catalog"].as_array().map(|rows|rows.iter().map(|r|json!({"id":r["id"],"integration":r["integration"],"eligible":r["eligible"]})).collect::<Vec<_>>()),"general_quality":"unknown","calibration":"unknown","raw_inputs_included":false})
}

pub async fn run(config: &AppConfig, options: Options) -> Result<()> {
    let json = options.json;
    let mut emitted = false;
    let result = run_inner(config, options, &mut emitted).await;
    if json && !emitted {
        println!(
            "{}",
            json!({"status":"failed","error_code":"comparison_request_failed","scope":"no shareable result; diagnostic details are on stderr"})
        );
    }
    result
}
async fn run_inner(config: &AppConfig, options: Options, emitted: &mut bool) -> Result<()> {
    let root = crate::config::absolute_cache_dir(options.output_dir.clone())?;
    plain_path(&root)?;
    if options.cancel {
        let job = read_json(&root.join(JOB_FILE))?;
        validate_job(&job)?;
        if !matches!(
            job["status"].as_str(),
            Some("completed" | "completed_with_failures")
        ) {
            write_json(
                &cancel_path(&root, &job),
                &json!({"requested_unix_secs":now()}),
            )?;
        }
        let result = json!({"status":"cancellation_requested","scope":"owned comparison only"});
        if options.json {
            println!("{result}");
            *emitted = true;
        } else {
            println!("Cancellation requested for this comparison only.");
        }
        return Ok(());
    }
    separate_cache(&config.cache_dir, &root)?;
    // Claim new directories first, but read a resumed job only while its lock is held.
    let fresh = if options.resume {
        None
    } else {
        Some(new_job(config, &options, &root)?)
    };
    let _job_lock = operation::OperationLock::acquire(&root)?;
    let mut job = match fresh {
        Some(job) => job,
        None => resume_job(config, &options, &root)?,
    };
    validate_job(&job)?;
    let cancel = cancel_path(&root, &job);
    plain_path(&cancel)?;
    if cancel.exists() {
        fs::remove_file(&cancel)?;
    }
    let isolated = root.join("cache");
    plain_path(&isolated)?;
    safe_fs::create_private_dir_all(&isolated)?;
    let mut child = config.clone();
    child.cache_dir = isolated;
    child.port = std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port();
    let models: Vec<_> = job["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["status"] != "blocked")
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    job["phase"] = json!("asset_seed");
    write_json(&root.join(JOB_FILE), &job)?;
    let mut was_cancelled = false;
    let seeded = tokio::select! {
           result=async {    if let Ok(_source_lock) = operation::OperationLock::acquire(&config.cache_dir) {
           clone_fixed_assets(&config.cache_dir, &child.cache_dir, &models).await?;
           clone_runtime_archives(config, &child.cache_dir, &models)?;
       }
    Ok::<(),anyhow::Error>(()) }=>result,
           _=tokio::signal::ctrl_c()=>{was_cancelled=true;Ok(())},
           _=cancelled(&cancel)=>{was_cancelled=true;Ok(())},
           _=operation::wait_for_cancel(&config.cache_dir)=>{was_cancelled=true;Ok(())},
       };
    // A prior interrupted run can own a service in this private cache. Never inspect the main cache's server.json.
    cleanup(&child).await?;
    seeded?;
    if was_cancelled {
        job["cancel_phase"] = json!("asset_seed");
    }
    job["status"] = json!("running");
    job["phase"] = json!("model_execution");
    write_json(&root.join(JOB_FILE), &job)?;
    let count = job["models"].as_array().unwrap().len();
    let expected_suite = job["suite_sha256"]
        .as_str()
        .context("frozen suite identity")?
        .to_owned();
    let expected_binary = job["binary_sha256"]
        .as_str()
        .context("frozen binary identity")?
        .to_owned();
    for index in 0..count {
        if was_cancelled {
            break;
        }
        let row = &job["models"][index];
        if row["status"] == "blocked" || row["status"] == "completed" {
            continue;
        }
        child.model = row["id"].as_str().unwrap().into();
        child.device = match row["device"].as_str() {
            Some("cpu") => Device::Cpu,
            Some("cuda") => Device::Cuda,
            Some("metal") => Device::Metal,
            Some("vulkan") => Device::Vulkan,
            _ => bail!("invalid comparison device"),
        };
        eprintln!("Comparing {} ({}/{count})", child.model, index + 1);
        job["models"][index]["status"] = json!("running");
        write_json(&root.join(JOB_FILE), &job)?;
        let report = root.join("reports").join(format!("{}.json", child.model));
        let started = Instant::now();
        let suite_path = root.join("suite.json");
        let result = tokio::select! {r=model_run(&child,&suite_path,&report,&expected_suite,&expected_binary)=>r,_=tokio::signal::ctrl_c()=>{was_cancelled=true;Err(anyhow::anyhow!("comparison cancelled"))},_=cancelled(&cancel)=>{was_cancelled=true;Err(anyhow::anyhow!("comparison cancelled"))},_=operation::wait_for_cancel(&config.cache_dir)=>{was_cancelled=true;Err(anyhow::anyhow!("comparison cancelled"))}};
        if was_cancelled {
            let phase = read_json(&child.cache_dir.join("comparison-phase.json")).ok();
            job["cancel_phase"] = phase
                .filter(|p| p["model"] == child.model)
                .map(|p| p["phase"].clone())
                .unwrap_or(json!("deployment"));
            operation::finish(&Err(crate::diagnostics::error(
                crate::diagnostics::Fault::Cancelled,
                "comparison cancelled",
            )));
        }
        let stopped = cleanup(&child).await;
        job["models"][index]["service_cleanup"] = json!(if stopped.is_ok() {
            "stopped"
        } else {
            "cleanup_failed"
        });
        job["models"][index]["elapsed_seconds"] = json!(started.elapsed().as_secs_f64());
        match (result, stopped) {
            (Ok(completed), Ok(())) => {
                let value = completed.report;
                job["models"][index]["status"] = json!("completed");
                job["models"][index]["report_sha256"] = json!(completed.report_sha256);
                job["models"][index]["result"] = report_summary(&value);
                job["models"][index]["input_preservation"] = completed.input_preservation;
                // Store only current descriptive evidence in the normal managed cache.
                if let Ok(_source_lock) = operation::OperationLock::acquire(&config.cache_dir) {
                    clone_fixed_assets(&child.cache_dir, &config.cache_dir, &[child.model.clone()])
                        .await?;
                    clone_runtime_archives(&child, &config.cache_dir, &[child.model.clone()])?;
                    crate::task_evidence::record(config, &value)?;
                }
            }
            (result, cleanup_result) => {
                let message = match (result.err(), cleanup_result.err()) {
                    (Some(e), None) => format!("{e:#}"),
                    (None, Some(e)) => format!("cleanup failed: {e:#}"),
                    (Some(e), Some(c)) => format!("{e:#}; cleanup failed: {c:#}"),
                    (None, None) => unreachable!(),
                };
                job["models"][index]["status"] =
                    json!(if was_cancelled { "cancelled" } else { "failed" });
                job["models"][index]["error"] = json!({"code":if was_cancelled{"cancelled"}else{"comparison_model_failed"},"message":message});
            }
        }
        job["updated_unix_secs"] = json!(now());
        write_json(&root.join(JOB_FILE), &job)?;
        if was_cancelled {
            break;
        }
    }
    let budgets: crate::fit_plan::Constraints =
        serde_json::from_value(job["constraints"].clone()).unwrap_or_default();
    let requests = read_json(&root.join("suite.json"))?["cases"]
        .as_array()
        .context("suite cases")?
        .iter()
        .map(|case| case["request"].clone())
        .collect::<Vec<_>>();
    for row in job["models"].as_array_mut().unwrap() {
        if row["status"] != "completed" {
            continue;
        }
        let mut source = config.clone();
        source.model = row["id"].as_str().unwrap().into();
        source.device = match row["device"].as_str() {
            Some("cpu") => Device::Cpu,
            Some("cuda") => Device::Cuda,
            Some("metal") => Device::Metal,
            Some("vulkan") => Device::Vulkan,
            _ => bail!("invalid device"),
        };
        let detail = crate::fit_plan::constraints_for_requests(&source, &requests, &budgets)?;
        row["constraints"] = json!({"status":detail["status"],"reason":detail["reason"],"checked_cases":detail["cases"].as_array().map(Vec::len).unwrap_or(0),"shortlist_eligible":matches!(detail["status"].as_str(),Some("not_requested"|"observed_pass")),"scope":"all exact requests need current matching repeated-workload observations when a budget is requested; eval per-case times are not substituted"});
        row["constraint_checks"] = detail;
    }
    let failed = job["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["status"] != "completed");
    job["status"] = json!(if was_cancelled {
        "cancelled"
    } else if failed {
        "completed_with_failures"
    } else {
        "completed"
    });
    job["updated_unix_secs"] = json!(now());
    write_json(&root.join(JOB_FILE), &job)?;
    let result = summary(&job);
    write_json(&root.join("summary.json"), &result)?;
    if options.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        *emitted = true;
    } else {
        println!("Comparison: {}", job["status"].as_str().unwrap());
        for r in result["models"].as_array().unwrap() {
            println!(
                "{}: {}",
                r["id"].as_str().unwrap(),
                r["status"].as_str().unwrap()
            );
        }
        println!("Shortlist: {}", result["shortlist"]);
        println!(
            "Saved {} (shareable) and reports/ (private inputs and answers).",
            root.join("summary.json").display()
        );
    }
    if was_cancelled {
        bail!("comparison cancelled; resume the same output directory to continue");
    }
    if failed {
        bail!("some selected bindings failed or were blocked; inspect comparison-job.json");
    }
    Ok(())
}
