//! Local metadata discovery. This module never launches a provider or connects
//! to an endpoint. A cache entry is not an accepted DecFit installation.
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

const ENTRY_LIMIT: usize = 128;

fn binary_in_path(name: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) && !name.ends_with(".exe") {
        vec![format!("{name}.exe"), name.to_owned()]
    } else {
        vec![name.to_owned()]
    };
    std::env::var_os("PATH").and_then(|value| {
        std::env::split_paths(&value).find_map(|directory| {
            names
                .iter()
                .map(|name| directory.join(name))
                .find(|path| path.is_file())
        })
    })
}

fn inspect_directory(kind: &str, directory: &Path) -> Value {
    let base = json!({"kind":kind,"path":directory,"installable":false,"inference_verified":false});
    let mut report = base;
    match std::fs::symlink_metadata(directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            report["status"] = json!("absent");
        }
        Err(error) => {
            report["status"] = json!("unknown");
            report["reason"] = json!(error.to_string());
        }
        Ok(metadata) if metadata.file_type().is_symlink() => {
            report["status"] = json!("symlink_not_followed");
        }
        Ok(metadata) if !metadata.is_dir() => {
            report["status"] = json!("not_a_directory");
        }
        Ok(_) => {
            match std::fs::read_dir(directory) {
                Err(error) => {
                    report["status"] = json!("unknown");
                    report["reason"] = json!(error.to_string());
                }
                Ok(entries) => {
                    let mut names = BTreeSet::new();
                    let mut links = 0usize;
                    let mut truncated = false;
                    let mut errors = 0usize;
                    // Inspect one directory level only. Do not traverse model
                    // payloads, snapshot links, configuration files or tokens.
                    for (index, entry) in entries.enumerate() {
                        if index == ENTRY_LIMIT {
                            truncated = true;
                            break;
                        }
                        match entry {
                            Ok(entry) => match entry.file_type() {
                                Ok(file_type) if file_type.is_symlink() => links += 1,
                                Ok(_) => {
                                    names.insert(entry.file_name().to_string_lossy().into_owned());
                                }
                                Err(_) => errors += 1,
                            },
                            Err(_) => errors += 1,
                        }
                    }
                    report["status"] = json!(if errors > 0 { "partial" } else { "observed" });
                    report["entries"] = json!(names);
                    report["entry_limit"] = json!(ENTRY_LIMIT);
                    report["truncated"] = json!(truncated);
                    report["links_not_followed"] = json!(links);
                    report["entry_errors"] = json!(errors);
                }
            }
        }
    }
    report
}

/// Read PATH and known local cache-directory metadata. No user configuration,
/// model payload or environment secret is read. Results can contain local paths.
pub fn discover(cache_dir: &Path) -> Value {
    let mut roots: Vec<(String, PathBuf)> =
        vec![("decfit_models".into(), cache_dir.join("models"))];
    if let Some(base) = directories::BaseDirs::new() {
        let home = base.home_dir();
        let ollama = std::env::var_os("OLLAMA_MODELS")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".ollama/models"));
        roots.push(("ollama_models".into(), ollama));
        let hub = std::env::var_os("HF_HUB_CACHE")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HF_HOME").map(|v| PathBuf::from(v).join("hub")))
            .unwrap_or_else(|| home.join(".cache/huggingface/hub"));
        roots.push(("huggingface_hub".into(), hub));
        roots.push(("llama_cpp_cache".into(), home.join(".cache/llama.cpp")));
        roots.push(("mlx_cache".into(), home.join(".cache/mlx")));
    }
    let mut seen = BTreeSet::new();
    let caches: Vec<_> = roots
        .into_iter()
        .filter(|(_, path)| seen.insert(path.clone()))
        .map(|(kind, path)| inspect_directory(&kind, &path))
        .collect();
    let providers: Vec<_> = ["ollama","llama-server","mlx_lm.server"].into_iter().map(|name| {
        let path = binary_in_path(name);
        json!({"name":name,"binary_found":path.is_some(),"path":path,"version":null,
            "endpoint_reachable":null,"decision_api_verified":false,"device_verified":false,
            "scope":"PATH file metadata only; executable was not run; no server was started or queried"})
    }).collect();
    json!({"schema_version":1,"read_only":true,"network_contacted":false,"process_started":false,
        "foreign_cache_modified":false,"contains_local_paths":true,"providers":providers,"caches":caches,
        "scope":"bounded local metadata discovery; no credentials, manifests, model payloads or provider APIs read; cached assets are not installable or equivalent until fixed identity and task/device acceptance pass",
        "next_action":"Use an integrated DecFit binding for managed deployment. Treat discovered provider/cache entries as references, not accepted inference routes."})
}
