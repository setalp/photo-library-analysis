//! Explicit development continuation beyond a saved run's original runtime ceiling.
//! Original configuration, attempts and ledgers are never rewritten.
use crate::{model::digest, profile::VisualSample, store::Store, visual};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Extension {
    pub version: String,
    pub reason: String,
    pub granted_at_ms: u128,
    pub sample: String,
    pub original_config_digest: String,
    pub original_visual_seconds: u64,
    pub visual_seconds: u64,
    pub reconciliation_seconds: u64,
    pub extra_reconciliation_requests: usize,
    pub baseline: Value,
}

pub fn saved(store: &Store) -> Result<Option<Extension>> {
    let Some(raw) = store.get("completion_extension")? else {
        return Ok(None);
    };
    let extension: Extension = serde_json::from_str(&raw)?;
    let config = store
        .get("visual_config")?
        .context("Missing original visual configuration")?;
    ensure!(
        digest(config.as_bytes()) == extension.original_config_digest,
        "Completion allowance belongs to a different inference configuration"
    );
    Ok(Some(extension))
}

pub fn grant(store: &Store, reason: &str, development: bool) -> Result<Extension> {
    ensure!(development, "Completion allowance is development-only");
    ensure!(
        !reason.trim().is_empty() && reason.chars().count() <= 500,
        "Record a completion reason of 1..500 characters"
    );
    let tx = store.edit()?;
    if let Some(existing) = saved(store)? {
        tx.commit()?;
        return Ok(existing);
    }
    let config = store
        .get("visual_config")?
        .context("Start the original visual run before extending it")?;
    let original: visual::Config = serde_json::from_str(&config)?;
    let sample_id = store
        .get("visual_sample")?
        .context("Missing frozen sample")?;
    let body: String =
        store
            .db
            .query_row("SELECT body FROM samples WHERE id=?", [&sample_id], |r| {
                r.get(0)
            })?;
    let sample: VisualSample = serde_json::from_str(&body)?;
    let observation_done: i64 = store.db.query_row(
        "SELECT count(*) FROM visual_jobs WHERE phase='observe' AND status='done'",
        [],
        |r| r.get(0),
    )?;
    let observation_attempts: i64 = store.db.query_row(
        "SELECT COALESCE(sum(attempts),0) FROM visual_jobs WHERE phase='observe'",
        [],
        |r| r.get(0),
    )?;
    let reconciliation_attempts: i64 = store.db.query_row(
        "SELECT COALESCE(sum(attempts),0) FROM visual_jobs WHERE phase='reconcile'",
        [],
        |r| r.get(0),
    )?;
    let extension = Extension {
        version: "atlas-completion-extension-1".into(),
        reason: reason.trim().into(),
        granted_at_ms: SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
        sample: sample_id,
        original_config_digest: digest(config.as_bytes()),
        original_visual_seconds: original.max_seconds,
        visual_seconds: original.max_seconds.saturating_add(7200).min(21600),
        reconciliation_seconds: 3600,
        extra_reconciliation_requests: sample.selected.len().div_ceil(10).clamp(1, 12),
        baseline: json!({"completed_observations":observation_done,"observation_attempts":observation_attempts,"visual_elapsed_seconds":visual::elapsed_seconds(store)?,"reconciliation_attempts":reconciliation_attempts,"budgets_reset":false,"acceptance":"completion extension; original runtime target not met by extending it"}),
    };
    store.write(|tx| tx.set("completion_extension", &serde_json::to_string(&extension)?))?;
    tx.commit()?;
    Ok(extension)
}

pub fn visual_limit(store: &Store, original: u64) -> Result<u64> {
    crate::execution::visual_limit(
        store,
        saved(store)?.map_or(original, |e| e.visual_seconds.max(original)),
    )
}
pub fn reconciliation_limits(store: &Store, seconds: u64, requests: usize) -> Result<(u64, usize)> {
    let (seconds, requests) = saved(store)?.map_or((seconds, requests), |e| {
        (
            seconds.max(e.reconciliation_seconds),
            requests + e.extra_reconciliation_requests,
        )
    });
    let seconds = crate::execution::phase_limit(
        store,
        findings_saved(store)?.map_or(seconds, |e| seconds.max(e.maximum_seconds)),
    )?;
    Ok((seconds, requests))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FindingsExtension {
    pub version: String,
    pub reason: String,
    pub granted_at_ms: u128,
    pub original_config_digest: String,
    pub maximum_seconds: u64,
    pub request_seconds: u64,
    pub baseline: Value,
}
pub fn findings_saved(store: &Store) -> Result<Option<FindingsExtension>> {
    let Some(raw) = store.get("findings_completion_extension")? else {
        return Ok(None);
    };
    let extension: FindingsExtension = serde_json::from_str(&raw)?;
    let config = store
        .get("visual_config")?
        .context("Missing original visual configuration")?;
    ensure!(
        digest(config.as_bytes()) == extension.original_config_digest,
        "Findings allowance belongs to another inference configuration"
    );
    Ok(Some(extension))
}
pub fn grant_findings(store: &Store, reason: &str, development: bool) -> Result<FindingsExtension> {
    ensure!(development, "Findings continuation is development-only");
    ensure!(
        !reason.trim().is_empty() && reason.chars().count() <= 500,
        "Record a completion reason of 1..500 characters"
    );
    let tx = store.edit()?;
    if let Some(existing) = findings_saved(store)? {
        tx.commit()?;
        return Ok(existing);
    }
    let coverage = visual::status(store)?;
    ensure!(
        coverage["active"].as_u64().unwrap_or(0) > 0
            && coverage["successful"] == coverage["active"],
        "Finish the selected image observations before extending findings"
    );
    let config = store
        .get("visual_config")?
        .context("Missing original inference configuration")?;
    let attempts: i64 = store.db.query_row(
        "SELECT COALESCE(sum(attempts),0) FROM visual_jobs WHERE phase='reconcile'",
        [],
        |r| r.get(0),
    )?;
    let elapsed:i64=store.db.query_row("SELECT COALESCE(sum(COALESCE(elapsed_ms,240000)),0) FROM runtime_ledger WHERE phase LIKE 'reconciliation-%'",[],|r|r.get(0))?;
    let extension = FindingsExtension {
        version: "atlas-findings-completion-1".into(),
        reason: reason.trim().into(),
        granted_at_ms: SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
        original_config_digest: digest(config.as_bytes()),
        maximum_seconds: 5400,
        request_seconds: 360,
        baseline: json!({"attempts":attempts,"elapsed_seconds":elapsed as f64/1000.0,"request_and_repair_caps_unchanged":true,"budgets_reset":false}),
    };
    store.write(|tx| {
        tx.set(
            "findings_completion_extension",
            &serde_json::to_string(&extension)?,
        )
    })?;
    tx.commit()?;
    Ok(extension)
}
pub const RECONCILIATION_DEADLINE: u64 = 360;
