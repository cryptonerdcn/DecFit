//! Local, immutable measurement records. Unknown execution facts never rank.
use crate::{
    cache::{self, ModelManifest},
    config::{AppConfig, Device},
    hardware::Hardware,
};
use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const SCHEMA_VERSION: u32 = 2;
pub const BOUNDARY: &str = "warm localhost HTTP; sequential; request serialization through response validation; excludes install/load/warmup";
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Workload {
    Short,
    Long,
}
impl Workload {
    pub fn label(self) -> &'static str {
        match self {
            Self::Short => "short-v2",
            Self::Long => "long-v2",
        }
    }
}

pub fn request(model: &str, workload: Workload) -> Value {
    let mut body = crate::application::benchmark_request(model);
    if workload == Workload::Long {
        if body.get("state").is_some() {
            body["state"] = format!(
                "{} {}",
                "This note does not change the customer request.".repeat(32),
                body["state"].as_str().unwrap_or("")
            )
            .into();
        } else if body.get("documents").is_some() {
            body["documents"][0] = format!(
                "{} Contact billing to reverse the duplicate payment.",
                "Customer account record. ".repeat(32)
            )
            .into();
            body["documents"][1] = format!(
                "{} The weather is sunny today.",
                "Weather station record. ".repeat(32)
            )
            .into();
        } else if body.get("labels").is_some() {
            body["text"] = format!(
                "{} I was charged twice and need a refund.",
                "Customer account record. ".repeat(32)
            )
            .into();
        } else if body.get("image").is_some() {
            body["text"] = format!(
                "{} {}",
                "Scene note. ".repeat(32),
                body["text"].as_str().unwrap_or("")
            )
            .into();
        }
    }
    body
}
pub fn request_hash(body: &Value) -> String {
    let mut canonical = body.clone();
    if let Some(object) = canonical.as_object_mut() {
        object.shift_remove("model");
    }
    digest(&canonical)
}
fn digest(value: &impl Serialize) -> String {
    hex::encode(Sha256::digest(
        serde_json::to_vec(value).expect("evidence serializes"),
    ))
}
fn modified(meta: &fs::Metadata) -> Result<String> {
    Ok(meta
        .modified()?
        .duration_since(UNIX_EPOCH)?
        .as_nanos()
        .to_string())
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileFact {
    path: PathBuf,
    sha256: String,
    bytes: u64,
    modified_ns: String,
    #[serde(default)]
    symlink_target: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    directory_link_root: Option<PathBuf>,
}
fn file_fact(path: &Path) -> Result<FileFact> {
    let symlink_target = fs::read_link(path).ok();
    let before = fs::metadata(path)?;
    if !before.is_file() {
        bail!("evidence asset is not a file")
    }
    let sha256 = crate::integrity::file_sha256(path)?;
    let after = fs::metadata(path)?;
    if before.len() != after.len() || modified(&before)? != modified(&after)? {
        bail!("asset changed during hashing")
    }
    Ok(FileFact {
        path: path.to_owned(),
        sha256,
        bytes: after.len(),
        modified_ns: modified(&after)?,
        symlink_target,
        directory_link_root: None,
    })
}

fn directory_link_fact(path: &Path, root: &Path) -> Result<FileFact> {
    let name = path
        .strip_prefix(root)?
        .to_string_lossy()
        .replace('\\', "/");
    let target = fs::read_link(path)?;
    let identity = format!("link:{}:directory", target.display());
    let sealed = crate::runtime::generation::verified_files(root)?
        .context("runtime directory link has no verified generation")?;
    if sealed.get(&name) != Some(&identity)
        || !path.canonicalize()?.starts_with(root.canonicalize()?)
    {
        bail!("runtime directory link is not an admitted internal alias")
    }
    Ok(FileFact {
        path: path.to_owned(),
        sha256: digest(&identity),
        bytes: 0,
        modified_ns: modified(&fs::symlink_metadata(path)?)?,
        symlink_target: Some(target),
        directory_link_root: Some(root.to_owned()),
    })
}
fn collect(directory: &Path, facts: &mut BTreeMap<String, FileFact>, root: &Path) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let _name = path
            .file_name()
            .and_then(|v| v.to_str())
            .context("non UTF-8 runtime asset")?;
        if path == root.join("integrity.json") {
            continue;
        }
        // Managed environments can contain interpreter/library file symlinks.
        // A sealed internal alias is recorded once. Its canonical directory
        // contents are already collected through their real in-tree path.
        if fs::symlink_metadata(&path)?.file_type().is_symlink() && path.is_dir() {
            facts.insert(
                path.strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/"),
                directory_link_fact(&path, root)?,
            );
            continue;
        }
        if path.is_dir() {
            collect(&path, facts, root)?;
        } else {
            facts.insert(
                path.strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/"),
                file_fact(&path)?,
            );
        }
    }
    Ok(())
}

// RuntimeManager writes a native-library/link receipt in this namespace. Other
// managers, including Gutsy and native Mac Decider, seal the full generation.
fn uses_native_inventory(config: &AppConfig, generation: &Path) -> bool {
    let Ok(namespace) = config
        .cache_dir
        .join("runtimes")
        .join("llama.cpp")
        .canonicalize()
    else {
        return false;
    };
    generation
        .canonicalize()
        .is_ok_and(|actual| actual.starts_with(namespace))
}
fn generation_inventory_matches(
    generation: &Path,
    runtime_files: &BTreeMap<String, FileFact>,
    native_libraries: bool,
) -> Result<bool> {
    let inventory: BTreeMap<String, String> = if native_libraries {
        let Ok(files) = serde_json::from_slice(&fs::read(generation.join("integrity.json"))?)
        else {
            return Ok(false);
        };
        files
    } else {
        let Ok(Some(files)) = crate::runtime::generation::verified_files(generation) else {
            return Ok(false);
        };
        files
    };
    let inventory: BTreeMap<_, _> = inventory
        .into_iter()
        .map(|(name, value)| (name.replace('\\', "/"), value))
        .collect();
    let observed = if native_libraries {
        // Reuse the producer: all supported library names and symlinks, with
        // legacy link:<target> values. runtime_files still hashes every file
        // and each resolved file symlink for the measurement record.
        let mut native = BTreeMap::new();
        crate::runtime::native_inventory(generation, generation, &mut native)?;
        native
            .into_iter()
            .map(|(name, value)| (name.replace('\\', "/"), value))
            .collect()
    } else {
        runtime_files
            .iter()
            .map(|(name, fact)| {
                (
                    name.clone(),
                    fact.symlink_target.as_ref().map_or_else(
                        || fact.sha256.clone(),
                        |target| {
                            format!(
                                "link:{}:{}",
                                target.display(),
                                if fact.directory_link_root.is_some() {
                                    "directory"
                                } else {
                                    &fact.sha256
                                }
                            )
                        },
                    ),
                )
            })
            .collect()
    };
    Ok(!inventory.is_empty() && inventory == observed)
}

fn component_assets(
    model: &str,
    manifest: &ModelManifest,
    files: &BTreeMap<String, FileFact>,
) -> Value {
    let assets = |names: Vec<&str>| -> Value {
        let selected: BTreeMap<_, _> = names
            .into_iter()
            .filter_map(|name| {
                files
                    .get(name)
                    .map(|fact| (name, json!({"sha256":fact.sha256,"bytes":fact.bytes})))
            })
            .collect();
        if selected.is_empty() {
            Value::Null
        } else {
            json!(selected)
        }
    };
    let weights: Vec<_> = manifest
        .assets
        .iter()
        .filter(|asset| {
            matches!(
                asset.kind.as_str(),
                "gguf" | "onnx" | "safetensors" | "weights"
            )
        })
        .map(|asset| asset.name.as_str())
        .collect();
    if matches!(model, cache::MODEL_ID | cache::TYPED_MODEL_ID) {
        json!({"base":assets(vec![manifest.assets[0].name.as_str()]),"head":assets(vec![manifest.assets[1].name.as_str()]),"calibration_container":assets(vec![manifest.assets[1].name.as_str()]),"source":"native Laya loads head and temperature metadata from its fixed safetensors container"})
    } else if cache::is_kev(model) {
        json!({"base":assets(manifest.assets.iter().filter(|a|a.name.starts_with("base/")).map(|a|a.name.as_str()).collect()),"adapter":assets(vec!["checkpoint/adapter_config.json","checkpoint/adapter_model.safetensors"]),"head":assets(vec!["checkpoint/head.pt"]),"calibration_container":null,"calibration_status":"unknown; no separate calibrated-quality claim"})
    } else if cache::is_native_server(model) {
        json!({"base_and_head_container":assets(weights),"calibration_container":null,"calibration_status":"GGUF head and type metadata; author reference parity and calibrated quality unknown"})
    } else if model == cache::GUTSY_CPU_ID {
        json!({"base_and_head_container":assets(weights),"calibration_container":assets(vec!["gutsy-0.8b-v04.calibration.json"]),"source":"fixed Gutsy per-type temperatures; calibrated quality unknown"})
    } else if cache::is_decider(model) || model == cache::VISION_MPS_ID {
        json!({"base_and_head_container":assets(weights),"calibration_container":assets(vec!["decider_config.json"]),"source":"fixed Decider model and type-temperature configuration; container identity does not prove calibrated probabilities"})
    } else if cache::is_coba(model) {
        json!({"packed_encoder_and_head":assets(weights),"configuration":assets(vec!["decision.json"]),"calibration_container":assets(vec!["calibration.json"]),"calibration_status":"fixed author type temperatures; domain calibration quality unknown"})
    } else if cache::is_vela(model) {
        json!({"schema_conditioned_encoder_and_heads":assets(weights),"schema_configuration":assets(vec!["config.json"]),"calibration_container":assets(vec!["calibration.json"]),"calibration_status":"fixed author type temperatures and Span/Set thresholds; local calibration quality unknown"})
    } else if cache::is_decima(model) {
        json!({"encoder_and_scorer":assets(weights),"ordinal_head_and_temperature":assets(manifest.assets.iter().filter(|a|a.name.ends_with("decima.json")).map(|a|a.name.as_str()).collect()),"calibration_status":"fixed author temperature and ordinal head; calibrated quality unknown"})
    } else if cache::is_onnx(model) {
        json!({"base_and_head_container":assets(weights),"configuration":assets(vec!["config.json"]),"calibration_container":null,"calibration_status":"unknown"})
    } else {
        json!({"model_containers":assets(weights),"base":null,"head":null,"calibration_container":null,"status":"separate component roles unknown; full installed inventory is preserved"})
    }
}

/// Common content/provenance checks for speed and labeled-task evidence.
pub(crate) fn identity_consistent(value: &Value, manifest: &Value) -> bool {
    let Some(assets) = manifest["assets"].as_array().filter(|a| !a.is_empty()) else {
        return false;
    };
    value["verification"] == "actual files SHA-256 checked at measurement"
        && value["model_manifest_sha256"] == digest(manifest)
        && file_set_hash(&value["model_assets"]).as_deref() == value["model_assets_sha256"].as_str()
        && file_set_hash(&value["runtime_assets"]).as_deref()
            == value["runtime_assets_sha256"].as_str()
        && value["model_assets"].as_object().is_some_and(|facts| {
            facts.len() == assets.len()
                && assets.iter().all(|asset| {
                    let Some(name) = asset["name"].as_str() else {
                        return false;
                    };
                    facts.get(name).is_some_and(|fact| {
                        fact["sha256"] == asset["sha256"] && fact["bytes"] == asset["size"]
                    })
                })
        })
        && [
            "model_manifest_sha256",
            "model_assets_sha256",
            "runtime_assets_sha256",
        ]
        .iter()
        .all(|key| valid_hash(&value[key]))
}
fn deployment_timings(path: Option<&Path>) -> Value {
    let Some(path) = path else {
        return json!({"status":"unknown","reason":"server has no linked startup operation"});
    };
    let event = fs::read_to_string(path).ok().and_then(|text| {
        text.lines()
            .filter_map(|line| serde_json::from_str::<crate::operation::Event>(line).ok())
            .last()
    });
    match event {
        Some(event) if event.outcome.as_deref() == Some("success") => {
            json!({"status":"linked_operation","log_path":path,"total_deployment_ms":event.elapsed_ms,"stage_durations_ms":event.stage_durations_ms,"boundary":"deployment stage elapsed time; start includes process launch and wait for loaded health; inference includes real API/device validation; these are not isolated model load or HTTP latency"})
        }
        _ => {
            json!({"status":"unknown","reason":"linked operation has no valid successful completion"})
        }
    }
}

/// Hash actual installed bytes at measurement time. The manifest supplies expected identities only.
pub fn identity(config: &AppConfig, model: &str, health: &Value) -> Result<Value> {
    let manifest = ModelManifest::for_id(model)?;
    let root = config
        .cache_dir
        .join("models")
        .join(model)
        .join(&manifest.revision);
    let installed: Value = serde_json::from_slice(&fs::read(root.join("manifest.json"))?)?;
    if installed != serde_json::to_value(&manifest)? {
        bail!("installed model manifest differs from this build")
    }
    let mut model_files = BTreeMap::new();
    for asset in &manifest.assets {
        let fact = file_fact(&root.join(&asset.name))?;
        if fact.bytes != asset.size || fact.sha256 != asset.sha256 {
            bail!("installed model asset differs: {}", asset.name)
        }
        model_files.insert(asset.name.clone(), fact);
    }
    let runtime_path = health["runtime"]["path"]
        .as_str()
        .map(PathBuf::from)
        .context("actual runtime path is unknown")?;
    let mut runtime_files = BTreeMap::new();
    if cache::is_onnx(model) {
        let runtime = crate::runtime::onnx::OnnxRuntimeManager::new()?;
        if !runtime.matches_library(&runtime_path) {
            bail!("actual ONNX library is outside this CLI's fixed package profile")
        }
        runtime.check()?;
        for (name, path) in runtime.fixed_paths() {
            runtime_files.insert(name.to_owned(), file_fact(&path)?);
        }
        #[cfg(windows)]
        {
            let dependencies = crate::runtime::windows::bundle()?;
            let root = dependencies
                .parent()
                .context("VC bundle has no CLI directory")?;
            for (name, expected) in crate::runtime::windows::pinned_hashes()? {
                let fact = file_fact(&root.join(&name))?;
                if fact.sha256 != expected {
                    bail!("loaded VC runtime file does not match the pinned digest: {name}")
                }
                runtime_files.insert(format!("windows-crt/{name}"), fact);
            }
        }
    } else {
        if !runtime_path.starts_with(&config.cache_dir) {
            bail!("runtime is outside the managed cache; complete runtime identity is unknown")
        }
        let parent = runtime_path
            .parent()
            .context("runtime path has no parent")?;
        // The live runtime path chooses the generation. Never substitute active.json's desired successor.
        let generation = parent
            .ancestors()
            .take_while(|p| p.starts_with(&config.cache_dir))
            .find(|p| p.join("integrity.json").is_file());
        let runtime_root = generation.unwrap_or(parent);
        collect(runtime_root, &mut runtime_files, runtime_root)?;
        if runtime_files.is_empty() {
            bail!("runtime inventory is empty")
        }
        if let Some(generation) = generation {
            if cache::is_native_server(model) && !crate::runtime::native_server::verify(generation)?
            {
                bail!("actual decision server differs from its fixed embedded runtime inventory")
            }
            let native_libraries = uses_native_inventory(config, generation);
            if native_libraries && !crate::runtime::native_valid(generation)? {
                bail!("actual native runtime differs from its fixed verified library set")
            }
            if !generation_inventory_matches(generation, &runtime_files, native_libraries)? {
                bail!("actual runtime generation differs from its verified inventory")
            }
            if !native_libraries {
                if let Some(python) = crate::runtime::generation::managed_python_root(generation)? {
                    // New Python generations contain their own interpreter. It is
                    // already in the runtime inventory; historical external trees
                    // still use their original separate identity namespace.
                    if !python.starts_with(runtime_root) {
                        let mut interpreter_files = BTreeMap::new();
                        collect(&python, &mut interpreter_files, &python)?;
                        runtime_files.extend(
                            interpreter_files
                                .into_iter()
                                .map(|(name, fact)| (format!("managed-python/{name}"), fact)),
                        );
                    }
                }
            }
        }
    }
    let byte_identity = |files: &BTreeMap<String, FileFact>| {
        digest(
            &files
                .iter()
                .map(|(name, fact)| (name, &fact.sha256, fact.bytes))
                .collect::<Vec<_>>(),
        )
    };
    Ok(
        json!({"verification":"actual files SHA-256 checked at measurement", "model_manifest_sha256":digest(&manifest),
        "model_assets_sha256":byte_identity(&model_files), "runtime_assets_sha256":byte_identity(&runtime_files),
        "model_assets":model_files,"runtime_assets":runtime_files,
        "components":component_assets(model,&manifest,&model_files),
        "runtime":health["runtime"], "execution_settings":health["execution_settings"],
        "precision":crate::catalog::binding(model).map(|b|b.precision_for_arch(health["runtime"]["architecture"].as_str().unwrap_or("unknown"))),
        "environment":health["execution_settings"]["environment"],
        "reuse_policy":"measurement checks full hashes; ranking requires unchanged size/mtime and rehashes all runtime/config assets; large model weights use the local verification receipt; local cache is assumed non-adversarial"}),
    )
}
fn environment() -> Value {
    crate::config::execution_environment()
}

#[derive(Default)]
pub(crate) struct VerificationCache {
    hashes: BTreeMap<PathBuf, (u64, String, String)>,
}
fn facts_current(facts: &Value, rehash_all: bool) -> bool {
    facts_current_cached(facts, rehash_all, &mut VerificationCache::default())
}

/// A resumed comparison must still refer to the exact measured files and environment.
pub(crate) fn execution_identity_current(identity: &Value, manifest: &Value) -> bool {
    identity_consistent(identity, manifest)
        && identity["environment"] == environment()
        && active_runtime_current(identity)
        && facts_current(&identity["model_assets"], true)
        && facts_current(&identity["runtime_assets"], true)
}
fn facts_current_cached(facts: &Value, rehash_all: bool, cache: &mut VerificationCache) -> bool {
    let Some(map) = facts.as_object().filter(|map| !map.is_empty()) else {
        return false;
    };
    map.values().all(|value| {
        let Ok(fact) = serde_json::from_value::<FileFact>(value.clone()) else {
            return false;
        };
        let mut check = || -> Result<bool> {
            if let Some(root) = &fact.directory_link_root {
                let current = directory_link_fact(&fact.path, root)?;
                return Ok(current.sha256 == fact.sha256
                    && current.bytes == fact.bytes
                    && current.modified_ns == fact.modified_ns
                    && current.symlink_target == fact.symlink_target);
            }
            if fs::read_link(&fact.path).ok() != fact.symlink_target {
                return Ok(false);
            }
            let meta = fs::metadata(&fact.path)?;
            let stamp = modified(&meta)?;
            if !meta.is_file() || meta.len() != fact.bytes || stamp != fact.modified_ns {
                return Ok(false);
            }
            if rehash_all || fact.bytes <= 32 * 1024 * 1024 {
                let hash = match cache
                    .hashes
                    .get(&fact.path)
                    .filter(|(size, modified, _)| *size == meta.len() && *modified == stamp)
                {
                    Some((_, _, hash)) => hash.clone(),
                    None => {
                        let verified = file_fact(&fact.path)?;
                        cache.hashes.insert(
                            fact.path.clone(),
                            (
                                verified.bytes,
                                verified.modified_ns,
                                verified.sha256.clone(),
                            ),
                        );
                        verified.sha256
                    }
                };
                return Ok(hash == fact.sha256);
            }
            Ok(true)
        };
        check().unwrap_or(false)
    })
}
pub(crate) fn file_set_hash(value: &Value) -> Option<String> {
    let facts: BTreeMap<String, FileFact> = serde_json::from_value(value.clone()).ok()?;
    if facts.is_empty() {
        return None;
    }
    Some(digest(
        &facts
            .iter()
            .map(|(name, fact)| (name, &fact.sha256, fact.bytes))
            .collect::<Vec<_>>(),
    ))
}
fn active_runtime_current(identity: &Value) -> bool {
    let Some(path) = identity["runtime"]["path"].as_str().map(PathBuf::from) else {
        return false;
    };
    if identity["runtime"]["runtime"] == "ONNX Runtime / Rust ort" {
        return crate::runtime::onnx::OnnxRuntimeManager::new()
            .is_ok_and(|runtime| runtime.matches_library(&path));
    }
    for ancestor in path.ancestors() {
        if let Some(generations) = ancestor
            .parent()
            .filter(|p| p.file_name().is_some_and(|n| n == "generations"))
        {
            let Some(base) = generations.parent() else {
                return false;
            };
            return fs::read(base.join("active.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .is_some_and(|value| {
                    value["generation"].as_str() == ancestor.file_name().and_then(|s| s.to_str())
                });
        }
    }
    true // Fixed-path managed runtimes are rehashed below.
}

pub fn host_identity(hardware: &Value) -> Value {
    json!({"os":hardware["os"],"arch":hardware["arch"],"os_version":hardware["os_version"],
        "host_fingerprint":hardware["host_fingerprint"],"chip":hardware["chip"],"memory_gib":hardware["memory_gib"],
        "gpu_devices":hardware["gpu_devices"].as_array().map(|devices|devices.iter().map(|device|json!({"name":device["name"],"total_vram_bytes":device["total_vram_bytes"]})).collect::<Vec<_>>()).unwrap_or_default()})
}
pub fn same_host(left: &Value, right: &Value) -> bool {
    host_identity(left) == host_identity(right)
}
fn known_policy(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| !text.trim().is_empty() && !text.trim().eq_ignore_ascii_case("unknown"))
}

pub fn settings_known(value: &Value) -> bool {
    value["evidence"].as_str().is_some_and(|v| v != "unknown")
        && value["n_threads"].as_i64().is_some_and(|n| n > 0)
        && known_policy(&value["request_batch_policy"])
        && known_policy(&value["cache_policy"])
        && (value["evidence"] != "live_llama_context_getters"
            || [
                "n_ctx",
                "n_batch",
                "n_ubatch",
                "n_seq_max",
                "n_threads_batch",
            ]
            .iter()
            .all(|key| value[key].as_i64().is_some_and(|n| n > 0)))
}
/// Validate structure before recommendation reads quantiles; damaged records cannot panic.
pub fn measurement_valid(record: &Value) -> bool {
    let Some(samples) = record["raw_samples_ms"]
        .as_array()
        .filter(|v| v.len() >= 10)
    else {
        return false;
    };
    let times: Option<Vec<f64>> = samples
        .iter()
        .map(|v| v.as_f64().filter(|n| n.is_finite() && *n > 0.0))
        .collect();
    let Some(times) = times else {
        return false;
    };
    let (p50, p95) = quantiles(&times);
    record["requested_samples"].as_u64() == Some(samples.len() as u64)
        && record["warmup_results"].as_array().is_some_and(|runs| {
            !runs.is_empty()
                && runs.len() as u64 == record["warmup_count"].as_u64().unwrap_or(0)
                && runs.iter().all(|r| r["ok"] == true)
        })
        && record["warmup_count"] == record["requested_warmup_count"]
        && valid_hash(&record["request_sha256"])
        && record["request_sha256"] == request_hash(&record["request"])
        && record["schema_version"] == SCHEMA_VERSION
        && record["samples"].as_u64() == Some(samples.len() as u64)
        && record["failures"].as_array().is_some_and(|v| v.is_empty())
        && record["warmup_count"].as_u64().is_some_and(|n| n > 0)
        && record["p50_ms"].as_f64() == Some(p50)
        && record["p95_ms"].as_f64() == Some(p95)
        && file_set_hash(&record["execution_identity"]["model_assets"]).as_deref()
            == record["execution_identity"]["model_assets_sha256"].as_str()
        && file_set_hash(&record["execution_identity"]["runtime_assets"]).as_deref()
            == record["execution_identity"]["runtime_assets_sha256"].as_str()
        && record["input_integrity"]["status"]
            .as_str()
            .is_some_and(|status| {
                matches!(
                    status,
                    "verified_no_truncation" | "adapter_rejects_overflow"
                )
            })
        && record["boundary"] == BOUNDARY
        && settings_known(&record["execution_identity"]["execution_settings"])
        && record["execution_identity"]["precision"]
            .as_str()
            .is_some_and(|v| v != "unknown")
        && [
            "model_assets_sha256",
            "runtime_assets_sha256",
            "model_manifest_sha256",
        ]
        .iter()
        .all(|key| valid_hash(&record["execution_identity"][key]))
}
fn valid_hash(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub fn quantiles(times: &[f64]) -> (f64, f64) {
    if times.is_empty() {
        return (f64::NAN, f64::NAN);
    }
    let mut sorted = times.to_vec();
    sorted.sort_by(f64::total_cmp);
    (
        sorted[sorted.len() / 2],
        sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)],
    )
}
pub fn rankable(
    record: &Value,
    model: &str,
    binary: &str,
    hardware: &Hardware,
    device: Device,
) -> bool {
    rankable_cached(
        record,
        model,
        binary,
        hardware,
        device,
        &mut VerificationCache::default(),
    )
}
pub(crate) fn rankable_cached(
    record: &Value,
    model: &str,
    binary: &str,
    hardware: &Hardware,
    device: Device,
    cache: &mut VerificationCache,
) -> bool {
    record["workload_id"] == Workload::Short.label()
        && ModelManifest::for_id(model).is_ok_and(|manifest| {
            budget_record_cached(
                record,
                &manifest,
                binary,
                hardware,
                device,
                &request_hash(&request(model, Workload::Short)),
                cache,
            )
        })
}
pub(crate) fn budget_record_cached(
    record: &Value,
    manifest: &ModelManifest,
    binary: &str,
    hardware: &Hardware,
    device: Device,
    request_sha256: &str,
    cache: &mut VerificationCache,
) -> bool {
    let identity = &record["execution_identity"];
    let model = manifest.id.as_str();
    measurement_valid(record)
        && record["model"] == model
        && record["device"] == device.as_str()
        && record["binary_sha256"] == binary
        && hardware.host_fingerprint.is_some()
        && hardware.memory_gib.is_some()
        && hardware.os_version.is_some()
        && hardware.chip != "unknown"
        && same_host(
            &record["hardware"],
            &serde_json::to_value(hardware).unwrap_or(Value::Null),
        )
        && record["request_sha256"] == request_sha256
        && matches!(
            record["workload_id"].as_str(),
            Some("short-v2" | "long-v2" | "custom-v1")
        )
        && crate::fit_plan::request_endpoint(model, &record["request"])
            .is_ok_and(|endpoint| record["endpoint"] == endpoint)
        && identity["model_manifest_sha256"] == digest(manifest)
        && identity["model_assets"].as_object().is_some_and(|files| {
            files.len() == manifest.assets.len()
                && manifest.assets.iter().all(|asset| {
                    files.get(&asset.name).is_some_and(|fact| {
                        fact["sha256"] == asset.sha256 && fact["bytes"] == asset.size
                    })
                })
        })
        && identity["environment"] == environment()
        && active_runtime_current(identity)
        && facts_current_cached(&identity["model_assets"], false, cache)
        && facts_current_cached(&identity["runtime_assets"], true, cache)
}
pub fn history(cache_dir: &Path) -> Vec<Value> {
    let mut records = Vec::new();
    for directory in [
        cache_dir.join("benchmarks"),
        cache_dir.join("benchmarks/history"),
    ] {
        if let Ok(entries) = fs::read_dir(directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "json")
                    && let Ok(bytes) = fs::read(path)
                    && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
                {
                    records.push(value);
                }
            }
        }
    }
    records
}
/// A deliberately bounded shareable view: no file paths, host fingerprint or raw error text.
pub fn public_summary(record: &Value) -> Value {
    if record["schema_version"] != SCHEMA_VERSION
        || record["model"]
            .as_str()
            .and_then(crate::catalog::binding)
            .is_none()
    {
        return json!({"status":"historical_or_unknown_schema","ranking_eligible":false});
    }
    let settings = &record["execution_identity"]["execution_settings"];
    json!({"schema_version":SCHEMA_VERSION,"model":record["model"],"model_revision":record["model_revision"],
        "binary_sha256":record["binary_sha256"],"device":record["device"],"precision":record["execution_identity"]["precision"],
        "model_assets_sha256":record["execution_identity"]["model_assets_sha256"],"runtime_assets_sha256":record["execution_identity"]["runtime_assets_sha256"],
        "settings":{"n_threads":settings["n_threads"],"n_threads_batch":settings["n_threads_batch"],"n_ctx":settings["n_ctx"],"n_batch":settings["n_batch"],"n_ubatch":settings["n_ubatch"],"parallel_execution":settings["parallel_execution"],"pair_batch_limit":settings["pair_batch_limit"]},
        "hardware":{"os":record["hardware"]["os"],"arch":record["hardware"]["arch"],"os_version":record["hardware"]["os_version"],"chip":record["hardware"]["chip"],"memory_gib":record["hardware"]["memory_gib"]},
        "workload_id":record["workload_id"],"request_sha256":record["request_sha256"],"endpoint":record["endpoint"],"boundary":record["boundary"],
        "warmup_count":record["warmup_count"],"samples":record["samples"],"p50_ms":record["p50_ms"],"p95_ms":record["p95_ms"],
        "failures":record["failures"].as_array().map(|v|v.len()),"input_preservation":record["input_integrity"]["status"],
        "scope":"fixed local workload; no general speed, quality or calibration claim"})
}

fn save(cache_dir: &Path, record: &Value) -> Result<PathBuf> {
    let directory = cache_dir.join("benchmarks/history");
    cache::reject_symlink(&directory)?;
    crate::safe_fs::create_private_dir_all(&directory)?;
    let mut nonce = [0u8; 8];
    getrandom::fill(&mut nonce).map_err(|e| anyhow::anyhow!("benchmark nonce: {e}"))?;
    let path = directory.join(format!(
        "{}-{}.json",
        record["created_unix_nanos"]
            .as_str()
            .context("missing run identity")?,
        hex::encode(nonce)
    ));
    use std::io::Write;
    let mut file = crate::safe_fs::create_new_private(&path)?;
    file.write_all(&serde_json::to_vec_pretty(record)?)?;
    file.sync_all()?;
    Ok(path)
}

pub(crate) fn input_integrity(config: &AppConfig, model: &str, body: &Value) -> Result<Value> {
    crate::worker_sandbox::inference::input_integrity(config, model, body)
}

pub(crate) fn input_integrity_local(
    config: &AppConfig,
    model: &str,
    body: &Value,
) -> Result<Value> {
    let manifest = ModelManifest::for_id(model)?;
    let root = config
        .cache_dir
        .join("models")
        .join(model)
        .join(&manifest.revision);
    if matches!(model, cache::MODEL_ID | cache::TYPED_MODEL_ID) {
        let paths = cache::ModelPaths::from_root(root, manifest);
        let laya = crate::models::laya::LayaModel::load(&paths.tokenizer, &paths.head)?;
        let request: crate::domain::SystemOneRequest = serde_json::from_value(body.clone())?;
        request.validate()?;
        let state = crate::domain::render_state(&request.state)?;
        let state_tokens = laya.tokenizer.encode_without_special_tokens(&state)?.len();
        let mut rows = Vec::new();
        for (id, question) in &request.questions {
            let question = crate::domain::NormalizedQuestion::from_api(id, question)?;
            let head = laya
                .tokenizer
                .encode_without_special_tokens(&format!(
                    "{} question: {}",
                    question.kind.as_str(),
                    question.instructions
                ))?
                .len();
            let mut options = 0;
            for option in &question.option_texts {
                let tokens = laya
                    .tokenizer
                    .encode_without_special_tokens(&format!(" {option}"))?
                    .len();
                if tokens > 48 {
                    bail!("fixed workload would truncate a Laya option; no request sent")
                }
                options += 1 + tokens;
            }
            if options + 16 > laya.config.head_max_len
                || head > laya.config.head_max_len.saturating_sub(options)
                || 4 + head + options + state_tokens > laya.config.max_len
            {
                bail!("fixed workload would truncate Laya state/head; no request sent")
            }
            let actual = laya.tokenizer.build_sequence(
                &request.state,
                &question,
                laya.config.max_len,
                laya.config.head_max_len,
            )?;
            rows.push(actual.ids.len());
        }
        Ok(
            json!({"status":"verified_no_truncation","source":"installed Laya tokenizer/head budgets before HTTP requests","row_tokens":rows}),
        )
    } else if cache::is_native_server(model) {
        crate::models::native_server::input_integrity(&root, body)
    } else if model == cache::GUTSY_CPU_ID {
        crate::service::CommunityService::gutsy_input_integrity(config, root, body)
    } else if cache::is_decider(model) {
        let protocol = crate::runtime::decider::DeciderProtocol::load(&root)?;
        let request = serde_json::from_value(body.clone())?;
        let plan = protocol.plan(&request)?;
        Ok(
            json!({"status":"verified_no_truncation","source":"installed Decider tokenizer and exact strict adapter plan","row_tokens":plan.rows.iter().map(|row|row.ids.len()).collect::<Vec<_>>()}),
        )
    } else if cache::is_coba(model) {
        crate::models::coba::input_integrity(&root, body)
    } else if cache::is_vela(model) {
        crate::models::vela::input_integrity(&root, body)
    } else if cache::is_decima(model) {
        crate::models::decima::input_integrity(&root, model, body)
    } else if cache::is_onnx(model) {
        let mut tokenizer = tokenizers::Tokenizer::from_file(root.join("tokenizer.json"))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        tokenizer
            .with_truncation(None)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        tokenizer.with_padding(None);
        let pairs: Vec<(String, String)> = if body.get("documents").is_some() {
            let request: crate::tasks::RerankRequest = serde_json::from_value(body.clone())?;
            request.validate()?;
            request
                .documents
                .into_iter()
                .map(|doc| (request.query.clone(), doc))
                .collect()
        } else {
            let request: crate::tasks::ClassifyRequest = serde_json::from_value(body.clone())?;
            request.validate()?;
            request
                .labels
                .iter()
                .map(|label| {
                    (
                        request.text.clone(),
                        request.hypothesis_template.replacen("{}", label, 1),
                    )
                })
                .collect()
        };
        let lengths: Vec<usize> = pairs
            .into_iter()
            .map(|(left, right)| {
                tokenizer
                    .encode((left, right), true)
                    .map(|value| value.len())
                    .map_err(|e| anyhow::anyhow!("{e}"))
            })
            .collect::<Result<_>>()?;
        if lengths.iter().any(|n| *n > crate::tasks::MAX_PAIR_TOKENS)
            || lengths.iter().sum::<usize>() > crate::tasks::MAX_REQUEST_TOKENS
        {
            bail!("fixed workload exceeds specialist token bounds; no request sent")
        }
        Ok(
            json!({"status":"verified_no_truncation","source":"installed specialist tokenizer; truncation disabled","pair_tokens":lengths}),
        )
    } else if crate::tasks::capabilities(model).vision_limits.is_some()
        || crate::tasks::capabilities(model)
            .decision_limits
            .is_some_and(|limit| limit.overflow == "rejects overflow")
    {
        Ok(
            json!({"status":"adapter_rejects_overflow","source":"fixed managed worker strict bounds; successful response required"}),
        )
    } else {
        Ok(
            json!({"status":"unknown","source":"exact input preservation has not been verified for this binding"}),
        )
    }
}

fn validate_body(model: &str, body: &Value) -> Result<()> {
    match crate::fit_plan::request_endpoint(model, body)? {
        "/v1/systemone" => {
            crate::domain::validate_request_fields(body)?;
            let request: crate::domain::SystemOneRequest = serde_json::from_value(body.clone())?;
            request.validate()?;
        }
        "/v1/rerank" => {
            let request: crate::tasks::RerankRequest = serde_json::from_value(body.clone())?;
            request.validate()?;
        }
        "/v1/classify" => {
            let request: crate::tasks::ClassifyRequest = serde_json::from_value(body.clone())?;
            request.validate()?;
        }
        "/v1/extract" => {
            let request: crate::tasks::ExtractRequest = serde_json::from_value(body.clone())?;
            request.validate()?;
        }
        // Vision has its own strict adapter, including input-integrity checks below.
        "/v1/vision/choice" => {
            let request: crate::tasks::VisionChoiceRequest = serde_json::from_value(body.clone())?;
            request.validate()?;
        }
        _ => bail!("benchmark endpoint is unsupported"),
    }
    Ok(())
}
pub(crate) fn validate_extract_response(body: &Value, value: &Value) -> Result<()> {
    let request: crate::tasks::ExtractRequest = serde_json::from_value(body.clone())?;
    let response: crate::tasks::ExtractResponse = serde_json::from_value(value.clone())?;
    let chars = request.state.chars().collect::<Vec<_>>();
    if response.spans.len() + response.sets.len() != request.questions.len()
        || response.thresholds.len() != request.questions.len()
        || response.over.len() != request.questions.len()
    {
        bail!("extraction response question count differs")
    }
    let valid_probability = |p: f64| p.is_finite() && (0.0..=1.0).contains(&p);
    for (id, q) in &request.questions {
        if response.over.get(id).map(String::as_str) != Some("state")
            || !response
                .thresholds
                .get(id)
                .is_some_and(|p| valid_probability(*p))
        {
            bail!("extraction threshold or offset target differs")
        }
        match q.kind {
            crate::tasks::ExtractKind::Span => {
                let spans = response
                    .spans
                    .get(id)
                    .context("missing extraction span answer")?;
                for span in spans {
                    if !q.criteria.contains_key(&span.label)
                        || !valid_probability(span.probability)
                        || span.start >= span.end
                        || span.end > chars.len()
                        || chars[span.start..span.end].iter().collect::<String>() != span.text
                    {
                        bail!(
                            "extraction span label, probability, codepoint offsets or source text differs"
                        )
                    }
                }
            }
            crate::tasks::ExtractKind::Set => {
                let set = response
                    .sets
                    .get(id)
                    .context("missing extraction set answer")?;
                if set.probabilities.len() != q.criteria.len()
                    || q.criteria.keys().any(|label| {
                        !set.probabilities
                            .get(label)
                            .is_some_and(|p| valid_probability(*p))
                    })
                    || set
                        .selected
                        .iter()
                        .any(|label| !q.criteria.contains_key(label))
                    || set
                        .selected
                        .iter()
                        .collect::<std::collections::HashSet<_>>()
                        .len()
                        != set.selected.len()
                {
                    bail!("extraction set labels or probabilities differ")
                }
            }
        }
    }
    Ok(())
}
async fn probe(
    client: &crate::auth::Client,
    port: u16,
    model: &str,
    endpoint: &str,
    body: &Value,
) -> Result<Value> {
    let response = client
        .post(format!("https://127.0.0.1:{port}{}", endpoint))
        .json(body)
        .send()
        .await?;
    let status = response.status();
    let value: Value = response.json().await?;
    if !status.is_success() {
        bail!("HTTP {status}: {value}")
    }
    if value["model"] != model {
        bail!("response model differs")
    }
    if endpoint == "/v1/extract" {
        validate_extract_response(body, &value)?;
        return Ok(value);
    }
    if body.get("questions").is_some()
        && value["answers"].as_object().map(|a| a.len())
            != body["questions"].as_object().map(|a| a.len())
    {
        bail!("response does not contain every question")
    }
    let expected_results = body
        .get("documents")
        .and_then(Value::as_array)
        .map(|v| {
            body["top_n"]
                .as_u64()
                .map(|n| n as usize)
                .unwrap_or(v.len())
        })
        .or_else(|| body.get("labels").and_then(Value::as_array).map(Vec::len));
    if expected_results.is_some_and(|expected| {
        value["results"]
            .as_array()
            .is_none_or(|v| v.len() != expected)
    }) {
        bail!("specialist result count differs")
    }

    if body.get("image").is_some() && value["choice"]["index"].as_u64().is_none() {
        bail!("vision result contract differs")
    }
    Ok(value)
}
pub async fn run(
    config: &AppConfig,
    iterations: usize,
    warmups: usize,
    workload: Workload,
) -> Result<()> {
    run_with_request(config, iterations, warmups, workload, None, false).await
}
pub async fn run_with_request(
    config: &AppConfig,
    iterations: usize,
    warmups: usize,
    workload: Workload,
    custom: Option<Value>,
    as_json: bool,
) -> Result<()> {
    let _lock = crate::operation::OperationLock::acquire(&config.cache_dir)?;
    if iterations < 2 || warmups == 0 {
        bail!("bench requires at least two timed requests and one explicit warmup")
    }
    let state = crate::application::read_server(&config.cache_dir.join("server.json"))?
        .context("start the model with decfit up before benchmarking")?;
    // Check the recorded device and policy, even if the command uses defaults.
    crate::diagnostics::binding_device_runtime_admission_for(
        std::env::consts::OS,
        &state.model,
        &state.device,
        state.isolation,
    )?;
    if !crate::application::owned_process(&state, &config.cache_dir)? {
        bail!("recorded server is not owned and running")
    }
    let binary = crate::application::executable_sha256()?;
    if state.binary_sha256.as_deref() != Some(&binary) {
        bail!("running server uses another build; run decfit up")
    }
    let health = crate::application::healthy(&config.cache_dir, state.port, &state.model).await?;
    let device = health["runtime"]["backend"].as_str().unwrap_or("unknown");
    let actual = identity(config, &state.model, &health);
    let (execution_identity, identity_error) = match actual {
        Ok(value) => (value, None),
        Err(error) => (Value::Null, Some(format!("{error:#}"))),
    };
    let custom_request = custom.is_some();
    let mut body = custom.unwrap_or_else(|| request(&state.model, workload));
    if body
        .get("model")
        .is_some_and(|id| id != &json!(state.model))
    {
        bail!("custom request model differs from the running service")
    }
    body["model"] = json!(state.model);
    validate_body(&state.model, &body)?;
    let endpoint = crate::fit_plan::request_endpoint(&state.model, &body)?;
    let workload_id = if custom_request {
        "custom-v1"
    } else {
        workload.label()
    };
    let input_check = input_integrity(config, &state.model, &body);
    let (input_integrity, input_error) = match input_check {
        Ok(value) => (value, None),
        Err(error) => (json!({"status":"failed"}), Some(format!("{error:#}"))),
    };
    let client =
        crate::auth::client(&config.cache_dir, state.port, Duration::from_secs(180)).await?;
    let mut warmup_results = Vec::new();
    let mut failures = Vec::new();
    if let Some(error) = input_error {
        failures.push(json!({"phase":"input_preflight","error":error}));
    }
    let mut samples = Vec::new();
    let mut responses = Vec::new();
    for index in 0..if failures.is_empty() { warmups } else { 0 } {
        let started = Instant::now();
        match probe(&client, state.port, &state.model, endpoint,&body).await {
            Ok(_) => warmup_results.push(json!({"index":index,"ok":true,"elapsed_ms":started.elapsed().as_secs_f64()*1000.0})),
            Err(e) => {
                failures.push(json!({"phase":"warmup","index":index,"elapsed_ms":started.elapsed().as_secs_f64()*1000.0,"error":format!("{e:#}")}));
                break;
            }
        }
    }
    let resource_start = crate::resources::Collector::start(
        state.pid,
        state.created_time,
        &state.executable,
        &state.model,
    );
    #[cfg(target_os = "linux")]
    let resource_start = resource_start.and_then(|mut collector| {
        if cache::is_linux_community(&state.model) {
            let mut actual = config.clone();
            actual.model = state.model.clone();
            let manager = crate::runtime::community::CommunityRuntimeManager::new(&actual)?;
            collector.include_managed_python(
                &manager.python_path(),
                &manager.worker_path(),
                &crate::cache::CacheManager::new(&actual)?.model_root(&actual.model)?,
                &actual.model,
            )?;
        }
        Ok(collector)
    });
    let (mut collector, resource_error) = match resource_start {
        Ok(collector) => (Some(collector), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    if failures.is_empty() {
        for index in 0..iterations {
            if let Some(collector) = &mut collector {
                collector.sample();
            }
            let start = Instant::now();
            let response = probe(&client, state.port, &state.model, endpoint, &body).await;
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            if let Some(collector) = &mut collector {
                collector.sample();
            }
            match response {
                Ok(value) => {
                    samples.push(elapsed);
                    responses.push(json!({"index":index,"usage":value["usage"],"response_sha256":digest(&value)}));
                }
                Err(e) => {
                    failures.push(json!({"phase":"timed","index":index,"elapsed_ms":elapsed,"error":format!("{e:#}")}));
                    break;
                }
            }
        }
    }
    let end = crate::application::read_server(&config.cache_dir.join("server.json"))
        .ok()
        .flatten();
    let ending = crate::application::healthy(&config.cache_dir, state.port, &state.model).await;
    if !end.is_some_and(|v| {
        v.pid == state.pid
            && v.created_time == state.created_time
            && v.binary_sha256 == state.binary_sha256
    }) || ending.as_ref().is_ok_and(|v| {
        v["runtime"] != health["runtime"] || v["execution_settings"] != health["execution_settings"]
    }) || ending.is_err()
    {
        failures
            .push(json!({"phase":"postflight","error":"service or execution identity changed"}));
    }
    let (p50, p95) = quantiles(&samples);
    let record = json!({"schema_version":SCHEMA_VERSION,"created_unix_nanos":SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos().to_string(),
        "model":state.model,"model_revision":ModelManifest::for_id(&state.model)?.revision,"binary_sha256":binary,
        "hardware":crate::hardware::detect(&config.cache_dir),"device":device,"execution_identity":execution_identity,"identity_error":identity_error,
        "workload_id":workload_id,"request":body,"request_sha256":request_hash(&body),"endpoint":endpoint,"boundary":BOUNDARY,
        "warmup_count":warmup_results.len(),"requested_warmup_count":warmups,"warmup_results":warmup_results,"requested_samples":iterations,"samples":samples.len(),"raw_samples_ms":samples,"p50_ms":p50,"p95_ms":p95,
        "responses":responses,"failures":failures,"queue_conditions":{"client_concurrency":1,"external_concurrency":"unknown","server_before":health.get("batching"),"server_after":ending.as_ref().ok().and_then(|v|v.get("batching"))},
        "resource_observations":collector.map(|v|v.finish()).unwrap_or_else(||json!({"status":"unknown","reason":resource_error})),
        "input_integrity":input_integrity,
        "input_policy":"exact supplied or fixed workload; adapter/tokenizer bounds checked before requests; unknown preservation cannot rank",
        "capabilities":crate::tasks::capabilities(&state.model),
        "deployment_timings":deployment_timings(state.operation_log.as_deref()),
        "installation_download_ms":null,"model_load_ms":null,"first_successful_inference_ms":null,
        "evidence_scope":"local regression measurement; no general speed, representative quality, calibrated probability, exclusive peak memory or cold-OS claim"});
    let path = save(&config.cache_dir, &record)?;
    if as_json {
        println!(
            "{}",
            json!({"saved_record":path,"result":public_summary(&record)})
        );
    } else {
        if record["samples"].as_u64().unwrap_or(0) > 0 {
            println!(
                "Warm HTTP P50 {p50:.2} ms; P95 {p95:.2} ms. Installation, load and startup validation have separate boundaries."
            );
        }
        println!(
            "Saved {} ({} timed, {} warmups, {}; execution evidence {}).",
            path.display(),
            record["samples"],
            record["warmup_count"],
            workload_id,
            if measurement_valid(&record) {
                "complete"
            } else {
                "unknown or ineligible"
            }
        );
    }
    if !record["failures"].as_array().is_some_and(|v| v.is_empty()) {
        bail!("benchmark failed; raw evidence was saved")
    }
    Ok(())
}
