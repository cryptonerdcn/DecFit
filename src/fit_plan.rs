//! Read-only planning. No model is loaded, no worker is started, and no asset is downloaded.
use crate::{
    cache::{self, ModelManifest},
    config::{AppConfig, Device},
};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::UNIX_EPOCH,
};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Constraints {
    pub max_memory_mib: Option<u64>,
    pub max_latency_ms: Option<f64>,
}

// Avoid hashing multi-GB assets again for every case in one comparison. This
// assumes the same non-adversarial local cache as benchmark evidence. Deployment
// still performs its own validation; this is not an installation receipt.
type Verified = BTreeMap<(PathBuf, String), (u64, u128, bool)>;
fn verified_asset(path: &Path, asset: &cache::AssetSpec, boundary: &Path) -> bool {
    if !path
        .ancestors()
        .take_while(|p| p.starts_with(boundary))
        .all(|p| cache::reject_symlink(p).is_ok())
    {
        return false;
    }
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() != asset.size {
        return false;
    }
    let stamp = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|t| t.as_nanos());
    static CHECKED: OnceLock<Mutex<Verified>> = OnceLock::new();
    let key = (path.to_owned(), asset.sha256.clone());
    let store = CHECKED.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Some(stamp) = stamp
        && let Ok(cache) = store.lock()
        && let Some((size, time, valid)) = cache.get(&key)
        && *size == metadata.len()
        && *time == stamp
    {
        return *valid;
    }
    let valid = cache::validate_asset(path, asset).is_ok();
    if let Some(stamp) = stamp
        && let Ok(mut cache) = store.lock()
    {
        cache.insert(key, (metadata.len(), stamp, valid));
    }
    valid
}

fn asset_plan(config: &AppConfig, manifest: &ModelManifest) -> Value {
    let root = config
        .cache_dir
        .join("models")
        .join(&manifest.id)
        .join(&manifest.revision);
    let ancestors_safe = root
        .ancestors()
        .take_while(|p| p.starts_with(&config.cache_dir))
        .all(|path| cache::reject_symlink(path).is_ok());
    let mut missing = 0u64;
    let mut network = 0u64;
    let mut largest = 0u64;
    let assets: Vec<_> = manifest.assets.iter().map(|asset| {
        let valid = ancestors_safe && verified_asset(&root.join(&asset.name), asset, &config.cache_dir);
        if !valid { missing = missing.saturating_add(asset.size); largest = largest.max(asset.size); }
        let embedded = cache::embedded_model_asset(manifest,asset).ok().flatten().is_some();
        let download = if valid || embedded {0}else{asset.size};
        network=network.saturating_add(download);
        json!({"name":asset.name,"bytes":asset.size,"status":if valid {"verified_cached"}else{"missing_or_invalid"},"embedded":embedded,"download_bytes":download})
    }).collect();
    json!({"status":if missing == 0 {"verified_cached"}else{"download_or_repair_required"},"model_download_bytes":network,"missing_install_bytes":missing,
        "model_total_bytes":manifest.assets.iter().map(|a|a.size).sum::<u64>(),"largest_missing_asset_bytes":largest,"assets":assets,
        "cache_identity":"fixed size, SHA-256 and format checks; process-local repeat checks reuse unchanged size/mtime; deployment verifies again",
        "partial_download_policy":"incomplete or invalid assets receive no download credit; existing invalid files are not counted as reclaimable disk"})
}

fn structural_input(model: &str, body: &Value) -> Result<()> {
    let caps = crate::tasks::capabilities(model);
    if let Some(name) = body.get("model").and_then(Value::as_str)
        && name != model
    {
        bail!("request model differs from the selected binding")
    }
    if request_endpoint(model, body)? == "/v1/extract" {
        let request: crate::tasks::ExtractRequest = serde_json::from_value(body.clone())?;
        return request.validate();
    }
    if caps.endpoint == "/v1/rerank" {
        let request: crate::tasks::RerankRequest = serde_json::from_value(body.clone())?;
        return request.validate();
    }
    if caps.endpoint == "/v1/classify" {
        let request: crate::tasks::ClassifyRequest = serde_json::from_value(body.clone())?;
        return request.validate();
    }
    if caps.vision_limits.is_some() {
        let request: crate::tasks::VisionChoiceRequest = serde_json::from_value(body.clone())?;
        return request.validate();
    }
    crate::domain::validate_request_fields(body)?;
    let request: crate::domain::SystemOneRequest = serde_json::from_value(body.clone())?;
    request.validate()?;
    if let Some(limit) = caps.decision_limits.and_then(|v| v.questions)
        && request.questions.len() > limit
    {
        bail!(
            "request has {} questions; binding limit is {limit}",
            request.questions.len()
        )
    }
    for (id, question) in &request.questions {
        let question = crate::domain::NormalizedQuestion::from_api(id, question)?;
        if !caps.tasks.contains(&question.kind.as_str()) {
            bail!(
                "question `{id}` requires unsupported type {}",
                question.kind.as_str()
            )
        }
        let limit = caps.decision_limits.and_then(|v| {
            if question.kind == crate::domain::QuestionKind::Score {
                v.score_levels.or(v.options)
            } else {
                v.options
            }
        });
        if let Some(limit) = limit
            && question.option_count() > limit
        {
            bail!(
                "question `{id}` has {} options or score levels; binding limit is {limit}",
                question.option_count()
            )
        }
    }
    Ok(())
}

/// A multi-endpoint binding must select its contract from the supplied question
/// types. The extraction route never silently becomes a CNS request.
pub(crate) fn request_endpoint(model: &str, body: &Value) -> Result<&'static str> {
    let caps = crate::tasks::capabilities(model);
    if let Some(questions) = body["questions"].as_object() {
        let extraction =
            |question: &Value| matches!(question["type"].as_str(), Some("span" | "set"));
        if questions.values().any(extraction) {
            if !questions.values().all(extraction) {
                bail!("one request cannot mix extraction and choice/noul/score questions")
            }
            return caps.extraction_endpoint.ok_or_else(|| {
                anyhow::anyhow!("selected binding has no admitted extraction endpoint")
            });
        }
    }
    Ok(caps.endpoint)
}

fn input_plan(
    config: &AppConfig,
    request: Option<&Value>,
    manifest: Option<&ModelManifest>,
    assets: &Value,
) -> Value {
    let Some(body) = request else {
        return json!({"status":"not_requested","reason":"No request supplied; token and task input fit are unknown.","tokens":null});
    };
    if let Err(error) = structural_input(&config.model, body) {
        return json!({"status":"rejected","reason":format!("{error:#}"),"source":"request schema, supported task and declared count limits","tokens":null});
    }
    let Some(manifest) = manifest else {
        return json!({"status":"unknown","reason":"No fixed integrated manifest or input planner is available.","tokens":null});
    };
    // Gutsy's existing helper creates a service. Planning must never do that.
    if config.model == cache::GUTSY_CPU_ID {
        return json!({"status":"unknown","reason":"Exact Gutsy token counts require its fixed runtime tokenizer; plan does not start a worker.","tokens":null,"runtime_check_required":true});
    }
    // Only trust local metadata after fixed asset validation. Graph weights do
    // not need to be present for tokenizer-only plans.
    let required: Vec<_> = manifest
        .assets
        .iter()
        .filter(|a| {
            matches!(a.kind.as_str(), "tokenizer" | "json")
                || a.name.ends_with(".json")
                || a.name.contains("tokenizer")
                || a.name.contains("head")
        })
        .collect();
    let facts = assets["assets"].as_array();
    if required.iter().any(|a| {
        !facts.is_some_and(|v| {
            v.iter()
                .any(|fact| fact["name"] == a.name && fact["status"] == "verified_cached")
        })
    }) {
        return json!({"status":"unknown","reason":"Fixed tokenizer/configuration assets are missing or invalid. Download or repair them before exact token planning.","tokens":null});
    }
    match crate::benchmark::input_integrity(config, &config.model, body) {
        Ok(mut report) => {
            report["reason"] = json!(if report["status"] == "verified_no_truncation" {
                "The installed fixed tokenizer and adapter accepted this complete input without truncation."
            } else {
                "A successful strict adapter response is still required; no exact token fit is claimed."
            });
            report
        }
        Err(error) => {
            json!({"status":"rejected","reason":format!("{error:#}"),"source":"installed fixed tokenizer and strict adapter planner"})
        }
    }
}

fn verified_archive(path: &Path, size: u64, sha: &str, boundary: &Path) -> bool {
    path.ancestors()
        .take_while(|p| p.starts_with(boundary))
        .all(|p| cache::reject_symlink(p).is_ok())
        && std::fs::metadata(path)
            .ok()
            .is_some_and(|m| m.is_file() && m.len() == size)
        && crate::integrity::file_sha256(path).ok().as_deref() == Some(sha)
}

fn runtime_budget(config: &AppConfig) -> Option<Value> {
    use crate::catalog::RuntimeOwner;
    let owner = crate::catalog::binding(&config.model)?
        .execution()?
        .runtime_owner;
    let (distribution, installed) = match owner {
        RuntimeOwner::NativeServer => {
            let manager = crate::runtime::native_server::NativeServerRuntimeManager::new(config);
            (manager.distribution().ok()?, manager.executable().is_ok())
        }
        RuntimeOwner::Onnx => {
            return Some(
                crate::runtime::onnx::OnnxRuntimeManager::new()
                    .ok()?
                    .package_budget(),
            );
        }
        _ => return None,
    };
    Some(archive_budget(distribution, installed, &config.cache_dir))
}

fn archive_budget(
    distribution: crate::runtime::distribution::RuntimeDistribution,
    installed: bool,
    boundary: &Path,
) -> Value {
    let archive = &distribution.archive;
    let size = archive.size;
    let cached = verified_archive(
        &boundary.join(&archive.path),
        size,
        &archive.sha256,
        boundary,
    );
    let expanded = distribution
        .extracted_file_bytes
        .saturating_add(distribution.shared_dependency_file_bytes)
        .saturating_add(distribution.metadata_reserve_bytes);
    let download = if installed || cached { 0 } else { size };
    let temporary = if installed {
        Some(0)
    } else {
        distribution.additional_temporary_payload_bytes
    };
    let additional_disk = temporary.map(|bytes| {
        if installed {
            0
        } else {
            download.saturating_add(expanded).saturating_add(bytes)
        }
    });
    json!({"kind":distribution.kind,"status":if installed {"verified_installed"}else if cached {"verified_archive_installation_required"}else{"download_and_installation_required"},
        "download_bytes":download,"archive_bytes":size,"verified_cached_archive_bytes":if cached {size}else{0},
        "retained_archive_bytes":if installed && !cached {0}else{size},
        "declared_extracted_file_bytes":distribution.extracted_file_bytes,
        "shared_dependency_file_bytes_upper_bound":distribution.shared_dependency_file_bytes,
        "metadata_reserve_bytes":distribution.metadata_reserve_bytes,
        "additional_install_bytes_upper_bound":if installed {0}else{expanded},
        "additional_temporary_payload_bytes_upper_bound":temporary,
        "additional_disk_upper_bound_bytes":additional_disk,
        "scope":"logical file-byte upper bounds from the runtime owner; downloaded archives are retained; staging is included in installation bytes; any further temporary payload copies are separate, and unknown temporary bytes leave the total unknown; shared Windows VC copies can overlap declared files and remain a conservative upper bound; metadata has a 1 MiB reserve; filesystem allocation and old invalid files are separate; source builds are never planned"})
}

fn constraint_result(constraints: &Constraints, record: Option<&Value>) -> Value {
    let latency = constraints.max_latency_ms.map(|limit| {
        let observed = record.and_then(|r|r["p50_ms"].as_f64());
        json!({"limit_ms":limit,"observed_ms":observed,"status":observed.map(|v|if v <= limit {"observed_pass"}else{"exceeds"}).unwrap_or("unknown"),"boundary":"same input, current executable/runtime/model/device/host; warm HTTP P50, not a response deadline guarantee"})
    });
    let memory = constraints.max_memory_mib.map(|limit| {
        let resources = record.map(|r|&r["resource_observations"]);
        let observed = resources.filter(|r|r["status"] == "observed" && r["coverage_complete"] != false).and_then(|r|r["sampled_peak_rss_sum_bytes"].as_u64().or_else(||r["sampled_peak_working_set_sum_bytes"].as_u64()));
        json!({"limit_mib":limit,"observed_bytes":observed,"status":observed.map(|v|if v <= limit.saturating_mul(1024*1024) {"observed_pass"}else{"exceeds"}).unwrap_or("unknown"),"boundary":"scoped process residency sampled during matching warm requests; not an exclusive peak, enforced limit, GPU peak or future upper bound"})
    });
    let states: Vec<_> = [latency.as_ref(), memory.as_ref()]
        .into_iter()
        .flatten()
        .map(|v| v["status"].as_str().unwrap_or("unknown"))
        .collect();
    let status = if states.contains(&"exceeds") {
        "exceeds"
    } else if states.contains(&"unknown") {
        "unknown"
    } else if states.is_empty() {
        "not_requested"
    } else {
        "observed_pass"
    };
    json!({"status":status,"latency":latency,"memory":memory,"reason":match status {"unknown"=>"A requested budget has no complete matching current observation.","exceeds"=>"A matching observation exceeds a requested budget.","observed_pass"=>"Matching observations meet the requested budgets; they do not guarantee future peaks or deadlines.",_=>"No measured resource or latency budget requested."}})
}

pub(crate) fn capacity_review(snapshot: &Value, policy_gib: u64) -> Value {
    let available = snapshot["available_bytes"].as_u64();
    let policy = policy_gib.saturating_mul(1024 * 1024 * 1024);
    let status = available
        .map(|bytes| {
            if bytes < policy {
                "review_low_available"
            } else {
                "estimated_margin"
            }
        })
        .unwrap_or("unknown");
    json!({"status":status,"available_bytes":available,"policy_admission_reserve_bytes":policy,
        "measured_model_peak_bytes":null,"model_working_set_fit":"unknown",
        "automatic_selection_allowed":status=="estimated_margin",
        "reason":if status=="review_low_available" {"Current OS available-memory estimate is below the existing model-plus-system policy reserve. Review other workloads or select a smaller model before automatic deployment."}else if status=="unknown" {"Current available memory is unknown; automatic deployment needs review."}else{"Current OS estimate exceeds the conservative policy reserve. Actual model peak and allocation success remain unknown."},
        "scope":"whole-host availability estimate compared with an admission policy, not measured model memory; no memory is reserved; raw OS pressure and Linux PSI remain separate observations"})
}

/// Check repeated measured budgets for an entire suite in one read-only pass.
/// This does not tokenize, load a model, start a worker or produce timing data.
pub fn constraints_for_requests(
    config: &AppConfig,
    requests: &[Value],
    constraints: &Constraints,
) -> Result<Value> {
    if constraints
        .max_latency_ms
        .is_some_and(|n| !n.is_finite() || n <= 0.0)
        || constraints.max_memory_mib == Some(0)
    {
        bail!("budget limits must be finite and greater than zero")
    }
    if constraints.max_latency_ms.is_none() && constraints.max_memory_mib.is_none() {
        return Ok(
            json!({"status":"not_requested","cases":[],"reason":"No repeated resource or latency evidence requested."}),
        );
    }
    let hardware = crate::hardware::detect(&config.cache_dir);
    let binary = std::env::current_exe()
        .ok()
        .and_then(|p| crate::integrity::file_sha256(&p).ok());
    let identity = binary.zip(ModelManifest::for_id(&config.model).ok());
    let device = if config.device == Device::Auto {
        crate::recommendation::preferred_device(&config.model, Device::Auto)
    } else {
        config.device
    };
    let mut records = crate::benchmark::history(&config.cache_dir);
    records.sort_by(|a, b| {
        b["created_unix_nanos"]
            .as_u64()
            .cmp(&a["created_unix_nanos"].as_u64())
    });
    let mut verification = crate::benchmark::VerificationCache::default();
    let mut cases = Vec::new();
    for (index, body) in requests.iter().enumerate() {
        structural_input(&config.model, body)?;
        let sha = crate::benchmark::request_hash(body);
        let matching = records.iter().find(|record| {
            record["request_sha256"] == sha
                && identity.as_ref().is_some_and(|(binary, manifest)| {
                    crate::benchmark::budget_record_cached(
                        record,
                        manifest,
                        binary,
                        &hardware,
                        device,
                        &sha,
                        &mut verification,
                    )
                })
        });
        cases.push(json!({"request_index":index,"request_sha256":sha,"constraints":constraint_result(constraints,matching)}));
    }
    let status = if cases
        .iter()
        .any(|c| c["constraints"]["status"] == "exceeds")
    {
        "exceeds"
    } else if cases.is_empty()
        || cases
            .iter()
            .any(|c| c["constraints"]["status"] != "observed_pass")
    {
        "unknown"
    } else {
        "observed_pass"
    };
    Ok(
        json!({"status":status,"cases":cases,"reason":match status {"exceeds"=>"At least one matching request observation exceeds a requested budget.","unknown"=>"At least one request has no complete current matching observation.",_=>"Every request has a matching current observation within the requested budgets; future peaks and deadlines remain unverified."},"scope":"exact-input repeated warm benchmark observations; no evaluation single-pass time is used; current build/host/device/environment/model/runtime/bounds are required; raw inputs are omitted"}),
    )
}

/// Read deployment's mode-aware static scope. Runtime checks and inference are
/// separate and are not performed by this selection.
fn selected_scope(
    config: &AppConfig,
    hardware: &crate::hardware::Hardware,
) -> Result<(
    crate::catalog::Candidate,
    Option<ModelManifest>,
    Device,
    bool,
)> {
    let (candidate, manifest) =
        crate::catalog::candidate_for(&config.model, hardware, config.isolation)
            .ok_or_else(|| anyhow::anyhow!("unknown model binding {}", config.model))?;
    let device = if config.device == Device::Auto {
        crate::recommendation::preferred_device(&config.model, Device::Auto)
    } else {
        config.device
    };
    let supported = candidate.devices.contains(&device.as_str());
    Ok((candidate, manifest, device, supported))
}

pub fn plan(
    config: &AppConfig,
    request: Option<&Value>,
    constraints: &Constraints,
) -> Result<Value> {
    if constraints
        .max_latency_ms
        .is_some_and(|n| !n.is_finite() || n <= 0.0)
        || constraints.max_memory_mib == Some(0)
    {
        bail!("budget limits must be finite and greater than zero")
    }
    let hardware = crate::hardware::detect(&config.cache_dir);
    let (candidate, manifest, device, device_supported) = selected_scope(config, &hardware)?;
    let assets = manifest.as_ref().map(|m|asset_plan(config,m)).unwrap_or_else(||json!({"status":"unknown","model_download_bytes":null,"reason":"No integrated fixed manifest."}));
    let input = input_plan(config, request, manifest.as_ref(), &assets);
    let runtime = runtime_budget(config);
    let model_missing = assets["missing_install_bytes"].as_u64();
    let extra = model_missing
        .zip(
            runtime
                .as_ref()
                .and_then(|r| r["additional_disk_upper_bound_bytes"].as_u64()),
        )
        .map(|(m, r)| {
            m.saturating_add(assets["largest_missing_asset_bytes"].as_u64().unwrap_or(0))
                .saturating_add(r)
        });
    let available_disk = config
        .cache_dir
        .ancestors()
        .find(|p| p.exists())
        .and_then(|p| crate::operation::disk_available(p).ok());
    let disk_fit = available_disk
        .zip(extra)
        .map(|(available, needed)| available >= needed);
    let matching = request
        .filter(|_| constraints.max_latency_ms.is_some() || constraints.max_memory_mib.is_some())
        .and_then(|body| {
            let manifest = manifest.as_ref()?;
            let binary = crate::integrity::file_sha256(&std::env::current_exe().ok()?).ok()?;
            let request_hash = crate::benchmark::request_hash(body);
            let mut verification = crate::benchmark::VerificationCache::default();
            let mut records = crate::benchmark::history(&config.cache_dir);
            records.sort_by(|a, b| {
                b["created_unix_nanos"]
                    .as_u64()
                    .cmp(&a["created_unix_nanos"].as_u64())
            });
            records.into_iter().find(|record| {
                record["request_sha256"] == request_hash
                    && crate::benchmark::budget_record_cached(
                        record,
                        manifest,
                        &binary,
                        &hardware,
                        device,
                        &request_hash,
                        &mut verification,
                    )
            })
        });
    let budgets = constraint_result(constraints, matching.as_ref());
    let host_memory = crate::hardware::memory_snapshot();
    let capacity = capacity_review(&host_memory, candidate.resource_budget.host_ram_gate_gib);
    let eligible = candidate.compatible
        && candidate.integration == "ONE-CLICK"
        && device_supported
        && input["status"] != "rejected"
        && !runtime
            .as_ref()
            .is_some_and(|r| r["status"] == "complete_package_required")
        && disk_fit != Some(false)
        && budgets["status"] != "exceeds";
    let automatic = eligible
        && config.model != cache::VON_CPU_ID
        && budgets["status"] != "unknown"
        && capacity["automatic_selection_allowed"] == true
        && disk_fit == Some(true)
        && (request.is_none() || input["status"] == "verified_no_truncation");
    Ok(
        json!({"schema_version":1,"model":config.model,"read_only":true,"model_process_started":false,"hardware_probe_scope":"read-only OS probes can start system tools; no model, worker or provider daemon is started","network_contacted":false,
        "eligible_for_deployment":eligible,"automatic_selection_eligible":automatic,
        "reason":if !eligible {"A host, integration, requested device, input or observed budget gate failed. Inspect the detailed fields."}else if !automatic {"Manual deployment remains available; complete input/budget evidence or automatic selection eligibility is missing."}else{"Preliminary host, task input and requested observation gates pass; model quality and future resource use remain unknown."},
        "host":hardware,"host_memory":host_memory,"capacity_review":capacity,"candidate":candidate,
        "device":{"requested":config.device.as_str(),"selected":device.as_str(),"supported_binding":device_supported,"isolation_mode":config.isolation.as_str(),"review_reason":crate::catalog::binding_device_runtime_review_reason_for(hardware.os,&config.model,device.as_str(),config.isolation),"inference_verified_by_plan":false},
        "download":{"model_bytes":assets["model_download_bytes"],"runtime_bytes":runtime.as_ref().map(|r|r["download_bytes"].clone()),"total_bytes":assets["model_download_bytes"].as_u64().zip(runtime.as_ref().and_then(|r|r["download_bytes"].as_u64())).map(|(a,b)|a.saturating_add(b)),"scope":"fixed missing/invalid assets and runtime archives; embedded assets need disk but no network; unknown runtime leaves total unknown"},
        "input":input,"selected_endpoint":request.map(|body|request_endpoint(&config.model,body).ok()).unwrap_or(Some(crate::tasks::capabilities(&config.model).endpoint)),"declared_capabilities":crate::tasks::capabilities(&config.model),"assets":assets,"runtime":runtime,
        "disk":{"available_bytes":available_disk,"additional_bytes_upper_bound":extra,"fits_known_upper_bound":disk_fit,"policy_minimum_free_gib":candidate.minimum_disk_gib,"scope":"missing model assets plus largest temporary model asset plus known runtime archive/extraction; unknown runtime means total unknown; no invalid-file reclamation or partial-download credit"},
        "constraints":budgets,"quality":"unknown","calibration":"unknown",
        "scope":"plan reads current OS and managed-cache metadata/assets; does not download metadata, load model graphs, start workers, reserve memory or prove inference; unknown tokenizer counts are never estimated from characters"}),
    )
}
