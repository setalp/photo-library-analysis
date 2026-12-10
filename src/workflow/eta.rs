//! Read-only estimates for known image work, never a conversion of an allowance
//! into a countdown. Archive/native work and not-yet-selected follow-ups have no
//! reliable time forecast and are explicitly outside this estimate.
use super::{
    pipeline::Plan,
    state::{PipelineStage, RunState},
};
use crate::{model::digest, store::Store};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

// Measured baseline from the unchanged pinned 4-bit model: 643 completed image
// requests averaged 45.17 s. This is an initial image-only estimate, not a
// promise about total run duration.
const INITIAL_SECONDS_PER_IMAGE: f64 = 45.;
// Status polling never reconstructs the full inventory or deserializes model
// responses. Oversized selection metadata falls back to the saved small count.
const MAX_SAMPLE_BYTES: i64 = 8 * 1024 * 1024;
const MAX_STATE_BYTES: i64 = 256 * 1024;
const MAX_ESTIMATE_SECONDS: f64 = 100. * 365. * 24. * 60. * 60.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EstimateKind {
    InitialImages,
    MeasuredImages,
}

#[derive(Clone, Debug, Serialize)]
pub struct Estimate {
    pub seconds: f64,
    pub kind: EstimateKind,
    pub basis: String,
}

/// Estimate known remaining image analysis, including work after the feedback
/// checkpoint. Human waiting time is never estimated. If image work is finished
/// but later work has not been selected, report no ETA instead of zero seconds.
pub fn estimate(store: &Store, plan: &Plan) -> Result<Option<Estimate>> {
    if plan.state == RunState::AwaitingFaceReview
        || plan.stage == PipelineStage::Finished
        || matches!(
            plan.state,
            RunState::Complete | RunState::CompleteWithGaps | RunState::CompleteWithErrors
        )
        || plan.completed.contains(&PipelineStage::Observe)
    {
        return Ok(None);
    }
    let snapshot = store.snapshot()?;
    let store = snapshot.store();
    let config = small_state(store, "visual_config")?;
    let version = config.as_ref().map(|body| digest(body.as_bytes()));
    let (images, count_basis) = if let Some(count) = frozen_remaining(store, version.as_deref())? {
        (
            count,
            "actual active frozen selection, excluding settled image jobs",
        )
    } else if let Some(count) = plan.forecast["selected_images"].as_u64() {
        (
            count,
            "saved candidate image count; final selection may change",
        )
    } else if let Some(count) = archive_target(store, plan.percent)? {
        (
            count,
            "archive photo count and requested sample percentage; duplicate removal may reduce this count",
        )
    } else {
        return Ok(None);
    };
    if images == 0 {
        return Ok(None);
    }
    // The plan pins its workers/model. A mismatching configuration must not lend
    // its timings to this plan, even when opening an inconsistent legacy run.
    let compatible = config
        .as_deref()
        .and_then(|body| serde_json::from_str::<serde_json::Value>(body).ok())
        .is_none_or(|value| {
            value["model_digest"] == plan.model_digest
                && value["worker_digest"] == plan.inference_digest
        });
    let measured = if compatible {
        let main = measured_rate(
            store,
            plan.started_ms,
            "observe",
            "visual-observation",
            version.as_deref(),
        )?;
        if main.is_some() {
            main
        } else {
            measured_rate(
                store,
                plan.started_ms,
                "image-preview",
                "image-preview",
                None,
            )?
        }
    } else {
        None
    };
    let (rate, kind, rate_basis) = match measured {
        Some(rate) => (
            rate,
            EstimateKind::MeasuredImages,
            "current-run elapsed image work per successful image, including measured failed attempts; reserved interruption charges excluded",
        ),
        None => (
            INITIAL_SECONDS_PER_IMAGE,
            EstimateKind::InitialImages,
            "initial 45 seconds per image from prior runs of the baseline model; current-run timing will replace this estimate",
        ),
    };
    let seconds = images as f64 * rate;
    if !seconds.is_finite() || seconds <= 0. || seconds > MAX_ESTIMATE_SECONDS {
        return Ok(None);
    }
    Ok(Some(Estimate {
        seconds,
        kind,
        basis: format!(
            "Analysis-image estimate: {count_basis}; {rate_basis}. Includes image work after feedback. Excludes archive import, native preparation, human feedback time, maps, and not-yet-selected document or discovery work; not a total-run completion promise."
        ),
    }))
}

fn small_state(store: &Store, key: &str) -> Result<Option<String>> {
    Ok(store
        .db
        .query_row(
            "SELECT value FROM state WHERE key=? AND length(CAST(value AS BLOB))<=?",
            params![key, MAX_STATE_BYTES],
            |r| r.get(0),
        )
        .optional()?)
}

fn archive_target(store: &Store, percent: f64) -> Result<Option<u64>> {
    if !percent.is_finite() || !(0. < percent && percent <= 100.) {
        return Ok(None);
    }
    let Some(body) = small_state(store, "fresh_preflight")? else {
        return Ok(None);
    };
    let value: serde_json::Value = serde_json::from_str(&body)?;
    Ok(value["photos"]
        .as_u64()
        .map(|photos| ((photos as f64 * percent / 100.).ceil() as u64).min(photos)))
}

fn frozen_remaining(store: &Store, version: Option<&str>) -> Result<Option<u64>> {
    // The bounded sample is small beside a full inventory; SQLite returns only
    // the aggregate count, without copying image contexts or source metadata.
    let present: bool = store.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM samples JOIN state ON state.key='visual_sample' AND samples.id=state.value WHERE length(CAST(body AS BLOB))<=?)",
        [MAX_SAMPLE_BYTES], |r| r.get(0),
    )?;
    if !present {
        return Ok(None);
    }
    let count: i64 = store.db.query_row(
        "WITH selected AS (
            SELECT DISTINCT json_extract(item.value,'$.asset') AS asset
            FROM samples JOIN state ON state.key='visual_sample' AND samples.id=state.value,
                 json_each(samples.body,'$.selected') AS item
            WHERE length(CAST(samples.body AS BLOB))<=? AND json_type(item.value,'$.asset')='text'
        ), settled AS (
            SELECT DISTINCT asset FROM visual_jobs WHERE phase='observe'
              AND (? IS NULL OR version=?)
              AND (status IN ('done','blocked','invalid_input') OR attempts>=2)
        )
        SELECT count(*) FROM selected
        LEFT JOIN exclusions ON exclusions.asset=selected.asset AND exclusions.active=1
        LEFT JOIN settled ON settled.asset=selected.asset
        WHERE exclusions.asset IS NULL AND settled.asset IS NULL",
        params![MAX_SAMPLE_BYTES, version, version],
        |r| r.get(0),
    )?;
    Ok(Some(u64::try_from(count)?))
}

fn measured_rate(
    store: &Store,
    started_ms: u64,
    job_phase: &str,
    runtime_phase: &str,
    version: Option<&str>,
) -> Result<Option<f64>> {
    let successes: i64 = store.db.query_row(
        "SELECT count(DISTINCT asset) FROM visual_jobs WHERE phase=? AND status='done'
           AND attempts>0 AND (? IS NULL OR version=?)",
        params![job_phase, version, version],
        |r| r.get(0),
    )?;
    if successes < 2 {
        return Ok(None);
    }
    let millis: f64 = store.db.query_row(
        "SELECT coalesce(sum(CAST(elapsed_ms AS REAL)),0) FROM runtime_ledger
           WHERE phase=? AND started_ms>=? AND status IN ('complete','failed') AND elapsed_ms>0",
        params![runtime_phase, i64::try_from(started_ms).unwrap_or(i64::MAX)],
        |r| r.get(0),
    )?;
    let rate = millis / 1000. / successes as f64;
    // Reject corrupt/extreme timing metadata rather than silently clipping it
    // and calling the clipped value a measurement. Two image attempts are bounded.
    Ok((rate.is_finite() && rate > 0. && rate <= 720.).then_some(rate))
}
