//! Asset withdrawal is compiled into the trusted CLI and also applies offline.
//! It is not an online advisory feed. Old CLI binaries need an explicit update.
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use std::sync::OnceLock;

const POLICY: &str = include_str!("../assets/security/revoked-assets.json");

#[derive(Deserialize)]
struct Policy {
    schema_version: u32,
    revision: String,
    revoked: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    sha256: String,
    component: String,
    reason: String,
}

fn policy() -> Result<&'static Policy> {
    static VALUE: OnceLock<std::result::Result<Policy, String>> = OnceLock::new();
    match VALUE.get_or_init(|| {
        let value: Policy = serde_json::from_str(POLICY).map_err(|e| e.to_string())?;
        if value.schema_version != 1
            || value.revision.is_empty()
            || value.revoked.iter().any(|e| {
                e.sha256.len() != 64
                    || !e.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                    || e.component.is_empty()
                    || e.reason.is_empty()
            })
        {
            return Err("invalid embedded asset withdrawal policy".to_owned());
        }
        Ok(value)
    }) {
        Ok(value) => Ok(value),
        Err(error) => bail!("{error}"),
    }
}

pub fn check_digest(digest: &str) -> Result<()> {
    let value = policy()?;
    ensure!(
        digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "asset admission requires a SHA-256 identity"
    );
    if let Some(entry) = value
        .revoked
        .iter()
        .find(|entry| entry.sha256.eq_ignore_ascii_case(digest))
    {
        bail!(
            "asset withdrawn by DecFit security policy {}: {}: {}",
            value.revision,
            entry.component,
            entry.reason
        )
    }
    Ok(())
}
