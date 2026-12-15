//! Bounded, resumable fixed-identity downloads shared by models and runtimes.
use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use reqwest::{
    Client, StatusCode,
    header::{CONTENT_RANGE, RANGE},
};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(concat!("decfit/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()?)
}

pub async fn fetch(
    client: &Client,
    url: &str,
    path: &Path,
    size: u64,
    hash: &str,
    offline: bool,
) -> Result<()> {
    crate::security_policy::check_digest(hash)?;
    crate::cache::reject_symlink(path)?;
    if valid(path, size, hash).await {
        return Ok(());
    }
    if offline {
        return Err(crate::diagnostics::error(
            crate::diagnostics::Fault::CacheIncomplete,
            format!(
                "offline mode: required asset is missing or invalid: {}",
                path.display()
            ),
        ));
    }
    let part = PathBuf::from(format!("{}.part", path.display()));
    crate::cache::reject_symlink(&part)?;
    crate::safe_fs::create_private_dir_all(path.parent().context("asset has no parent")?)?;
    let mut last = None;
    for attempt in 1..=3 {
        match attempt_fetch(client, url, path, &part, size, hash).await {
            Ok(()) => return Ok(()),
            Err(error)
                if error.downcast_ref::<crate::diagnostics::Fault>()
                    == Some(&crate::diagnostics::Fault::AssetUnavailable) =>
            {
                return Err(error);
            }
            Err(error) => {
                crate::operation::message(format!(
                    "Download attempt {attempt}/3 failed for {}: {error:#}",
                    path.display()
                ));
                last = Some(error);
                if attempt < 3 {
                    tokio::time::sleep(Duration::from_secs(attempt)).await;
                }
            }
        }
    }
    Err(last.unwrap()).context("download retry limit reached; retry to resume")
}
pub(crate) async fn cached_asset_valid(path: &Path, size: u64, hash: &str) -> bool {
    valid(path, size, hash).await
}

async fn valid(path: &Path, size: u64, hash: &str) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == size)
        && crate::integrity::file_sha256_async(path)
            .await
            .ok()
            .as_deref()
            == Some(hash)
}
async fn attempt_fetch(
    client: &Client,
    url: &str,
    path: &Path,
    part: &Path,
    size: u64,
    hash: &str,
) -> Result<()> {
    let name = path
        .file_name()
        .context("missing asset name")?
        .to_string_lossy();
    let partial = crate::safe_fs::open_private_resume(part)?;
    let mut offset = partial.metadata()?.len();
    drop(partial);
    if offset >= size && part.exists() {
        if offset == size && valid(part, size, hash).await {
            fs::rename(part, path)?;
            return Ok(());
        }
        fs::remove_file(part)?;
        offset = 0;
    }
    let mut request = client.get(url);
    if offset > 0 {
        request = request.header(RANGE, format!("bytes={offset}-"));
    }
    let response = request.send().await.context("requesting pinned asset")?;
    if matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::GONE) {
        return Err(crate::diagnostics::error(
            crate::diagnostics::Fault::AssetUnavailable,
            format!(
                "pinned source returned HTTP {} for {name}",
                response.status()
            ),
        ));
    }
    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        if part.exists() {
            fs::remove_file(part)?;
        }
        bail!("server rejected Range; partial download reset for retry")
    }
    let response = response.error_for_status()?;
    let append = match response.status() {
        StatusCode::OK => {
            offset = 0;
            false
        }
        StatusCode::PARTIAL_CONTENT => {
            let range = response
                .headers()
                .get(CONTENT_RANGE)
                .context("partial response lacks Content-Range")?
                .to_str()?;
            let expected = format!("bytes {offset}-{}/{size}", size - 1);
            if range != expected {
                bail!("invalid Content-Range: {range}, expected {expected}")
            }
            offset > 0
        }
        status => bail!("unexpected download status {status}"),
    };
    if response
        .content_length()
        .is_some_and(|length| length != size - offset)
    {
        bail!(
            "unexpected download length: {:?}, expected {}",
            response.content_length(),
            size - offset
        )
    }
    crate::operation::progress(&name, offset, size);
    let partial = crate::safe_fs::open_private_resume(part)?;
    if !append {
        partial.set_len(0)?;
    }
    let mut file = tokio::fs::File::from_std(partial);
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut received = offset;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("reading asset bytes")?;
        if received + chunk.len() as u64 > size {
            bail!("asset exceeds pinned length")
        }
        file.write_all(&chunk).await?;
        received += chunk.len() as u64;
        crate::operation::progress(&name, received, size);
    }
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    if received != size {
        bail!("download interrupted at {received}/{size} bytes")
    }
    crate::operation::stage("verify", &format!("Verifying {name} SHA-256"));
    if !valid(part, size, hash).await {
        fs::remove_file(part)?;
        return Err(crate::diagnostics::error(
            crate::diagnostics::Fault::CacheIncomplete,
            "asset failed pinned SHA-256; corrupt partial removed",
        ));
    }
    fs::rename(part, path)?;
    Ok(())
}
