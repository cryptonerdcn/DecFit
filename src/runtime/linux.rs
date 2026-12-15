//! Embedded ELF identities remain authoritative even when cache metadata changes.
use anyhow::{Result, bail};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path},
};

pub const LLAMA_MANIFEST: &str = include_str!("../../assets/linux/llama-cpu-manifest.json");
#[derive(Deserialize)]
pub struct Identity {
    pub size: u64,
    pub sha256: String,
}
#[derive(Deserialize)]
pub struct Distribution {
    #[serde(default)]
    pub archive_sha256: Option<String>,
    pub files: BTreeMap<String, Identity>,
    #[serde(default)]
    pub links: BTreeMap<String, String>,
}

pub fn verify(root: &Path, manifest: &str) -> Result<bool> {
    crate::cache::reject_symlink(root)?;
    if !root.is_dir() {
        return Ok(false);
    }
    let fixed: Distribution = serde_json::from_str(manifest)?;
    if let Some(hash) = &fixed.archive_sha256 {
        crate::security_policy::check_digest(hash)?;
    }
    for (name, id) in &fixed.files {
        crate::security_policy::check_digest(&id.sha256)?;
        let path = root.join(name);
        crate::cache::reject_symlink(&path)?;
        if fs::metadata(&path).ok().map(|m| m.len()) != Some(id.size)
            || crate::integrity::file_sha256(&path).ok().as_deref() != Some(id.sha256.as_str())
        {
            return Ok(false);
        }
    }
    for (name, target) in &fixed.links {
        if Path::new(target).components().count() != 1
            || !matches!(
                Path::new(target).components().next(),
                Some(Component::Normal(_))
            )
        {
            bail!("invalid pinned ELF link target")
        }
        let path = root.join(name);
        if fs::read_link(&path).ok().as_deref() != Some(Path::new(target)) {
            return Ok(false);
        }
        let canonical = fs::canonicalize(&path).ok();
        if canonical
            .as_ref()
            .is_none_or(|p| !p.starts_with(root.canonicalize().unwrap_or_default()))
        {
            return Ok(false);
        }
    }
    for directory in [root.to_path_buf(), root.join("lib")] {
        if !directory.exists() {
            continue;
        }
        crate::cache::reject_symlink(&directory)?;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry
                .path()
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            if name.contains(".so")
                && !fixed.files.contains_key(&name)
                && !fixed.links.contains_key(&name)
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub fn create_links(root: &Path, manifest: &str) -> Result<()> {
    let fixed: Distribution = serde_json::from_str(manifest)?;
    for (name, target) in fixed.links {
        let path = root.join(name);
        if fs::symlink_metadata(&path).is_ok() {
            fs::remove_file(&path)?;
        }
        std::os::unix::fs::symlink(target, path)?;
    }
    Ok(())
}
