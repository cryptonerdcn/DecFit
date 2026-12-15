//! Fixed interpreter archives are verified before any interpreter import.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const VERSION: &str = "3.12.16";
pub const MANIFEST: &str = include_str!("../../assets/python/runtime-manifest.json");
const DOWNLOADS: &str = include_str!("../../assets/python/downloads.json");

#[derive(Deserialize)]
struct Manifest {
    schema_version: u32,
    version: String,
    downloads_sha256: String,
    targets: BTreeMap<String, Target>,
}

#[derive(Deserialize)]
struct Target {
    download_key: String,
    install_key: String,
    archive: String,
    size: u64,
    sha256: String,
    binary_sha256: String,
}

fn target() -> Result<Target> {
    let mut manifest: Manifest = serde_json::from_str(MANIFEST)?;
    ensure!(
        manifest.schema_version == 1 && manifest.version == VERSION,
        "invalid managed Python manifest"
    );
    ensure!(
        hex::encode(Sha256::digest(DOWNLOADS.as_bytes())) == manifest.downloads_sha256,
        "managed Python download table differs"
    );
    let key = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let target = manifest
        .targets
        .remove(&key)
        .with_context(|| format!("no fixed managed Python asset for {key}"))?;
    crate::security_policy::check_digest(&target.sha256)?;
    crate::security_policy::check_digest(&target.binary_sha256)?;
    Ok(target)
}

pub(crate) fn offline_asset(root: &Path) -> Result<super::offline::Asset> {
    let target = target()?;
    let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(DOWNLOADS)?;
    let entry = entries
        .get(&target.download_key)
        .context("missing managed Python download")?;
    ensure!(
        entry["sha256"].as_str() == Some(target.sha256.as_str()),
        "managed Python archive identities differ"
    );
    Ok(super::offline::Asset::new(
        root.join("python-archives").join(&target.archive),
        entry["url"]
            .as_str()
            .context("missing managed Python URL")?,
        target.size,
        target.sha256,
    ))
}

/// Downloads have an independent pinned length and hash before extraction.
pub async fn prepare(
    client: &Client,
    root: &Path,
    _generation: &Path,
    offline: bool,
) -> Result<PathBuf> {
    let target = target()?;
    let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(DOWNLOADS)?;
    let entry = entries
        .get(&target.download_key)
        .context("missing managed Python download")?
        .clone();
    let url = entry["url"]
        .as_str()
        .context("managed Python URL is missing")?
        .to_owned();
    ensure!(
        entry["sha256"].as_str() == Some(target.sha256.as_str()),
        "managed Python archive identities differ"
    );
    ensure!(
        Path::new(&target.archive).components().count() == 1,
        "invalid managed Python archive name"
    );
    let archives = root.join("python-archives");
    crate::safe_fs::create_private_dir_all(&archives)?;
    let archive = archives.join(&target.archive);
    crate::download::fetch(client, &url, &archive, target.size, &target.sha256, offline).await?;
    Ok(archive)
}

pub async fn provision(
    client: &Client,
    root: &Path,
    generation: &Path,
    offline: bool,
) -> Result<PathBuf> {
    let archive = prepare(client, root, generation, offline).await?;
    extract_trusted(&archive, &installation_root(generation)?)?;
    ensure!(
        crate::integrity::file_sha256(&archive)? == target()?.sha256,
        "managed Python archive changed during extraction"
    );
    installed(generation)
}

fn extract_trusted(archive: &Path, installation: &Path) -> Result<()> {
    ensure!(
        !installation.exists(),
        "Python provisioning requires a fresh generation"
    );
    crate::safe_fs::create_private_dir_all(installation)?;
    let decoder = flate2::read::GzDecoder::new(File::open(archive)?);
    let mut archive = tar::Archive::new(decoder);
    let mut expected = BTreeMap::new();
    let mut links = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let relative = super::safe_archive_path(&entry.path()?)?
            .strip_prefix("python")
            .context("unexpected Python archive root")?
            .to_owned();
        if relative.as_os_str().is_empty() {
            continue;
        }
        let path = installation.join(&relative);
        if entry.header().entry_type().is_dir() {
            crate::safe_fs::create_private_dir_all(&path)?;
            continue;
        }
        let name = relative.to_string_lossy().replace('\\', "/");
        let identity = if entry.header().entry_type().is_file() {
            crate::safe_fs::create_private_dir_all(
                path.parent().context("Python file has no parent")?,
            )?;
            let mut output = crate::safe_fs::create_new_private(&path)?;
            let mut digest = Sha256::new();
            let mut buffer = [0u8; 65536];
            let mut size = 0u64;
            loop {
                let count = entry.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                output.write_all(&buffer[..count])?;
                digest.update(&buffer[..count]);
                size += count as u64;
            }
            output.sync_all()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(
                    &path,
                    fs::Permissions::from_mode(if entry.header().mode()? & 0o111 != 0 {
                        0o755
                    } else {
                        0o644
                    }),
                )?;
            }
            format!("file:{size}:{}", hex::encode(digest.finalize()))
        } else if entry.header().entry_type().is_symlink() {
            let target = entry
                .link_name()?
                .context("Python link has no target")?
                .into_owned();
            ensure!(!target.is_absolute(), "Python archive has an absolute link");
            links.push((relative, target.clone()));
            format!("link:{}", target.to_string_lossy())
        } else {
            bail!("Python archive has a non-regular file");
        };
        ensure!(
            expected.insert(name, identity).is_none(),
            "duplicate Python archive file"
        );
    }
    // Delay every link until after all regular files, so an archive cannot
    // write through a directory link. Only internal file links are admitted.
    for (relative, target) in links {
        let path = installation.join(relative);
        crate::safe_fs::create_private_dir_all(
            path.parent().context("Python link has no parent")?,
        )?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &path)?;
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&target, &path)?;
    }
    fn collect(root: &Path, dir: &Path, files: &mut BTreeMap<String, String>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            let name = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            if meta.is_symlink() {
                let resolved = path.canonicalize()?;
                ensure!(
                    resolved.starts_with(root.canonicalize()?) && resolved.is_file(),
                    "Python archive link escapes or points to a directory"
                );
                files.insert(
                    name,
                    format!("link:{}", fs::read_link(&path)?.to_string_lossy()),
                );
            } else if meta.is_dir() {
                collect(root, &path, files)?;
            } else if meta.is_file() {
                let hash = crate::integrity::file_sha256(&path)?;
                crate::security_policy::check_digest(&hash)?;
                files.insert(name, format!("file:{}:{hash}", meta.len()));
            } else {
                bail!("Python installation has a special file");
            }
        }
        Ok(())
    }
    let mut actual = BTreeMap::new();
    collect(installation, installation, &mut actual)?;
    ensure!(
        !expected.is_empty() && actual == expected,
        "Python files differ from trusted archive"
    );
    Ok(())
}

pub fn table_url(path: &Path) -> Result<String> {
    reqwest::Url::from_file_path(std::path::absolute(path)?)
        .map(|url| url.to_string())
        .map_err(|_| anyhow::anyhow!("cannot encode managed Python download table path"))
}

pub(crate) fn installation_root(root: &Path) -> Result<PathBuf> {
    Ok(root.join("python").join(target()?.install_key))
}

pub fn installed(root: &Path) -> Result<PathBuf> {
    installed_with_digest(root, |path| crate::integrity::file_sha256(path))
}

fn installed_with_digest(
    root: &Path,
    digest: impl FnOnce(&Path) -> Result<String>,
) -> Result<PathBuf> {
    let target = target()?;
    let installation = installation_root(root)?;
    let path = installation.join("bin/python3.12");
    for component in [
        root.join("python"),
        installation,
        path.parent()
            .context("missing Python binary directory")?
            .to_path_buf(),
        path.clone(),
    ] {
        crate::cache::reject_symlink(&component)?;
    }
    if !path.is_file() || digest(&path)? != target.binary_sha256 {
        bail!("managed Python 3.12.16 executable is missing or differs from its fixed asset")
    }
    Ok(path)
}

pub fn verify_environment(root: &Path, python: &Path) -> Result<()> {
    let expected = installed(root)?;
    ensure!(
        std::fs::canonicalize(python)? == std::fs::canonicalize(expected)?,
        "environment must use the fixed managed Python interpreter"
    );
    Ok(())
}

/// Reuse hashes obtained by the current generation walk, while retaining fixed
/// interpreter and canonical-path checks. The editable receipt alone is never
/// passed here as proof.
pub(crate) fn verify_environment_inventory(
    root: &Path,
    python: &Path,
    files: &BTreeMap<String, String>,
) -> Result<()> {
    let expected = installed_with_digest(root, |path| {
        let name = path
            .strip_prefix(root)?
            .to_string_lossy()
            .replace('\\', "/");
        files
            .get(&name)
            .cloned()
            .context("fixed interpreter is absent from the verified inventory")
    })?;
    ensure!(
        python.canonicalize()? == expected.canonicalize()?,
        "environment must use the fixed managed Python interpreter"
    );
    Ok(())
}
