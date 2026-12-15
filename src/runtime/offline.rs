//! Portable fixed runtime inputs. Import never activates an environment or
//! trusts a kit's own inventory in place of this CLI's pinned asset identities.
use crate::config::AppConfig;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Asset {
    pub path: PathBuf,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}
impl Asset {
    pub(crate) fn new(
        path: PathBuf,
        url: impl Into<String>,
        size: u64,
        sha256: impl Into<String>,
    ) -> Self {
        Self {
            path,
            url: url.into(),
            size,
            sha256: sha256.into(),
        }
    }
    fn valid(&self, path: &Path) -> bool {
        crate::cache::reject_symlink(path).is_ok()
            && fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == self.size)
            && crate::integrity::file_sha256(path).ok().as_deref() == Some(self.sha256.as_str())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kit {
    schema_version: u32,
    platform: String,
    architecture: String,
    model: String,
    device: String,
    assets_sha256: String,
    scope: String,
}
fn assets(config: &AppConfig) -> Result<Vec<Asset>> {
    use crate::catalog::RuntimeOwner;
    let owner = crate::catalog::binding(&config.model)
        .and_then(|binding| binding.execution())
        .context("this binding has no fixed runtime kit")?
        .runtime_owner;
    let mut result = match owner {
        RuntimeOwner::Onnx => Vec::new(),
        RuntimeOwner::NativeServer => {
            vec![super::native_server::NativeServerRuntimeManager::new(config).offline_asset()?]
        }
        RuntimeOwner::CoreMl => {
            super::coreml::CoreMlRuntimeManager::new(config)?.offline_assets()?
        }
        RuntimeOwner::PythonModel(_) => {
            super::community::CommunityRuntimeManager::new(config)?.offline_assets()?
        }
        RuntimeOwner::LlamaLibrary => {
            super::RuntimeManager::new(config).offline_assets(config.device)?
        }
    };
    result.sort_by(|a, b| a.path.cmp(&b.path));
    for asset in &result {
        ensure!(
            super::safe_archive_path(&asset.path)? == asset.path
                && !asset.path.as_os_str().is_empty(),
            "invalid fixed runtime asset path"
        );
        crate::security_policy::check_digest(&asset.sha256)?;
    }
    ensure!(
        result.windows(2).all(|pair| pair[0].path != pair[1].path),
        "duplicate fixed runtime asset path"
    );
    Ok(result)
}
fn identity(config: &AppConfig, assets: &[Asset]) -> Result<Kit> {
    Ok(Kit { schema_version:1, platform: std::env::consts::OS.into(), architecture: std::env::consts::ARCH.into(),
        model:config.model.clone(), device:config.device.as_str().into(),
        assets_sha256:hex::encode(Sha256::digest(serde_json::to_vec(assets)?)),
        scope:"Fixed runtime supplement for the selected binding. Model assets remain separate and are checked during deployment. Import does not activate a service or environment.".into() })
}

/// Download missing inputs while retaining a reusable source cache. The kit
/// contains original archives and wheels, never an installed venv or receipt.
pub async fn export(config: &AppConfig, output: &Path) -> Result<serde_json::Value> {
    let expected = assets(config)?;
    if expected.is_empty() {
        return Ok(
            serde_json::json!({"runtime_inputs":0,"runtime_bytes":0,"complete":true,
            "scope":"ONNX Runtime comes with the complete DecFit package. No runtime supplement was written."}),
        );
    }
    crate::safe_fs::create_private_dir_all(output)?;
    let blobs = output.join("assets");
    crate::safe_fs::create_private_dir_all(&blobs)?;
    let client = crate::download::client()?;
    for asset in &expected {
        let destination = blobs.join(&asset.sha256);
        let cached = config.cache_dir.join(&asset.path);
        if !asset.valid(&destination) && asset.valid(&cached) {
            copy_asset(asset, &cached, &destination)?;
        }
        crate::download::fetch(
            &client,
            &asset.url,
            &destination,
            asset.size,
            &asset.sha256,
            config.offline,
        )
        .await?;
    }
    let kit = identity(config, &expected)?;
    crate::safe_fs::atomic_write(
        &output.join("runtime-kit.json"),
        &serde_json::to_vec_pretty(&kit)?,
    )?;
    Ok(
        serde_json::json!({"directory":output,"runtime_inputs":expected.len(),"runtime_bytes":expected.iter().map(|a| a.size).sum::<u64>(),"scope":kit.scope,"complete":true}),
    )
}

/// Check the whole supplement before changing download storage. Only paths and
/// hashes compiled into this CLI select destinations; no kit-supplied path does.
pub fn import(config: &AppConfig, input: &Path) -> Result<serde_json::Value> {
    let expected = assets(config)?;
    ensure!(
        !expected.is_empty(),
        "ONNX Runtime comes with the complete DecFit package. No runtime supplement is accepted for this binding."
    );
    let path = input.join("runtime-kit.json");
    crate::cache::reject_symlink(&path)?;
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "runtime kit metadata is too large");
    let kit: Kit = serde_json::from_slice(&bytes)?;
    let current = identity(config, &expected)?;
    ensure!(
        kit.schema_version == current.schema_version
            && kit.platform == current.platform
            && kit.architecture == current.architecture
            && kit.assets_sha256 == current.assets_sha256,
        "runtime kit does not match this platform and fixed runtime inputs"
    );
    for asset in &expected {
        ensure!(
            asset.valid(&input.join("assets").join(&asset.sha256)),
            "runtime kit is incomplete or damaged: {}",
            asset.path.display()
        );
    }
    let mut copied = 0;
    for asset in &expected {
        let destination = config.cache_dir.join(&asset.path);
        if !asset.valid(&destination) {
            copy_asset(
                asset,
                &input.join("assets").join(&asset.sha256),
                &destination,
            )?;
            copied += asset.size;
        }
    }
    Ok(
        serde_json::json!({"runtime_inputs":expected.len(),"copied_bytes":copied,"activated":false,"scope":current.scope}),
    )
}
fn copy_asset(asset: &Asset, source: &Path, destination: &Path) -> Result<()> {
    let parent = destination
        .parent()
        .context("runtime asset has no parent")?;
    crate::safe_fs::create_private_dir_all(parent)?;
    crate::cache::reject_symlink(destination)?;
    let part = parent.join(format!(".offline-import-{}", crate::auth::random_token()?));
    let result = (|| {
        let mut output = crate::safe_fs::open_private_resume(&part)?;
        std::io::copy(&mut fs::File::open(source)?, &mut output)?;
        output.flush()?;
        output.sync_all()?;
        drop(output);
        ensure!(asset.valid(&part), "runtime asset changed during import");
        fs::rename(&part, destination)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Download sizes are fixed archive bytes. Existing metadata is an estimate,
/// not integrity evidence and not a list of files that may be deleted.
pub fn plan(config: &AppConfig) -> Result<serde_json::Value> {
    let expected = assets(config)?;
    let items: Vec<_> = expected.iter().map(|asset| serde_json::json!({"path":asset.path,"bytes":asset.size,
        "sha256":asset.sha256,"present_unverified":fs::metadata(config.cache_dir.join(&asset.path)).is_ok_and(|m|m.is_file() && m.len()==asset.size)})).collect();
    #[cfg(target_os = "macos")]
    let library = if matches!(
        config.model.as_str(),
        crate::cache::MODEL_ID | crate::cache::TYPED_MODEL_ID
    ) || crate::cache::is_native_decision(&config.model)
    {
        let (download, installed) = super::macos::payload_sizes()?;
        Some(
            serde_json::json!({"download_bytes":download,"fresh_library_file_bytes":installed,"retained_archive_bytes":download,
            "limit":"Same complete upstream download; only the fixed library/aliases/license are extracted. Existing full caches are retained. Staging holds another library copy during replacement; filesystem allocation and model weights are separate."}),
        )
    } else {
        None
    };
    #[cfg(not(target_os = "macos"))]
    let library: Option<serde_json::Value> = None;
    Ok(
        serde_json::json!({"model":config.model,"platform":std::env::consts::OS,"architecture":std::env::consts::ARCH,
        "runtime_download_bytes":expected.iter().map(|a|a.size).sum::<u64>(),"inputs":items,"native_library_profile":library,
        "runtime_bundled_with_cli":expected.is_empty(),"model_assets_included":false}),
    )
}

pub(crate) fn wheelhouse(root: &Path, lock: &str) -> PathBuf {
    root.join("offline-wheels")
        .join(hex::encode(Sha256::digest(lock.as_bytes())))
}

/// The lock already resolves versions and markers. Select only compatible
/// CPython3.12 wheels from that platform's fixed lock, not a new resolver.
pub(crate) fn wheels(root: &Path, cache: &Path, lock: &str) -> Result<Vec<Asset>> {
    let value: toml::Value = toml::from_str(lock)?;
    let mut assets = Vec::new();
    for package in value["package"]
        .as_array()
        .context("fixed wheel lock has no packages")?
    {
        for wheel in package
            .get("wheels")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            let url = wheel["url"].as_str().context("fixed wheel URL missing")?;
            let filename = wheel_filename(url)?;
            if compatible_wheel(&filename) {
                let package_name = package
                    .get("name")
                    .and_then(toml::Value::as_str)
                    .unwrap_or("unknown");
                let hash = wheel["hash"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("sha256:"))
                    .context("fixed wheel hash missing")?;
                let path = wheelhouse(root, lock)
                    .join(filename)
                    .strip_prefix(cache)?
                    .to_owned();
                assets.push(Asset::new(
                    path,
                    url,
                    wheel
                        .get("size")
                        .and_then(toml::Value::as_integer)
                        .with_context(|| {
                            format!("fixed wheel size missing for {package_name}: {url}")
                        })?
                        .try_into()?,
                    hash,
                ));
            }
        }
    }
    ensure!(!assets.is_empty(), "fixed lock has no compatible wheels");
    Ok(assets)
}
fn wheel_filename(url: &str) -> Result<String> {
    let url = reqwest::Url::parse(url)?;
    let encoded = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .context("fixed wheel filename missing")?;
    let mut name = Vec::new();
    let mut chars = encoded.bytes();
    while let Some(c) = chars.next() {
        if c == b'%' {
            let a = chars.next().context("invalid wheel filename encoding")?;
            let b = chars.next().context("invalid wheel filename encoding")?;
            name.push(u8::from_str_radix(std::str::from_utf8(&[a, b])?, 16)?);
        } else {
            name.push(c);
        }
    }
    let name = String::from_utf8(name)?;
    ensure!(
        name.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c)),
        "invalid fixed wheel filename"
    );
    Ok(name)
}
fn compatible_wheel(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".whl") else {
        return false;
    };
    let parts: Vec<_> = stem.rsplitn(4, '-').collect();
    if parts.len() != 4 {
        return false;
    }
    let (platform, abi, python) = (parts[0], parts[1], parts[2]);
    let python_ok = python.split('.').any(|tag| {
        tag == "py3"
            || (abi == "none"
                && tag
                    .strip_prefix("py3")
                    .and_then(|s| s.parse::<u32>().ok())
                    .is_some_and(|n| n <= 12))
            || tag == "cp312"
            || (abi == "abi3"
                && tag
                    .strip_prefix("cp3")
                    .and_then(|s| s.parse::<u32>().ok())
                    .is_some_and(|n| n <= 12))
    });
    let platform_ok = platform == "any"
        || platform
            .split('.')
            .any(|tag| match (std::env::consts::OS, std::env::consts::ARCH) {
                ("macos", "aarch64") => {
                    tag.starts_with("macosx_")
                        && (tag.ends_with("_arm64") || tag.ends_with("_universal2"))
                }
                ("linux", "x86_64") => {
                    (tag.starts_with("manylinux") || tag == "linux_x86_64")
                        && tag.ends_with("_x86_64")
                }
                ("windows", "x86_64") => tag == "win_amd64",
                _ => false,
            });
    python_ok && platform_ok
}

/// A selected supplement supplies raw wheels; uv still applies the fixed lock's
/// dependency markers and hashes. No installed environment is imported.
pub(crate) async fn sync_wheels(
    root: &Path,
    generation: &Path,
    uv: &Path,
    interpreter: &Path,
    lock: &str,
) -> Result<bool> {
    let wheelhouse = wheelhouse(root, lock);
    if !wheelhouse.exists() {
        return Ok(false);
    }
    for wheel in wheels(root, root, lock)? {
        ensure!(
            wheel.valid(&root.join(&wheel.path)),
            "offline wheel is missing or damaged: {}",
            wheel.path.display()
        );
    }
    fn command(uv: &Path, root: &Path, generation: &Path) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(uv);
        crate::process_env::apply_tokio(&mut command);
        command
            .arg("--no-config")
            .env("UV_CACHE_DIR", root.join("uv-cache"))
            .env("UV_PYTHON_DOWNLOADS", "never")
            .env("UV_NO_PROGRESS", "1")
            .env("UV_LINK_MODE", "copy")
            .current_dir(generation);
        command
    }
    let requirements = generation.join("offline-requirements.txt");
    let mut export = command(uv, root, generation);
    export
        .args([
            "export",
            "--locked",
            "--offline",
            "--no-emit-project",
            "--no-dev",
            "--format",
            "requirements-txt",
            "--python",
        ])
        .arg(interpreter)
        .arg("--output-file")
        .arg(&requirements);
    crate::operation::run(&mut export, "fixed offline wheel requirements").await?;
    let venv = generation.join("venv");
    let mut create = command(uv, root, generation);
    create
        .args(["venv", "--python"])
        .arg(interpreter)
        .arg(&venv);
    crate::operation::run(&mut create, "managed offline environment").await?;
    let mut sync = command(uv, root, generation);
    sync.args([
        "pip",
        "sync",
        "--require-hashes",
        "--no-index",
        "--offline",
        "--only-binary",
        ":all:",
        "--python",
    ])
    .arg(venv.join("bin/python"))
    .arg("--find-links")
    .arg(&wheelhouse)
    .arg(&requirements);
    crate::operation::run(&mut sync, "fixed offline wheels (no source builds)").await?;
    Ok(true)
}
