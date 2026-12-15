//! Compile-time identity for ordinary stale-build detection, not builder authentication.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn safe(name: &str) -> bool {
    !name.is_empty()
        && name.split('/').all(|p| {
            !p.is_empty()
                && p != "."
                && p != ".."
                && p.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        })
}
fn checked(root: &Path, name: &str) -> PathBuf {
    assert!(safe(name), "Unsafe product input path");
    let mut path = root.to_path_buf();
    for part in name.split('/') {
        path.push(part);
        let meta = fs::symlink_metadata(&path).expect("Product input is missing");
        assert!(
            !meta.file_type().is_symlink(),
            "Product input must not be a link"
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            assert_eq!(
                meta.file_attributes() & 0x400,
                0,
                "Product input must not be a reparse point"
            );
        }
    }
    path
}
fn visit(
    root: &Path,
    name: &str,
    excluded: &[String],
    files: &mut BTreeMap<String, String>,
    explicit: bool,
) {
    let path = checked(root, name);
    let meta = fs::symlink_metadata(&path).unwrap();
    assert!(
        meta.is_dir() || meta.is_file(),
        "Product input must be regular"
    );
    assert!(
        !explicit || meta.is_file(),
        "Explicit product input must be a regular file"
    );
    if !explicit
        && excluded
            .iter()
            .any(|e| name == e || name.starts_with(&(e.clone() + "/")))
    {
        return;
    }
    if meta.is_dir() {
        for entry in fs::read_dir(&path).unwrap() {
            let entry = entry.unwrap();
            let child = entry
                .file_name()
                .into_string()
                .expect("Product input path must be UTF-8");
            assert_ne!(child, ".git", "Nested Git repository is not supported");
            visit(root, &format!("{name}/{child}"), excluded, files, false);
        }
    } else {
        let leaf = path.file_name().unwrap().to_str().unwrap();
        let data = fs::read(&path).unwrap();
        if !explicit
            && (leaf == ".DS_Store"
                || (leaf.ends_with(".pyc") && name.split('/').any(|p| p == "__pycache__"))
                || (leaf.starts_with("._") && data.starts_with(&[0, 5, 22, 7])))
        {
            return;
        }
        files.insert(name.to_owned(), hash(&data));
    }
}
fn git(root: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") || name == "GCM_INTERACTIVE" {
            cmd.env_remove(name);
        }
    }
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    let output = cmd
        .args([
            "--no-replace-objects",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=",
            "-c",
            "credential.helper=",
            "-C",
        ])
        .arg(root)
        .args(args)
        .output()
        .expect("Git is required for a maintainer checkout build");
    assert!(
        output.status.success(),
        "Cannot read build source origin; exports need a verified frozen source inventory"
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
fn origin(root: &Path, files: &BTreeMap<String, String>, watch_origin: bool) -> Value {
    if root.join("frozen-source-files.json").exists() {
        if watch_origin {
            for name in ["frozen-source-files.json", "frozen-source-origin.json"] {
                println!("cargo:rerun-if-changed={name}");
            }
        }
        let raw = fs::read(checked(root, "frozen-source-files.json")).unwrap();
        let record: Value =
            serde_json::from_slice(&fs::read(checked(root, "frozen-source-origin.json")).unwrap())
                .unwrap();
        assert_eq!(
            record["source_files_manifest_sha256"],
            hash(&raw),
            "Frozen source inventory hash differs"
        );
        let inventory: BTreeMap<String, String> = serde_json::from_slice(&raw).unwrap();
        for (name, expected) in &inventory {
            assert_eq!(
                &hash(&fs::read(checked(root, name)).unwrap()),
                expected,
                "Frozen source bytes differ"
            );
        }
        for (name, expected) in files {
            assert_eq!(
                inventory.get(name),
                Some(expected),
                "Frozen export omits product inputs"
            );
        }
        let commit = record["base_commit"].as_str().unwrap();
        assert!(
            commit.len() == 40
                && commit
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "Invalid export base commit"
        );
        json!({"kind":"verified-export", "source_commit":commit, "source_snapshot_sha256":hash(&raw)})
    } else {
        assert_eq!(
            Path::new(&git(root, &["rev-parse", "--show-toplevel"]))
                .canonicalize()
                .unwrap(),
            root,
            "Exported source needs its own frozen origin"
        );
        let commit = git(root, &["rev-parse", "HEAD"]);
        assert!(
            commit.len() == 40
                && commit
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "Invalid source commit"
        );
        if watch_origin {
            for item in ["HEAD", "index"] {
                println!(
                    "cargo:rerun-if-changed={}",
                    git(root, &["rev-parse", "--git-path", item])
                );
            }
            let reference = git(root, &["rev-parse", "--symbolic-full-name", "HEAD"]);
            if reference.starts_with("refs/") {
                println!(
                    "cargo:rerun-if-changed={}",
                    git(root, &["rev-parse", "--git-path", &reference])
                );
            }
        }
        json!({"kind":"git", "source_commit":commit})
    }
}
fn strings(spec: &Value, key: &str) -> Vec<String> {
    spec[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect()
}
fn tool_identity(variable: &str, tool: &str) -> (String, Value) {
    // Read the tool Cargo actually selected. Do not embed its path, environment,
    // diagnostics, or Cargo's optional library/OS details in the public frame.
    println!("cargo:rerun-if-env-changed={variable}");
    let mut child = Command::new(env::var_os(variable).expect("Missing build tool"))
        .arg("-vV")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("Cannot read build tool identity");
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .take(4097)
        .read_to_end(&mut bytes)
        .expect("Cannot read build tool version output");
    if bytes.len() > 4096 {
        let _ = child.kill();
        let _ = child.wait();
        panic!("Build tool version output is too large");
    }
    assert!(
        child.wait().expect("Cannot wait for build tool").success(),
        "Build tool version query failed"
    );
    let output = String::from_utf8(bytes).expect("Build tool version must be UTF-8");
    let mut lines = output.lines();
    let first = lines.next().expect("Missing build tool version");
    assert!(
        first.len() <= 256
            && first.starts_with(&format!("{tool} "))
            && first
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" .()-+".contains(&c)),
        "Invalid public build tool version"
    );
    let mut fields = BTreeMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(": ") {
            if ["release", "commit-hash", "host"].contains(&key) {
                assert!(
                    fields.insert(key, value).is_none(),
                    "Duplicate public build tool field"
                );
            }
        }
    }
    let release = fields.get("release").expect("Missing build tool release");
    let commit = fields
        .get("commit-hash")
        .expect("Missing build tool commit");
    let host = fields.get("host").expect("Missing build tool host");
    assert!(
        !release.is_empty()
            && release.len() <= 64
            && release
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
            && first.split_whitespace().nth(1) == Some(*release),
        "Invalid public build tool release"
    );
    assert!(
        *commit == "unknown"
            || (commit.len() == 40
                && commit
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())),
        "Invalid public build tool commit"
    );
    assert!(
        !host.is_empty()
            && host.len() <= 128
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)),
        "Invalid public build tool host"
    );
    (
        format!("{first}\ncommit-hash: {commit}\nhost: {host}\nrelease: {release}"),
        json!({"release":release, "commit_hash":commit, "host":host}),
    )
}
fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .canonicalize()
        .unwrap();
    let spec: Value =
        serde_json::from_slice(&fs::read(root.join("product-source-inputs.json")).unwrap())
            .unwrap();
    assert!(matches!(spec["schema_version"].as_u64(), Some(1 | 2)));
    let version = spec["schema_version"].as_u64().unwrap();
    let target = env::var("TARGET").unwrap();
    let mut excluded = strings(&spec, "exclude_subtrees");
    if version == 2 {
        assert!(
            spec["target_exclude_subtrees"].is_object(),
            "Target input scope is missing"
        );
        if let Some(paths) = spec["target_exclude_subtrees"].get(&target) {
            excluded.extend(
                paths
                    .as_array()
                    .expect("Invalid target paths")
                    .iter()
                    .map(|p| {
                        let name = p.as_str().expect("Invalid target path");
                        assert!(safe(name), "Unsafe target path");
                        name.to_owned()
                    }),
            );
        }
    }
    let mut files = BTreeMap::new();
    for (name, explicit) in strings(&spec, "roots")
        .into_iter()
        .map(|name| (name, false))
        .chain(strings(&spec, "files").into_iter().map(|name| (name, true)))
        .chain(
            strings(&spec, "optional_files")
                .into_iter()
                .map(|name| (name, true)),
        )
    {
        if root.join(&name).exists() {
            visit(&root, &name, &excluded, &mut files, explicit);
        } else {
            assert!(
                strings(&spec, "roots").contains(&name)
                    || strings(&spec, "optional_files").contains(&name),
                "Required product input is missing"
            );
        }
    }
    // Watch declared regular inputs. A changed module/include declaration brings
    // its new dependency into the next map; excluded platform trees are not
    // recursive Cargo watches of the current product target.
    for name in files.keys() {
        println!("cargo:rerun-if-changed={name}");
    }
    for name in strings(&spec, "optional_files") {
        println!("cargo:rerun-if-changed={name}");
    }
    let (rustc, _) = tool_identity("RUSTC", "rustc");
    let (_, cargo) = tool_identity("CARGO", "cargo");
    let features: Vec<_> = env::vars()
        .filter_map(|(name, _)| name.strip_prefix("CARGO_FEATURE_").map(str::to_owned))
        .collect();
    let mut features = features;
    features.sort();
    let mut record = json!({"schema_version":version, "contract":if version == 2 {"decfit-target-source-v2"} else {"decfit-product-source-v1"}, "version":env::var("CARGO_PKG_VERSION").unwrap(),
        "product_source_files_sha256": hash(&serde_json::to_vec(&files).unwrap()), "product_source_files":files,
        "origin":origin(&root, &files, version == 1), "build":{"target":env::var("TARGET").unwrap(), "host":env::var("HOST").unwrap(),
        "profile":env::var("PROFILE").unwrap(), "opt_level":env::var("OPT_LEVEL").unwrap(), "debug":env::var("DEBUG").unwrap(),
        "features":features, "rustc":rustc, "cargo":cargo,
        "rustflags_sha256":hash(env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default().as_bytes())}});
    if version == 2 {
        record["source_scope"] = json!("conservative-target-product");
    }
    let raw = serde_json::to_vec(&record).unwrap();
    assert!(raw.len() <= 512 * 1024, "Build identity is too large");
    let mut blob = b"DECFIT_COMPILED_SOURCE_V1\0".to_vec();
    let start = blob.len() + 4;
    blob.extend_from_slice(&(raw.len() as u32).to_be_bytes());
    blob.extend_from_slice(&raw);
    blob.extend_from_slice(b"\0DECFIT_COMPILED_SOURCE_END\0");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("compiled-source.bin"), blob).unwrap();
    fs::write(
        out.join("compiled-source-range.rs"),
        format!(
            "const JSON_START: usize = {start};\nconst JSON_SIZE: usize = {};\n",
            raw.len()
        ),
    )
    .unwrap();
}
