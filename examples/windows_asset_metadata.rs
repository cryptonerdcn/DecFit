//! Maintainer helper for fixed upstream metadata. Never invoked by the product.
use anyhow::{Context, Result};
#[path = "../src/platform.rs"]
mod platform;
#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 5 {
        use tokio::io::AsyncWriteExt;
        let expected: u64 = args[3].parse()?;
        let mut response = reqwest::Client::new()
            .get(&args[1])
            .send()
            .await?
            .error_for_status()?;
        let mut file = tokio::fs::File::create(&args[2]).await?;
        let mut size = 0u64;
        while let Some(chunk) = response.chunk().await? {
            size += chunk.len() as u64;
            anyhow::ensure!(size <= expected, "asset too large");
            file.write_all(&chunk).await?;
        }
        file.sync_all().await?;
        drop(file);
        anyhow::ensure!(size == expected, "asset size differs");
        #[cfg(windows)]
        anyhow::ensure!(
            platform::windows::sha256_file(std::path::Path::new(&args[2]))? == args[4],
            "asset SHA-256 differs"
        );
        println!("Fixed asset verified: {} bytes", size);
        return Ok(());
    }
    anyhow::ensure!(
        args.len() == 3,
        "usage: windows_asset_metadata URL OUTPUT [SIZE SHA256]"
    );
    let bytes = reqwest::Client::new()
        .get(&args[1])
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let _: serde_json::Value = serde_json::from_slice(&bytes).context("invalid upstream JSON")?;
    std::fs::write(&args[2], bytes)?;
    Ok(())
}
