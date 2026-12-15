//! Managed files are admitted by the CLI's fixed archive inventory. A mutable
//! cache receipt is only a corruption check, never the source of file identity.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Identity {
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Distribution {
    schema_version: u32,
    platform: String,
    architecture: String,
    version: String,
    archive: String,
    archive_size: u64,
    archive_sha256: String,
    directories: BTreeSet<String>,
    files: BTreeMap<String, Identity>,
    links: BTreeMap<String, String>,
    #[serde(default)]
    library_files: BTreeSet<String>,
}

fn distribution(architecture: &str) -> Result<Distribution> {
    let text = match architecture {
        "aarch64" => include_str!("../../assets/macos/llama-aarch64-manifest.json"),
        "x86_64" => include_str!("../../assets/macos/llama-x86_64-manifest.json"),
        _ => anyhow::bail!("no fixed managed macOS runtime inventory for this architecture"),
    };
    Ok(serde_json::from_str(text)?)
}

pub(super) fn verify(root: &Path, asset: &super::RuntimeAsset) -> Result<bool> {
    let fixed = distribution(std::env::consts::ARCH)?;
    ensure!(
        fixed.schema_version == 1
            && fixed.platform == "macos"
            && fixed.architecture == std::env::consts::ARCH
            && fixed.version == asset.version
            && fixed.archive == asset.name
            && fixed.archive_size == asset.size
            && fixed.archive_sha256 == asset.sha256,
        "managed macOS archive and embedded inventory identities differ"
    );
    verify_distribution(root, &fixed)
}

fn verify_distribution(root: &Path, fixed: &Distribution) -> Result<bool> {
    crate::security_policy::check_digest(&fixed.archive_sha256)?;
    for (name, file) in &fixed.files {
        ensure!(
            super::safe_archive_path(Path::new(name))? == Path::new(name),
            "unsafe embedded macOS file path"
        );
        crate::security_policy::check_digest(&file.sha256)?;
    }
    crate::cache::reject_symlink(root)?;
    if !root.is_dir() {
        return Ok(false);
    }
    let canonical_root = root.canonicalize()?;
    let mut files = BTreeSet::new();
    let mut links = BTreeSet::new();
    let mut directories = BTreeSet::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            let name = path
                .strip_prefix(root)?
                .to_str()
                .context("managed macOS path is not UTF-8")?
                .to_owned();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.is_dir() {
                if !fixed.directories.contains(&name) {
                    return Ok(false);
                }
                directories.insert(name);
                pending.push(path);
            } else if metadata.file_type().is_symlink() {
                let target = fs::read_link(&path)?;
                if fixed.links.get(&name).map(PathBuf::from).as_ref() != Some(&target) {
                    return Ok(false);
                }
                let Ok(resolved) = path.canonicalize() else {
                    return Ok(false);
                };
                if !resolved.starts_with(&canonical_root) || !resolved.is_file() {
                    return Ok(false);
                }
                links.insert(name);
            } else if metadata.is_file() {
                if metadata.nlink() != 1 {
                    return Ok(false);
                }
                // These generated, non-executable sidecars do not establish
                // origin. Their symlink/special-file forms are never accepted.
                if name == "integrity.json" || name == "manifest.json" {
                    continue;
                }
                let Some(expected) = fixed.files.get(&name) else {
                    return Ok(false);
                };
                if metadata.len() != expected.size
                    || crate::integrity::file_sha256(&path)? != expected.sha256
                {
                    return Ok(false);
                }
                files.insert(name);
            } else {
                return Ok(false);
            }
        }
    }
    let full = files == fixed.files.keys().cloned().collect()
        && links == fixed.links.keys().cloned().collect()
        && directories == fixed.directories;
    let library = library_paths(fixed)?;
    Ok(full
        || library.is_some_and(|paths| {
            files
                == fixed
                    .files
                    .keys()
                    .filter(|name| paths.contains(*name))
                    .cloned()
                    .collect()
                && links
                    == fixed
                        .links
                        .keys()
                        .filter(|name| paths.contains(*name))
                        .cloned()
                        .collect()
                && directories == fixed.directories
        }))
}

/// The library profile is a fixed subset of the same official archive. Keep
/// all aliases for its libraries so loader names and cached lookup agree.
fn library_paths(fixed: &Distribution) -> Result<Option<BTreeSet<String>>> {
    if fixed.library_files.is_empty() {
        return Ok(None);
    }
    ensure!(
        fixed
            .library_files
            .iter()
            .all(|name| fixed.files.contains_key(name)),
        "native library profile contains an unknown file"
    );
    let mut selected = fixed.library_files.clone();
    selected.extend(fixed.directories.iter().cloned());
    loop {
        let mut added = false;
        for (name, target) in &fixed.links {
            let parent = Path::new(name)
                .parent()
                .context("native link has no parent")?;
            let target = parent.join(target).to_string_lossy().into_owned();
            if selected.contains(&target) && selected.insert(name.clone()) {
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    Ok(Some(selected))
}

pub(super) fn extract_library(archive: &Path, destination: &Path) -> Result<()> {
    let fixed = distribution(std::env::consts::ARCH)?;
    let selected = library_paths(&fixed)?.context("fixed native library profile is missing")?;
    super::extract_archive_selected(
        archive,
        super::ArchiveKind::TarGz,
        destination,
        None,
        Some(&selected),
    )
}

pub(super) fn payload_sizes() -> Result<(u64, u64)> {
    let fixed = distribution(std::env::consts::ARCH)?;
    Ok((
        fixed.archive_size,
        fixed
            .library_files
            .iter()
            .map(|name| fixed.files[name].size)
            .sum(),
    ))
}
