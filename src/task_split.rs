//! Reproducible request-group partitions. This does not fit or select a model.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), canonical(v)))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(canonical).collect()),
        _ => value.clone(),
    }
}
fn request_key(case: &Value) -> String {
    hash(&serde_json::to_vec(&canonical(&case["request"])).unwrap())
}
fn group_key(case: &Value, by_state: bool) -> String {
    if by_state {
        hash(&serde_json::to_vec(&canonical(&case["request"]["state"])).unwrap())
    } else {
        request_key(case)
    }
}
fn valid_hash(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}
/// Verify every request group and the disjoint counterpart inventory, including id/language changes.
pub fn validate(suite: &Value) -> Result<()> {
    let Some(split) = suite.get("split") else {
        return Ok(());
    };
    ensure!(
        matches!(split["role"].as_str(), Some("calibration" | "holdout"))
            && valid_hash(&split["source_suite_sha256"])
            && valid_hash(&split["seed_sha256"]),
        "invalid task split identity"
    );
    let by_state = match split.get("grouping") {
        None => false, // Earlier partitions used normalized requests.
        Some(value) => match value.as_str() {
            Some("request") => false,
            Some("state") => true,
            _ => anyhow::bail!("unknown task split grouping"),
        },
    };
    let keys = |field: &str| -> Result<BTreeSet<String>> {
        let values = split[field]
            .as_array()
            .context("split group inventory is missing")?;
        ensure!(
            !values.is_empty() && values.iter().all(valid_hash),
            "invalid split group inventory"
        );
        let keys = values
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>();
        ensure!(keys.len() == values.len(), "duplicate split group identity");
        Ok(keys)
    };
    let own = keys("group_sha256")?;
    let other = keys("other_group_sha256")?;
    ensure!(
        own.is_disjoint(&other),
        "task split contains requests on both sides"
    );
    let actual = suite["cases"]
        .as_array()
        .context("missing split cases")?
        .iter()
        .map(|case| group_key(case, by_state))
        .collect::<BTreeSet<_>>();
    ensure!(
        own == actual,
        "task split request inventory differs from its cases"
    );
    Ok(())
}
pub fn split(
    suite: &Path,
    output_dir: &Path,
    holdout_percent: u8,
    seed: &str,
    group_by_state: bool,
) -> Result<Value> {
    ensure!(
        (1..=99).contains(&holdout_percent),
        "holdout percent must be 1 through 99"
    );
    ensure!(!seed.is_empty(), "split seed must be nonempty");
    let bytes = fs::read(suite).context("reading task suite")?;
    crate::evaluation::scope_from_bytes(&bytes)?;
    let source: Value = serde_json::from_slice(&bytes)?;
    let source_digest = hash(&bytes);
    let seed_digest = hash(seed.as_bytes());
    ensure!(
        source.get("split").is_none(),
        "do not split an existing partition; use the original source suite"
    );
    let mut groups = BTreeMap::<String, Vec<Value>>::new();
    let mut first_by_request = BTreeMap::<String, &Value>::new();
    for case in source["cases"].as_array().context("missing cases")? {
        let request = request_key(case);
        let previous = first_by_request.entry(request).or_insert(case);
        ensure!(
            canonical(&previous["expected"]) == canonical(&case["expected"]),
            "conflicting labels for the same normalized request: {} and {}; correct the source labels before splitting",
            previous["id"],
            case["id"]
        );
        groups
            .entry(group_key(case, group_by_state))
            .or_default()
            .push(case.clone());
    }
    ensure!(
        groups.len() >= 2,
        "independent split needs at least two different {} groups",
        if group_by_state { "state" } else { "request" }
    );
    let mut ranked = groups.keys().cloned().collect::<Vec<_>>();
    ranked.sort_by_key(|key| hash(format!("{seed}\0{key}").as_bytes()));
    let n =
        ((ranked.len() * usize::from(holdout_percent)).div_ceil(100)).clamp(1, ranked.len() - 1);
    let holdout = ranked[..n].iter().cloned().collect::<BTreeSet<_>>();
    let calibration = ranked[n..].iter().cloned().collect::<BTreeSet<_>>();
    let root = crate::config::absolute_cache_dir(output_dir.to_owned())?;
    for path in root.ancestors() {
        crate::cache::reject_symlink(path)?;
    }
    fs::create_dir(&root).context("task-split needs a new output directory")?;
    // The partitions retain raw request text and labels. Establish private
    // Unix permissions / Windows DACLs before writing any case, regardless of
    // the caller's umask or the existing output parent's permissions.
    crate::safe_fs::create_private_dir_all(&root)?;
    let mut counts = serde_json::Map::new();
    let grouping = if group_by_state { "state" } else { "request" };
    for (role, own, other) in [
        ("calibration", &calibration, &holdout),
        ("holdout", &holdout, &calibration),
    ] {
        let cases = own
            .iter()
            .flat_map(|key| groups[key].clone())
            .collect::<Vec<_>>();
        let mut partition = source.clone();
        partition["id"] = json!(format!("split-{}-{role}", &source_digest[..16]));
        partition["description"] = json!(format!(
            "Local {grouping} partition. Label representativeness and future quality are unknown."
        ));
        partition["cases"] = json!(cases);
        partition["rejections"] = json!([]); // Protocol rejection checks are not calibration observations.
        partition["split"] = json!({"role":role,"grouping":grouping,"source_suite_sha256":source_digest,"seed_sha256":seed_digest,"group_sha256":own,"other_group_sha256":other,"method":format!("SHA-256 seeded {grouping} grouping")});
        let serialized = serde_json::to_vec_pretty(&partition)?;
        let scope = crate::evaluation::scope_from_bytes(&serialized)?;
        let path = root.join(format!("{role}.json"));
        crate::safe_fs::atomic_write(&path, &serialized)?;
        let mut count = json!({"cases":cases.len(),"groups":own.len(),"suite_sha256":scope.sha256});
        if !group_by_state {
            count["request_groups"] = json!(own.len());
        }
        counts.insert(role.into(), count);
    }
    Ok(
        json!({"status":"created","grouping":grouping,"source_suite_sha256":source_digest,"partitions":counts,"source_rejections_not_partitioned":source["rejections"].as_array().map(Vec::len),"scope":"group-disjoint local labels; no proof of unseen training data, independent templates or representative future traffic; no fit was performed"}),
    )
}
