//! Streaming file identity shared by downloads and runtime managers.
use anyhow::Result;
use ring::digest::{Context, SHA256};
use std::{io::Read, path::Path};

const HASH_BUFFER_BYTES: usize = 1024 * 1024;

pub(crate) fn file_sha256(path: &Path) -> Result<String> {
    #[cfg(windows)]
    {
        crate::platform::windows::sha256_file(path)
    }
    #[cfg(not(windows))]
    {
        reader_sha256(std::fs::File::open(path)?)
    }
}

pub(crate) fn reader_sha256(mut reader: impl Read) -> Result<String> {
    let mut hasher = Context::new(&SHA256);
    let mut buffer = vec![0u8; HASH_BUFFER_BYTES];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex::encode(hasher.finish().as_ref()))
}

/// Yield between bounded reads so dropping a deployment stops its scan too.
/// A single filesystem read can still block; there is no detached hash task.
pub(crate) async fn file_sha256_async(path: &Path) -> Result<String> {
    reader_sha256_async(std::fs::File::open(path)?).await
}

async fn reader_sha256_async(mut reader: impl Read) -> Result<String> {
    let mut hasher = Context::new(&SHA256);
    let mut buffer = vec![0u8; HASH_BUFFER_BYTES];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        tokio::task::yield_now().await;
    }
    Ok(hex::encode(hasher.finish().as_ref()))
}
