//! Read-only estimates for the on-device scan, queued document reading, the
//! preview and main image analysis, and, once image analysis is over, the
//! report's remaining model work as an upper bound from its frozen allowance.
//! Archive import, maps and human review time have no reliable forecast and
//! are outside this estimate.
use super::{
    pipeline::Plan,
    state::{PipelineStage, RunState},
};
use crate::{model::digest, store::Store};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

// Measured baseline from the unchanged pinned 4-bit model: completed image
// requests averaged about 45 s each. This is an initial image-only estimate,
// not a promise about total run duration.
const INITIAL_SECONDS_PER_IMAGE: f64 = 45.;
// Status polling never reconstructs the full inventory or deserializes model
// responses. Oversized selection metadata falls back to the saved small count.
const MAX_SAMPLE_BYTES: i64 = 8 * 1024 * 1024;
const MAX_STATE_BYTES: i64 = 256 * 1024;
const MAX_ESTIMATE_SECONDS: f64 = 100. * 365. * 24. * 60. * 60.;
// Measured on real runs: on-device scan requests (one photo each, all of its
// face, text and animal stages, including extracting the photo) averaged
// 0.19-0.33 s. Replaced by the current run's own pace once it has a window.
const INITIAL_SECONDS_PER_SCAN: f64 = 0.25;
// Measured on real runs: one document text request took 20-32 s.
const INITIAL_SECONDS_PER_DOCUMENT: f64 = 30.;
const DOCUMENT_PHASE: &str = "connected-request";
// Report text jobs (enrichment, comparison) are shorter than image requests.
const INITIAL_SECONDS_PER_TEXT_JOB: f64 = 45.;
// The dossier ledger keeps its eligible sources; bound what polling reads.
const MAX_LEDGER_BYTES: i64 = 16 * 1024 * 1024;
const SCAN_PHASE: &str = "native-scout";
// The scan lists are saved in the bootstrap plan; bound what status polling
// reads from it.
const MAX_BOOTSTRAP_BYTES: i64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EstimateKind {
    InitialImages,
    MeasuredImages,
    /// The on-device scan is still running: its remaining photos plus the
    /// image analysis after it.
    ScanAndImages,
    /// Image analysis is over: an upper bound for the report's remaining
    /// model work from its frozen allowance and time caps.
    Report,
}

#[derive(Clone, Debug, Serialize)]
pub struct Estimate {
    pub seconds: f64,
    pub kind: EstimateKind,
    pub basis: String,
    /// Recent image requests take at least `SLOWED_FACTOR` times as long as
    /// the run's first ones: usually a fanless Mac throttling under load.
    pub slowed: bool,
}

/// Requests used for the recent rate and for the run's starting rate.
const RATE_WINDOW: i64 = 10;
/// Requests that set the forecast pace once the run has twice as many.
const PACE_WINDOW: i64 = 30;
/// Recent/starting speed ratio reported as a slowed machine.
const SLOWED_FACTOR: f64 = 1.5;

/// Estimate known remaining image analysis, including work after the feedback
/// checkpoint. Human waiting time is never estimated. If image work is finished
/// but later work has not been selected, report no ETA instead of zero seconds.
pub fn estimate(store: &Store, plan: &Plan) -> Result<Option<Estimate>> {
    if plan.state == RunState::AwaitingFaceReview
        || plan.stage == PipelineStage::Finished
        || plan.stage == PipelineStage::Export
        || matches!(
            plan.state,
            RunState::Complete | RunState::CompleteWithGaps | RunState::CompleteWithErrors
        )
    {
        return Ok(None);
    }
    let snapshot = store.snapshot()?;
    let store = snapshot.store();
    let observed = plan.completed.contains(&PipelineStage::Observe);
    let scan = scan_remaining(store, plan)?;
    let (scan_seconds, scan_basis) = match scan {
        Some((photos, rate, basis)) if photos > 0 => (photos as f64 * rate, Some(basis)),
        _ => (0., None),
    };
    let documents = document_remaining(store, plan)?;
    let (image_seconds, kind, slowed, image_basis) = if observed {
        (0., None, false, None)
    } else {
        match image_estimate(store, plan)? {
            Some((seconds, kind, slowed, basis)) => (seconds, Some(kind), slowed, Some(basis)),
            None => (0., None, false, None),
        }
    };
    let report = if observed {
        report_remaining(store, plan)?
    } else {
        None
    };
    let parts: Vec<String> = [
        scan_basis.clone(),
        documents.as_ref().map(|(_, basis)| basis.clone()),
        image_basis,
        report.as_ref().map(|(_, basis)| basis.clone()),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        return Ok(None);
    }
    let seconds = scan_seconds
        + image_seconds
        + documents.as_ref().map_or(0., |(s, _)| *s)
        + report.as_ref().map_or(0., |(s, _)| *s);
    if !seconds.is_finite() || seconds <= 0. || seconds > MAX_ESTIMATE_SECONDS {
        return Ok(None);
    }
    let kind = if scan_basis.is_some() {
        EstimateKind::ScanAndImages
    } else if let Some(kind) = kind {
        kind
    } else if report.is_some() {
        EstimateKind::Report
    } else {
        EstimateKind::InitialImages
    };
    Ok(Some(Estimate {
        seconds,
        kind,
        slowed,
        basis: format!(
            "{}. Excludes archive import, maps and human feedback time; not a total-run completion promise.",
            parts.join("; ")
        ),
    }))
}

/// Document text requests already queued or running, at the run's own pace
/// once it has a window. Before the jobs exist their number is unknown.
fn document_remaining(store: &Store, plan: &Plan) -> Result<Option<(f64, String)>> {
    let queued: i64 = store.db.query_row(
        "SELECT count(*) FROM visual_jobs WHERE phase='profile-extract' AND status IN ('queued','running')",
        [],
        |r| r.get(0),
    )?;
    if queued <= 0 {
        return Ok(None);
    }
    let (rate, rate_basis) =
        match window_mean_of(store, DOCUMENT_PHASE, plan.started_ms, "DESC", RATE_WINDOW)? {
            Some(rate) if rate.is_finite() && rate > 0. && rate <= 600. => {
                (rate, "current-run pace")
            }
            _ => (
                INITIAL_SECONDS_PER_DOCUMENT,
                "initial 30 seconds a document from prior runs",
            ),
        };
    Ok(Some((
        queued as f64 * rate,
        format!("Document estimate: {queued} queued documents; {rate_basis}"),
    )))
}

/// Report model work left once image analysis is over: an upper bound from
/// the frozen allowance (text jobs and follow-up photos not yet started),
/// each part capped by its remaining time allowance.
fn report_remaining(store: &Store, plan: &Plan) -> Result<Option<(f64, String)>> {
    type Row = (i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64);
    let row: Option<Row> = store
        .db
        .query_row(
            "SELECT json_extract(body,'$.policy.comparisons'), json_extract(body,'$.policy.initial_comparisons'),
                    json_extract(body,'$.policy.enrichments'), json_extract(body,'$.policy.initial_enrichments'),
                    json_extract(body,'$.policy.additional_sources'), json_extract(body,'$.policy.text_runtime_ms'),
                    json_extract(body,'$.policy.followup_runtime_ms'), json_array_length(body,'$.comparison_jobs'),
                    json_array_length(body,'$.enrichment_jobs'), json_array_length(body,'$.visual_sources'),
                    json_extract(body,'$.text_charged_ms'), json_extract(body,'$.followup_charged_ms')
             FROM derived_plans WHERE id='dossier-run-ledger-v1' AND length(CAST(body AS BLOB))<=? AND json_valid(body)",
            [MAX_LEDGER_BYTES],
            |r| {
                Ok((
                    r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?,
                    r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?,
                ))
            },
        )
        .optional()?;
    let Some((
        comparisons,
        _,
        enrichments,
        _,
        photos,
        text_ms,
        followup_ms,
        compared,
        enriched,
        observed,
        text_spent,
        followup_spent,
    )) = row
    else {
        return Ok(None);
    };
    let left = |cap: i64, used: i64| (cap - used).max(0) as f64;
    let text_jobs = left(comparisons, compared) + left(enrichments, enriched);
    let text_rate = if compared + enriched >= 2 && text_spent > 0 {
        text_spent as f64 / 1000. / (compared + enriched) as f64
    } else {
        INITIAL_SECONDS_PER_TEXT_JOB
    };
    let text = (text_jobs * text_rate).min(left(text_ms, text_spent) / 1000.);
    let image_rate = measured_rate(
        store,
        plan.started_ms,
        "observe",
        "visual-observation",
        None,
    )?
    .unwrap_or(INITIAL_SECONDS_PER_IMAGE);
    let followup =
        (left(photos, observed) * image_rate).min(left(followup_ms, followup_spent) / 1000.);
    let seconds = text + followup;
    if !seconds.is_finite() || seconds <= 0. {
        return Ok(None);
    }
    Ok(Some((
        seconds,
        format!(
            "Report estimate: at most {} text jobs and {} follow-up photos left in the frozen allowance, each part capped by its remaining time allowance; often finishes sooner",
            text_jobs as u64,
            left(photos, observed) as u64
        ),
    )))
}

/// Photos the on-device scan has left, the seconds each takes, and how both
/// were found. None once the scan is finished or before its size is known.
fn scan_remaining(store: &Store, plan: &Plan) -> Result<Option<(u64, f64, String)>> {
    if plan.completed.contains(&PipelineStage::ScoutFinal) {
        return Ok(None);
    }
    // The bootstrap plan saves the final scan sizes; before it exists, they
    // follow from the archive's photo count and the chosen percentage.
    let saved: Option<(Option<i64>, Option<i64>)> = store
        .db
        .query_row(
            "SELECT json_extract(value,'$.face_cap'), json_extract(value,'$.ocr_cap') FROM state
             WHERE key='native_bootstrap_plan' AND length(CAST(value AS BLOB))<=? AND json_valid(value)",
            [MAX_BOOTSTRAP_BYTES],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (faces, ocr, size_basis) = match saved {
        Some((Some(faces), Some(ocr))) => (
            u64::try_from(faces)?,
            u64::try_from(ocr)?,
            "saved scan sizes",
        ),
        _ => {
            let Some(photos) = archive_photos(store)? else {
                return Ok(None);
            };
            let Some(target) = archive_target(store, plan.percent)? else {
                return Ok(None);
            };
            let (faces, ocr) =
                crate::sampling::planned_scan_sizes(target as usize, photos as usize);
            (
                faces as u64,
                ocr as u64,
                "scan sizes from the archive photo count and requested sample percentage",
            )
        }
    };
    let settled = |stage: &str| -> Result<u64> {
        let count: i64 = store.db.query_row(
            "SELECT count(DISTINCT asset) FROM observations WHERE stage=?
               AND (status IN ('done','blocked') OR (status='failed' AND attempts>=2))",
            [stage],
            |r| r.get(0),
        )?;
        Ok(u64::try_from(count)?)
    };
    // One request scans every stage of a photo; a photo in both lists counts
    // twice here, so the estimate leans long rather than short.
    let photos = faces.saturating_sub(settled("faces")?) + ocr.saturating_sub(settled("ocr")?);
    let (rate, rate_basis) =
        match window_mean_of(store, SCAN_PHASE, plan.started_ms, "DESC", PACE_WINDOW)? {
            Some(rate) if rate.is_finite() && rate > 0. && rate <= 90. => {
                (rate, "current-run pace of the latest scan requests")
            }
            _ => (
                INITIAL_SECONDS_PER_SCAN,
                "initial 0.25 seconds a photo from prior runs",
            ),
        };
    Ok(Some((
        photos,
        rate,
        format!("On-device scan estimate: {photos} photos left by {size_basis}; {rate_basis}"),
    )))
}

/// Remaining analysis-image seconds, their kind, whether the machine has
/// slowed, and how they were found.
fn image_estimate(store: &Store, plan: &Plan) -> Result<Option<(f64, EstimateKind, bool, String)>> {
    let config = small_state(store, "visual_config")?;
    let version = config.as_ref().map(|body| digest(body.as_bytes()));
    // Whether the sample will be focused loads the full inventory: work it
    // out at most once per status poll, and only when an estimate needs it.
    let focus = std::cell::OnceCell::new();
    let will_focus = || *focus.get_or_init(|| crate::profile::will_focus(store).unwrap_or(true));
    let (images, count_basis) = if let Some(count) = frozen_remaining(store, version.as_deref())? {
        (
            count,
            "actual active frozen selection, excluding settled image jobs",
        )
    } else if let Some(count) = plan.forecast["selected_images"].as_u64() {
        (
            expected(plan, count, &will_focus) + preview_left(store, count, &will_focus)?,
            "expected sample from the saved candidate image count, plus preview images left; final selection may change",
        )
    } else if let Some(count) = archive_target(store, plan.percent)? {
        (
            expected(plan, count, &will_focus) + preview_left(store, count, &will_focus)?,
            "expected sample from the archive photo count and requested sample percentage, plus preview images; duplicate removal may reduce this count",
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
    let slowed = compatible && slowed(store, plan.started_ms, "visual-observation")?;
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
            "current-run elapsed image work per successful image, including measured failed attempts, at the recent pace when the machine has slowed; reserved interruption charges excluded",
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
    Ok(Some((
        seconds,
        kind,
        slowed,
        format!(
            "Analysis-image estimate: {count_basis}; {rate_basis}. Includes image work after feedback"
        ),
    )))
}

/// The sample to expect for this share: the whole share once Continue is
/// confirmed with no one named (the sample is not focused), else the focused
/// size. Before the review the focus is not known, and the estimate assumes
/// it, as most libraries name someone.
fn expected(plan: &Plan, share: u64, will_focus: &dyn Fn() -> bool) -> u64 {
    if crate::workflow::pipeline::review_confirmed(plan) && !will_focus() {
        share
    } else {
        focused(share)
    }
}

/// The focused sample expected from a percentage share before it is frozen.
fn focused(share: u64) -> u64 {
    crate::profile::planned_focused_size(usize::try_from(share).unwrap_or(usize::MAX)) as u64
}

/// Preview images still to analyse before the sample freezes: the saved
/// preview selection, else the planned count for this share.
fn preview_left(store: &Store, share: u64, will_focus: &dyn Fn() -> bool) -> Result<u64> {
    let planned = match small_state(store, crate::workflow::preview::KEY)? {
        Some(body) => serde_json::from_str::<Vec<String>>(&body).map_or(0, |ids| ids.len() as u64),
        // A focused sample skips the preview; before face review the focus
        // is not known, and the estimate assumes it, as `focused` does.
        None if will_focus() => 0,
        None => crate::workflow::preview::planned_count(share as usize) as u64,
    };
    let done: i64 = store.db.query_row(
        "SELECT count(DISTINCT asset) FROM visual_jobs WHERE phase='image-preview' AND status='done'",
        [],
        |r| r.get(0),
    )?;
    Ok(planned.saturating_sub(u64::try_from(done)?))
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

fn archive_photos(store: &Store) -> Result<Option<u64>> {
    let Some(body) = small_state(store, "fresh_preflight")? else {
        return Ok(None);
    };
    let value: serde_json::Value = serde_json::from_str(&body)?;
    Ok(value["photos"].as_u64())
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

/// Mean seconds of the first (`order` "ASC") or latest ("DESC") completed
/// requests of `phase` in this run; None until a full window exists.
fn window_mean(store: &Store, phase: &str, started_ms: u64, order: &str) -> Result<Option<f64>> {
    window_mean_of(store, phase, started_ms, order, RATE_WINDOW)
}

/// Mean seconds per photo over the latest (DESC) or first (ASC) `size`
/// completed requests; None until that many exist.
fn window_mean_of(
    store: &Store,
    phase: &str,
    started_ms: u64,
    order: &str,
    size: i64,
) -> Result<Option<f64>> {
    let (count, millis): (i64, f64) = store.db.query_row(
        &format!(
            // One request can carry a batch of photos: time per photo.
            "SELECT count(*), coalesce(sum(CAST(elapsed_ms AS REAL) / images),0) FROM (SELECT elapsed_ms,
               max(1, coalesce(CASE WHEN json_valid(detail) THEN json_extract(detail,'$.metrics.batch_width') END, 1)) AS images
               FROM runtime_ledger
               WHERE phase=? AND started_ms>=? AND status='complete' AND elapsed_ms>0 ORDER BY id {order} LIMIT ?)"
        ),
        params![phase, i64::try_from(started_ms).unwrap_or(i64::MAX), size],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok((count == size).then(|| millis / 1000. / count as f64))
}

/// Whether the latest requests run `SLOWED_FACTOR` times slower than the
/// run's first ones. Needs two full, non-overlapping windows.
fn slowed(store: &Store, started_ms: u64, phase: &str) -> Result<bool> {
    let total: i64 = store.db.query_row(
        "SELECT count(*) FROM runtime_ledger WHERE phase=? AND started_ms>=? AND status='complete' AND elapsed_ms>0",
        params![phase, i64::try_from(started_ms).unwrap_or(i64::MAX)],
        |r| r.get(0),
    )?;
    if total < 2 * RATE_WINDOW {
        return Ok(false);
    }
    Ok(
        match (
            window_mean(store, phase, started_ms, "ASC")?,
            window_mean(store, phase, started_ms, "DESC")?,
        ) {
            (Some(first), Some(recent)) => recent >= first * SLOWED_FACTOR,
            _ => false,
        },
    )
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
    let mut rate = millis / 1000. / successes as f64;
    // Forecast the rest at the recent pace, in both directions: a throttled
    // machine stays slow, and one that cools down or finishes charging stays
    // faster. The run's failure overhead is kept by scaling the overall rate
    // by recent over overall request time. Short runs use the slower one.
    let all: i64 = store.db.query_row(
        "SELECT count(*) FROM runtime_ledger WHERE phase=? AND started_ms>=? AND status='complete' AND elapsed_ms>0",
        params![runtime_phase, i64::try_from(started_ms).unwrap_or(i64::MAX)],
        |r| r.get(0),
    )?;
    if all >= 2 * PACE_WINDOW
        && let (Some(recent), Some(overall)) = (
            window_mean_of(store, runtime_phase, started_ms, "DESC", PACE_WINDOW)?,
            window_mean_of(store, runtime_phase, started_ms, "DESC", all)?,
        )
        && overall > 0.
    {
        rate *= recent / overall;
    } else if let Some(recent) = window_mean(store, runtime_phase, started_ms, "DESC")? {
        rate = rate.max(recent);
    }
    // Reject corrupt/extreme timing metadata rather than silently clipping it
    // and calling the clipped value a measurement. Two image attempts are bounded.
    Ok((rate.is_finite() && rate > 0. && rate <= 720.).then_some(rate))
}
