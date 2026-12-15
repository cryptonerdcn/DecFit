//! Environments stay at their final path. Activation moves a small private file.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const SCHEMA_VERSION: u32 = 3;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct PythonInventory {
    executable: String,
    files: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Integrity {
    schema_version: u32,
    files: BTreeMap<String, String>,
    managed_python: Option<PythonInventory>,
}

pub fn path(root: &Path, inputs: &[&str]) -> PathBuf {
    let mut digest = Sha256::new();
    // Keep old environments intact, but never admit their incomplete receipts.
    digest.update(b"decfit-runtime-integrity-v3\0");
    for input in inputs {
        digest.update((input.len() as u64).to_le_bytes());
        digest.update(input.as_bytes());
    }
    root.join("generations")
        .join(hex::encode(digest.finalize()))
}

/// Resolve only activations derived from this exact input identity. A repair
/// gets a new path so old interpreters and environments remain untouched.
pub fn resolve(base: &Path, expected: &Path) -> PathBuf {
    let Some(key) = expected.file_name().and_then(|s| s.to_str()) else {
        return expected.to_owned();
    };
    if let Ok(bytes) = crate::safe_fs::read_private(&base.join("active.json"))
        && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && let Some(id) = value["generation"].as_str()
        && (id == key
            || id
                .strip_prefix(&format!("{key}-repair-"))
                .is_some_and(|suffix| {
                    suffix.len() == 64 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
                }))
    {
        return base.join("generations").join(id);
    }
    expected.to_owned()
}

pub fn fresh(expected: &Path) -> Result<PathBuf> {
    let name = expected
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid generation identity")?;
    let key = name
        .split("-repair-")
        .next()
        .context("invalid generation identity")?;
    Ok(expected.with_file_name(format!("{key}-repair-{}", crate::auth::random_token()?)))
}

fn base(generation: &Path) -> Result<&Path> {
    let generations = generation
        .parent()
        .context("runtime generation has no parent")?;
    ensure!(
        generations.file_name() == Some(std::ffi::OsStr::new("generations")),
        "runtime generation is outside its managed directory"
    );
    generations
        .parent()
        .context("runtime generations have no base")
}

fn inventory(
    root: &Path,
    directory: &Path,
    external: Option<&Path>,
    skip_receipt: bool,
    files: &mut BTreeMap<String, String>,
    digests: &mut ContentDigests,
) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if skip_receipt && path == root.join("integrity.json") {
            continue;
        }
        let meta = fs::symlink_metadata(&path)?;
        let name = path
            .strip_prefix(root)?
            .to_string_lossy()
            .replace('\\', "/");
        let value = if meta.file_type().is_symlink() {
            let target = fs::read_link(&path)?;
            let resolved = path
                .canonicalize()
                .context("runtime link has no valid target")?;
            ensure!(
                resolved.starts_with(root) || external.is_some_and(|p| resolved.starts_with(p)),
                "runtime link escapes its managed inventory"
            );
            if let Some(managed) = external
                && path.starts_with(managed)
            {
                ensure!(
                    resolved.starts_with(managed),
                    "Python link escapes its managed installation"
                );
            }
            let identity = if resolved.is_file() {
                content_digest(&resolved, digests)?
            } else if resolved.is_dir() {
                // Its contents are covered at the canonical in-tree location.
                "directory".into()
            } else {
                bail!("runtime link points to a special file");
            };
            format!("link:{}:{identity}", target.display())
        } else if meta.is_dir() {
            inventory(root, &path, external, skip_receipt, files, digests)?;
            continue;
        } else if meta.is_file() {
            content_digest(&path, digests)?
        } else {
            bail!("runtime inventory contains a special file");
        };
        let identity = value.rsplit(':').next().unwrap_or(&value);
        if identity.len() == 64 {
            crate::security_policy::check_digest(identity)?;
        }
        files.insert(name, value);
    }
    Ok(())
}

/// File aliases within one inventory share their content read. This table is
/// discarded after the walk; it is not a metadata-based persistent trust cache.
#[derive(Default)]
struct ContentDigests {
    files: BTreeMap<PathBuf, String>,
    reads: usize,
}

fn content_digest(path: &Path, digests: &mut ContentDigests) -> Result<String> {
    let canonical = path.canonicalize()?;
    if let Some(digest) = digests.files.get(&canonical) {
        return Ok(digest.clone());
    }
    digests.reads += 1;
    let digest = crate::integrity::file_sha256(&canonical)?;
    digests.files.insert(canonical, digest.clone());
    Ok(digest)
}

fn current(generation: &Path) -> Result<Integrity> {
    current_with_read_count(generation).map(|(integrity, _)| integrity)
}

fn current_with_read_count(generation: &Path) -> Result<(Integrity, usize)> {
    crate::cache::reject_symlink(generation)?;
    let generation = generation.canonicalize()?;
    let managed_python = if generation.join("venv").exists() {
        let managed = super::python::installation_root(&generation)?;
        crate::cache::reject_symlink(managed.parent().context("managed Python has no parent")?)?;
        crate::cache::reject_symlink(&managed)?;
        let managed = managed
            .canonicalize()
            .context("managed interpreter installation is missing")?;
        ensure!(
            managed.starts_with(&generation),
            "managed Python is outside its generation"
        );
        let executable = generation
            .join("venv/bin/python")
            .canonicalize()
            .context("managed environment interpreter is missing")?;
        ensure!(
            executable == managed.join("bin/python3.12").canonicalize()? && executable.is_file(),
            "environment interpreter is outside its managed installation"
        );
        Some((managed, executable))
    } else {
        None
    };
    let mut files = BTreeMap::new();
    let mut digests = ContentDigests::default();
    inventory(
        &generation,
        &generation,
        managed_python.as_ref().map(|(p, _)| p.as_path()),
        true,
        &mut files,
        &mut digests,
    )?;
    ensure!(!files.is_empty(), "cannot activate an empty runtime");
    let managed_python = managed_python
        .map(|(managed, executable)| -> Result<PythonInventory> {
            let prefix = format!(
                "{}/",
                managed
                    .strip_prefix(&generation)?
                    .to_string_lossy()
                    .replace('\\', "/")
            );
            let python_files: BTreeMap<_, _> = files
                .iter()
                .filter_map(|(name, digest)| {
                    name.strip_prefix(&prefix)
                        .map(|relative| (relative.to_owned(), digest.clone()))
                })
                .collect();
            ensure!(
                !python_files.is_empty(),
                "managed interpreter inventory is empty"
            );
            let executable = executable
                .strip_prefix(&managed)?
                .to_string_lossy()
                .replace('\\', "/");
            ensure!(
                python_files.contains_key(&executable),
                "interpreter executable is absent from its inventory"
            );
            Ok(PythonInventory {
                executable,
                files: python_files,
            })
        })
        .transpose()?;
    Ok((
        Integrity {
            schema_version: SCHEMA_VERSION,
            files,
            managed_python,
        },
        digests.reads,
    ))
}

fn receipt(root: &Path) -> Result<Option<Integrity>> {
    let bytes = match crate::safe_fs::read_private(&root.join("integrity.json")) {
        Ok(bytes) => bytes,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    Ok(serde_json::from_slice::<Integrity>(&bytes)
        .ok()
        .filter(|r| r.schema_version == SCHEMA_VERSION))
}

/// A content-verified view for one startup operation. Callers pass it to the
/// next step rather than re-reading every file. It is not stored on disk.
pub struct VerifiedGeneration {
    root: PathBuf,
    integrity: Integrity,
}
impl VerifiedGeneration {
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn verify_environment(&self, python: &Path) -> Result<()> {
        super::python::verify_environment_inventory(&self.root, python, &self.integrity.files)
    }
}

pub fn verify(root: &Path) -> Result<Option<VerifiedGeneration>> {
    let Some(expected) = receipt(root)? else {
        return Ok(None);
    };
    let actual = current(root)?;
    Ok((expected == actual).then(|| VerifiedGeneration {
        root: root.to_owned(),
        integrity: actual,
    }))
}

/// Verify the generation and its complete managed interpreter before evidence use.
pub fn verified_files(root: &Path) -> Result<Option<BTreeMap<String, String>>> {
    Ok(verify(root)?.map(|verified| verified.integrity.files))
}

pub fn managed_python_root(generation: &Path) -> Result<Option<PathBuf>> {
    Ok(receipt(generation)?
        .and_then(|r| r.managed_python)
        .map(|_| super::python::installation_root(generation))
        .transpose()?)
}

pub fn valid(root: &Path) -> Result<bool> {
    valid_required(root, "venv/bin/python")
}

pub fn valid_required(root: &Path, required: &str) -> Result<bool> {
    Ok(verified_files(root)?.is_some() && root.join(required).is_file())
}

pub fn activate(base: &Path, generation: &Path) -> Result<()> {
    activate_verified(base, generation).map(|_| ())
}

pub fn activate_verified(base: &Path, generation: &Path) -> Result<VerifiedGeneration> {
    crate::safe_fs::create_private_dir_all(base)?;
    crate::safe_fs::create_private_dir_all(generation)?;
    let integrity = current(generation)?;
    crate::cache::atomic_write(
        &generation.join("integrity.json"),
        &serde_json::to_vec(&integrity)?,
    )?;
    let id = generation
        .file_name()
        .context("missing generation identity")?;
    crate::cache::atomic_write(
        &base.join("active.json"),
        &serde_json::to_vec(&serde_json::json!({"generation": id.to_string_lossy()}))?,
    )?;
    Ok(VerifiedGeneration {
        root: generation.to_owned(),
        integrity,
    })
}

pub fn selected(base: &Path, generation: &Path) -> bool {
    crate::safe_fs::read_private(&base.join("active.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|v| {
            generation
                .file_name()
                .is_some_and(|id| v["generation"].as_str() == id.to_str())
        })
}
