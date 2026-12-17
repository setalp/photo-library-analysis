use super::state::{PhaseOutcome, PhaseState, PipelineStage, RunState};
// One durable controller for a fresh local pilot. Stages own their bounded work;
// this controller never grants a retry/allowance merely because it is resumed.
use crate::{
    connected, evidence, inventory,
    model::{Progress, digest},
    profile, sampling, scouting,
    store::{Store, atomic_write},
    visual,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// The one supported run policy: import, regional map assets, people/pet
/// feedback, then the predictive dossier. Older saved policies are not resumed.
pub const RUN_VERSION: &str = "atlas-feedback-dossier-4";
pub const ANIMAL_PREVIEW_SECONDS: u64 = 90;
/// Shown by the app when the workers or model pinned at the start of a run
/// changed, most often because the app was updated mid-run. Saved work stays.
pub const PINS_CHANGED: &str = "This run was started by another version of Library Atlas or its model and cannot continue. Start a new run; the saved work is kept.";
pub const STAGES: &[PipelineStage] = &[
    PipelineStage::Import,
    PipelineStage::RegionalAssets,
    PipelineStage::Candidates,
    PipelineStage::ScoutBootstrap,
    PipelineStage::ExpandProbes,
    PipelineStage::ScoutFinal,
    PipelineStage::FaceReview,
    PipelineStage::EarlyDocuments,
    PipelineStage::Preview,
    PipelineStage::Freeze,
    PipelineStage::Observe,
    PipelineStage::MainDocuments,
    PipelineStage::Context,
    PipelineStage::Documents,
    PipelineStage::Reconcile,
    PipelineStage::Export,
];

/// Whether this workspace holds a run created under the current policy.
pub fn current(s: &Store) -> Result<bool> {
    Ok(s.get_json::<Value>("fresh_pipeline")?
        .is_some_and(|p| p["version"] == RUN_VERSION))
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub version: String,
    pub archives: Vec<PathBuf>,
    pub percent: f64,
    pub native_digest: String,
    pub inference_digest: String,
    pub model_digest: String,
    pub requested_max_seconds: Option<u64>,
    pub visual_max_seconds: Option<u64>,
    pub forecast: Value,
    pub stage: PipelineStage,
    pub state: RunState,
    pub started_ms: u64,
    pub updated_ms: u64,
    pub completed: Vec<PipelineStage>,
    pub outcomes: std::collections::BTreeMap<String, Value>,
    pub error: Option<String>,
    #[serde(default)]
    pub recoveries: Vec<Value>,
}
#[derive(Clone, Copy)]
pub struct Options<'a> {
    pub archives: &'a [PathBuf],
    pub native: &'a Path,
    pub inference: &'a Path,
    pub model: &'a Path,
    pub percent: f64,
    pub max_seconds: Option<u64>,
    pub stop_after: Option<&'a str>,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
pub fn saved(s: &Store) -> Result<Option<Plan>> {
    let plan = s.get_json::<Value>("fresh_pipeline")?;
    ensure!(
        plan.as_ref().is_none_or(|p| p["version"] == RUN_VERSION),
        "This workspace was created by an older Library Atlas run policy and cannot be resumed. Start a new run"
    );
    plan.map(serde_json::from_value)
        .transpose()
        .map_err(Into::into)
}
/// People and pets can be edited only while the run waits at the review.
/// Once Continue is confirmed the review is closed for good.
fn identity_review_open(plan: &Plan) -> bool {
    plan.stage == PipelineStage::FaceReview
        && plan.state == RunState::AwaitingFaceReview
        && !review_confirmed(plan)
}
pub(crate) fn review_confirmed(plan: &Plan) -> bool {
    plan.completed.contains(&PipelineStage::FaceReview)
        || plan
            .outcomes
            .get("face_review")
            .is_some_and(|v| v["confirmed_ms"].is_u64())
}

/// Refusal for people and pet edits: closed for good after Continue,
/// not yet open before the review.
pub(crate) fn ensure_identity_review_open(s: &Store) -> Result<()> {
    let plan = saved(s)?;
    ensure!(
        !plan.as_ref().is_some_and(review_confirmed),
        "review_closed: people and pets cannot be changed after Continue analysis"
    );
    ensure!(
        plan.as_ref().is_none_or(identity_review_open),
        "Face review opens after the image preview"
    );
    Ok(())
}

/// The workers and model the app would continue a run with. `pilot-status`
/// compares the ones given with the run's pins, so a run that can never
/// continue says so before anyone works on its review, and reads normally
/// again once the matching version is back.
#[derive(Clone, Copy, Default)]
pub struct Pins<'a> {
    pub native: Option<&'a Path>,
    pub inference: Option<&'a Path>,
    pub model: Option<&'a Path>,
}

#[derive(Clone, Copy, PartialEq)]
enum PinKind {
    Native,
    Inference,
    Model,
}
impl PinKind {
    fn key(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Inference => "inference",
            Self::Model => "model",
        }
    }
}

/// The full content digest a run pins: worker binaries and every model file.
fn pin_digest(kind: PinKind, path: &Path) -> Result<String> {
    Ok(match kind {
        PinKind::Model => digest(&serde_json::to_vec(&visual::fingerprint_model(path)?)?),
        _ => visual::file_digest(path)?,
    })
}

/// A cheap identity of a pinned file or model directory: path, size, inode
/// and modification time of every non-hidden file. When it is unchanged the
/// saved digest is reused instead of re-reading gigabytes of model weights.
fn pin_stamp(path: &Path) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
        let mut entries = std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            let meta = std::fs::metadata(&path)?;
            if meta.is_dir() {
                walk(root, &path, out)?;
            } else {
                out.push(format!(
                    "{}:{}:{}:{}.{}",
                    path.strip_prefix(root)?.display(),
                    meta.len(),
                    meta.ino(),
                    meta.mtime(),
                    meta.mtime_nsec()
                ));
            }
        }
        Ok(())
    }
    let root = std::fs::canonicalize(path)?;
    let meta = std::fs::metadata(&root)?;
    let mut parts = vec![root.display().to_string()];
    if meta.is_dir() {
        walk(&root, &root, &mut parts)?;
    } else {
        parts.push(format!(
            "{}:{}:{}.{}",
            meta.len(),
            meta.ino(),
            meta.mtime(),
            meta.mtime_nsec()
        ));
    }
    Ok(digest(parts.join("\n").as_bytes()))
}

fn pin_cache_path(s: &Store) -> PathBuf {
    s.root.join("pin-digests.json")
}

/// Remember a digest for the file's current identity. Only a cache: a failed
/// write costs one more full read later.
fn remember_pin(s: &Store, kind: PinKind, path: &Path, value: &str) {
    let Ok(stamp) = pin_stamp(path) else { return };
    let file = pin_cache_path(s);
    let mut cache: Value = std::fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    cache[kind.key()] = json!({"stamp": stamp, "digest": value});
    let _ = atomic_write(&file, cache.to_string().as_bytes());
}

/// The digest of a pinned file, reusing the saved one while its identity is
/// unchanged so status polls stay cheap.
fn cached_pin_digest(s: &Store, kind: PinKind, path: &Path) -> Result<String> {
    let stamp = pin_stamp(path)?;
    let cache: Option<Value> = std::fs::read(pin_cache_path(s))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    if let Some(entry) = cache.as_ref().map(|c| &c[kind.key()])
        && entry["stamp"] == stamp.as_str()
        && let Some(found) = entry["digest"].as_str()
    {
        return Ok(found.to_string());
    }
    let value = pin_digest(kind, path)?;
    remember_pin(s, kind, path, &value);
    Ok(value)
}

/// Whether any given worker or model differs from the run's pins. A run not
/// pinned yet, or a path that cannot be read now, is not reported here: the
/// run itself refuses it with the reason.
fn pins_changed(s: &Store, p: &Plan, pins: Pins) -> bool {
    if p.native_digest.is_empty() {
        return false;
    }
    [
        (PinKind::Native, pins.native, &p.native_digest),
        (PinKind::Inference, pins.inference, &p.inference_digest),
        (PinKind::Model, pins.model, &p.model_digest),
    ]
    .into_iter()
    .any(|(kind, path, pinned)| {
        path.is_some_and(|path| {
            cached_pin_digest(s, kind, path).is_ok_and(|current| &current != pinned)
        })
    })
}

pub fn status(s: &Store) -> Result<Value> {
    status_with_pins(s, Pins::default())
}

/// Run status, checked live against the workers and model given. While they
/// differ from the run's pins the review is closed and the run is not
/// resumable, with the reason to show; nothing is saved, so going back to the
/// matching version restores the run as it was.
pub fn status_with_pins(s: &Store, pins: Pins) -> Result<Value> {
    let Some(mut p) = saved(s)? else {
        return Ok(json!({"available":false}));
    };
    let pins_changed = pins_changed(s, &p, pins);
    if pins_changed {
        p.error = Some(PINS_CHANGED.into());
    }
    let image_estimate = super::eta::estimate(s, &p)?;
    let estimate = image_estimate.as_ref().map(|estimate| estimate.seconds);
    let kind = image_estimate.as_ref().map(|estimate| estimate.kind);
    let basis = image_estimate
        .as_ref()
        .map(|estimate| estimate.basis.as_str());
    let slowed = image_estimate
        .as_ref()
        .is_some_and(|estimate| estimate.slowed);
    // The app warns before an ownerless Continue, which only this allows.
    let review_open = identity_review_open(&p) && !pins_changed;
    let no_faces_found = review_open && scouting::no_faces_found(s)?;
    // A run whose pins changed fails on every resume; only a new run, or
    // the matching version, helps.
    let resumable = p.state.resumable() && !pins_changed;
    // Selected photos the run gave up on, so the app can say so plainly.
    let unobserved = p
        .outcomes
        .get("observe")
        .and_then(|o| o["unresolved_active"].as_u64());
    Ok(
        json!({"available":true,"checkpoint_seconds":checkpoint_seconds(&p),"identity_review_ready":review_open,"no_faces_found":no_faces_found,"remaining_estimate_seconds":estimate,"remaining_estimate_kind":kind,"estimate_basis":basis,"machine_slowed":slowed,"unobserved_photos":unobserved,"resumable":resumable,"pins_changed":pins_changed,"plan":p}),
    )
}

/// Classify available work using the same frozen/global limits as each executor.
/// A worker dying is resumable; exhausted repair/request allowances are terminal.
fn continuation(s: &Store, phase: PipelineStage) -> Result<PhaseState> {
    let _snapshot = s.snapshot()?;
    match phase {
        PipelineStage::Observe => observation_continuation(s),
        PipelineStage::Reconcile => crate::prediction::runtime::phase_state(s),
        _ => anyhow::bail!("Unsupported continuation stage: {phase}"),
    }
}
fn observation_continuation(s: &Store) -> Result<PhaseState> {
    let phase = PipelineStage::Observe;
    if saved(s)?.is_some_and(|p| {
        p.outcomes
            .get("automatic_gaps")
            .is_some_and(|v| v.get(phase.as_str()).is_some())
    }) {
        return Ok(PhaseState::CompleteWithGaps);
    }
    let Some(body) = s.get("visual_config")? else {
        return Ok(PhaseState::Pending);
    };
    let plan: Value = serde_json::from_str(&body)?;
    let version = digest(body.as_bytes());
    let repairs: i64 = s.db.query_row(
        "SELECT COALESCE(sum(max(attempts-1,0)),0) FROM visual_jobs WHERE phase='observe'",
        [],
        |r| r.get(0),
    )?;
    let current = visual::status(s)?;
    let unresolved = current["unresolved_active"].as_u64().unwrap_or(0) > 0;
    let room =
        visual::elapsed_seconds(s)? + 240. <= visual::configured_time_limit(s)?.unwrap_or(0) as f64;
    let repair_cap = plan["max_repairs"].as_u64().unwrap_or(0);
    if !unresolved {
        return Ok(PhaseState::Complete);
    }
    if !room {
        return Ok(PhaseState::BudgetExhausted);
    }
    let pending:i64=s.db.query_row("SELECT count(*) FROM visual_jobs WHERE phase=? AND version=? AND status IN ('queued','failed','running') AND attempts<2 AND (attempts=0 OR ? < ?) AND (phase!='observe' OR asset NOT IN (SELECT asset FROM exclusions WHERE active=1))",rusqlite::params![phase.as_str(),version,repairs,repair_cap as i64],|r|r.get(0))?;
    let recorded:i64=s.db.query_row("SELECT count(DISTINCT asset) FROM visual_jobs WHERE phase='observe' AND version=? AND asset NOT IN (SELECT asset FROM exclusions WHERE active=1)",[&version],|r|r.get(0))?;
    let missing = recorded < current["active"].as_i64().unwrap_or(0);
    Ok(if pending > 0 || missing {
        PhaseState::Pending
    } else {
        PhaseState::CompleteWithGaps
    })
}
fn save(s: &Store, p: &mut Plan) -> Result<()> {
    p.updated_ms = now();
    s.write(|tx| tx.set("fresh_pipeline", &serde_json::to_string(p)?))
}

// Only completed checkpoints contribute. Human review, pauses and downtime
// between invocations never count as analysis time.
fn checkpoint_seconds(plan: &Plan) -> f64 {
    plan.outcomes
        .values()
        .filter_map(|value| value.get("wall_seconds")?.as_f64())
        .sum()
}

fn scout_stage(s: &Store, native: &Path, progress: &mut impl FnMut(Progress)) -> Result<Value> {
    let start = Instant::now();
    let mut worker = Worker::start(native, &[])?;
    let first = scouting::run(s, &mut worker, &mut *progress)?;
    let failures = first["failed"].as_u64().unwrap_or_default() as usize;
    let mut result = first.clone();
    let mut retried = 0;
    if failures > 0 {
        let retry_start = Instant::now();
        progress(Progress::step(
            "Rechecking failed scans",
            0,
            failures,
            retry_start,
        ));
        result = scouting::run(s, &mut worker, |p| {
            progress(Progress {
                stage: "Rechecking failed scans".into(),
                completed: p.completed.saturating_sub(p.reused),
                total: failures,
                reused: 0,
                failed: p.failed,
                elapsed_seconds: retry_start.elapsed().as_secs_f64(),
            })
        })?;
        retried = result["attempted"].as_u64().unwrap_or_default();
        result["retry_seconds"] = result["elapsed_seconds"].clone();
        let mut done = Progress::step("Rechecking failed scans", failures, failures, retry_start);
        done.failed = result["failed"].as_u64().unwrap_or_default() as usize;
        progress(done);
    }
    // A retry sees the first pass's successes as cached. They were new work
    // in this stage, and each check counts only once toward completion.
    result["first_pass_failed"] = json!(failures);
    result["first_pass_seconds"] = first["elapsed_seconds"].clone();
    result["retry_attempts"] = json!(retried);
    result["attempted"] = json!(first["attempted"].as_u64().unwrap_or_default() + retried);
    result["reused"] = first["reused"].clone();
    result["elapsed_seconds"] = json!(start.elapsed().as_secs_f64());
    progress(Progress {
        stage: "native discovery".into(),
        completed: result["completed"].as_u64().unwrap_or_default() as usize,
        total: result["total"].as_u64().unwrap_or_default() as usize,
        failed: result["failed"].as_u64().unwrap_or_default() as usize,
        reused: result["reused"].as_u64().unwrap_or_default() as usize,
        elapsed_seconds: start.elapsed().as_secs_f64(),
    });
    Ok(result)
}

fn open_face_review(
    s: &Store,
    p: &mut Plan,
    native: &Path,
    progress: &mut impl FnMut(Progress),
) -> Result<Value> {
    // Native preview work must not hold the writer while it talks to a worker.
    // Save the stage first so cancellation resumes here, before any full analysis.
    if p.state == RunState::AwaitingFaceReview {
        return status(s);
    }
    p.stage = PipelineStage::FaceReview;
    p.state = RunState::Running;
    save(s, p)?;
    let start = Instant::now();
    if !p.outcomes.contains_key("initial_face_grouping") {
        progress(Progress::step("Grouping faces", 0, 1, start));
        let tx = s.edit()?;
        p.outcomes.insert(
            "initial_face_grouping".into(),
            scouting::refine_before_review(&tx)?,
        );
        save(s, p)?;
        tx.commit()?;
    }
    progress(Progress::step("Grouping faces", 1, 1, start));
    let animal_start = Instant::now();
    progress(Progress::step("Grouping pets", 0, 1, animal_start));
    let prepared = crate::animals::feedback::prepare_summary(s, native, ANIMAL_PREVIEW_SECONDS)
        .and_then(|preview| {
            ensure!(
                preview["ready"] == true,
                "Animal feedback preview has not settled"
            );
            Ok(preview)
        });
    let preview = match prepared {
        Ok(preview) => preview,
        Err(error) => {
            p.state = RunState::NeedsAttention;
            p.error = Some(format!("{error:#}"));
            save(s, p)?;
            return Err(error);
        }
    };
    progress(Progress::step("Grouping pets", 1, 1, animal_start));
    p.outcomes.insert("initial_animal_grouping".into(), preview);
    p.outcomes.insert(
        "review_preparation".into(),
        json!({"wall_seconds":start.elapsed().as_secs_f64()}),
    );
    p.state = RunState::AwaitingFaceReview;
    p.error = None;
    save(s, p)?;
    status(s)
}
/// Forecast from successful local runs with exactly the same model/worker pins.
/// A conservative fallback is explicit; this is an estimate, not a completion promise.
fn forecast(s: &Store, target: usize, model: &str, worker: &str, requested: Option<u64>) -> Value {
    let mut rates = vec![];
    if let Some(parent) = s.root.parent()
        && let Ok(entries) = std::fs::read_dir(parent)
    {
        for entry in entries.flatten().take(200) {
            let root = entry.path();
            if root == s.root
                || !std::fs::read(root.join("atlas.json"))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .is_some_and(|marker| marker["format"] == crate::model::FORMAT)
            {
                continue;
            }
            let db = root.join("atlas.sqlite3");
            if !db.is_file() {
                continue;
            }
            let Ok(c) = rusqlite::Connection::open_with_flags(
                db,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            ) else {
                continue;
            };
            let config: Result<String, _> = c.query_row(
                "SELECT value FROM state WHERE key='visual_config'",
                [],
                |r| r.get(0),
            );
            let Some(v) = config
                .ok()
                .and_then(|x| serde_json::from_str::<visual::Config>(&x).ok())
            else {
                continue;
            };
            if v.model_digest != model || v.worker_digest != worker {
                continue;
            }
            let n: i64 = c
                .query_row(
                    "SELECT count(*) FROM visual_jobs WHERE phase='observe' AND status='done' AND attempts>0",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if n < 10 {
                continue;
            }
            // A hard stop can leave only the last invocation in wall_seconds.
            // Use durable charges from all invocations, excluding native work,
            // interrupted reservations and preview results reused at zero cost.
            let seconds: f64 = c
                .query_row(
                    "SELECT COALESCE(sum(elapsed_ms),0)/1000.0
                 FROM runtime_ledger WHERE status='complete'
                   AND phase IN ('visual-preparation','visual-preflight','visual-startup',
                                 'visual-observation','visual-text-verification')
                 HAVING count(CASE WHEN phase='visual-observation' THEN 1 END)>0",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or_default();
            if seconds.is_finite() && seconds > 0. {
                rates.push(seconds / n as f64);
            }
        }
    }
    rates.sort_by(f64::total_cmp);
    let rate = rates.last().copied().unwrap_or(60.).clamp(5., 240.);
    let expected = (target as f64 * rate).ceil() as u64;
    let allowance =
        requested.unwrap_or(((expected as f64 * 1.2).ceil() as u64 + 300).clamp(900, 21600));
    json!({"selected_images":target,"seconds_per_image":rate,"matching_local_runs":rates.len(),"basis":if rates.is_empty(){"conservative 60 seconds/image fallback; no matching local measurement"}else{"slowest matching local model/worker measurement; 20% margin plus five minutes"},"observation_estimate_seconds":expected,"observation_allowance_seconds":allowance,"context_allowance_seconds":1800,"reconciliation_allowance_seconds":5400,"document_allowance_seconds":14400,"completion_first":true,"estimated_work_remains":"time forecasts do not discard healthy queued work; per-request attempts remain bounded","native_probes":"bounded separately by source/request counts; import/native time not included in image estimate","estimate_exceeds_cap":expected>allowance})
}

pub fn freeze_candidates(
    s: &Store,
    percent: f64,
    seed: &str,
    faces: usize,
    ocr: usize,
) -> Result<sampling::CandidatePlan> {
    let inv = evidence::active_inventory(s)?;
    let tx = s.edit()?;
    let plan = sampling::candidates_for_store(s, &inv, percent, seed, faces, ocr)?;
    let body = serde_json::to_string(&plan)?;
    let id = digest(body.as_bytes());
    if let Some(old) = s.get("candidates")? {
        ensure!(
            old == id,
            "Candidate policy is already frozen; use a fresh run to change it"
        );
    }
    tx.execute(
        "INSERT OR IGNORE INTO samples VALUES(?,?,?)",
        rusqlite::params![id, inv.snapshot, body],
    )?;
    tx.set("candidates", &id)?;
    tx.commit()?;
    atomic_write(&s.root.join("candidates.json"), body.as_bytes())?;
    Ok(plan)
}

/// Automatically consume recoverable checkpoints in the same user-started run.
/// Explicit stops and exhausted per-source attempts never receive fresh allowance.
fn finish_unavailable_phase(s: &Store, p: &mut Plan) -> Result<bool> {
    let stage = p.stage;
    if matches!(
        stage,
        PipelineStage::ScoutBootstrap | PipelineStage::ScoutFinal
    ) {
        let protocol = if let Some(protocol) = s.get("scout_version")? {
            protocol
        } else if let Some(info) = s.get("fresh_preflight")? {
            let info: Value = serde_json::from_str(&info)?;
            let Some(protocol) = info["native_protocol"].as_str() else {
                return Ok(false);
            };
            s.write(|tx| tx.set("scout_version", protocol))?;
            protocol.to_owned()
        } else {
            return Ok(false);
        };
        let candidates = scouting::plan(s)?;
        let transaction = s.edit()?;
        for (kind, candidates) in [
            ("faces", candidates.faces),
            ("ocr", candidates.ocr),
            ("animals", candidates.animals),
        ] {
            for asset in candidates {
                scouting::block_request(
                    s,
                    &asset,
                    kind,
                    &protocol,
                    "Native workers could not recover after restarting",
                )?;
            }
        }
        transaction.commit()?;
    } else if !matches!(
        stage,
        PipelineStage::EarlyDocuments
            | PipelineStage::Preview
            | PipelineStage::Observe
            | PipelineStage::MainDocuments
            | PipelineStage::Context
            | PipelineStage::Documents
            | PipelineStage::Reconcile
    ) {
        return Ok(false);
    }
    let gaps = p
        .outcomes
        .entry("automatic_gaps".into())
        .or_insert_with(|| json!({}));
    gaps[stage.as_str()] = json!({"reason":p.error.clone().unwrap_or_else(||"The phase repeatedly stopped without saving new results".into())});
    let outcome = p
        .outcomes
        .entry(stage.to_string())
        .or_insert_with(|| json!({}));
    outcome["state"] = json!("complete_with_gaps");
    if !p.completed.contains(&stage) {
        p.completed.push(stage);
    }
    let order = STAGES;
    p.stage = order
        .iter()
        .position(|s| *s == stage)
        .and_then(|i| order.get(i + 1))
        .copied()
        .context("Missing next automatic phase")?;
    p.state = RunState::Pending;
    p.error = None;
    save(s, p)?;
    Ok(true)
}

/// Run or resume the workspace's run. A fresh run snapshots prepared shared
/// analysis assets; a resume keeps the saved archives, pins and budgets.
pub fn run(
    s: &mut Store,
    o: Options<'_>,
    finish_review: bool,
    assets: Option<&Path>,
    progress: impl FnMut(Progress),
) -> Result<Value> {
    run_checked(s, o, finish_review, None, assets, progress)
}
pub fn run_checked(
    s: &mut Store,
    o: Options<'_>,
    finish_review: bool,
    expected_review: Option<&str>,
    assets: Option<&Path>,
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    let mut same_stage = None;
    let mut consecutive = 0;
    let mut last_successes = -1i64;
    loop {
        let result = run_once(s, o, finish_review, expected_review, assets, &mut progress);
        if o.stop_after.is_some() {
            return result;
        }
        if result.as_ref().is_ok_and(|value| {
            value["plan"]["stage"] == "regional_assets"
                && value["plan"]["state"] == "interrupted"
                && value["plan"]["outcomes"]["regional_assets"]["cancelled"] == true
        }) {
            // A deliberate stop is resumable, but is never an automatic retry.
            return result;
        }
        let mut unavailable_source = false;
        let recover = match &result {
            Ok(v) => v["plan"]["state"] == "interrupted",
            Err(e) => {
                unavailable_source = inventory::source_access(e);
                e.is::<crate::worker::OcrUnavailable>()
                    || e.is::<crate::worker::TransportFailure>()
                    || unavailable_source
                    || e.is::<crate::worker::NativeWorkerStopped>()
            }
        };
        if !recover {
            return result;
        }
        let mut p = saved(s)?.context("Missing recovery checkpoint")?;
        let completed: i64 = s.db.query_row("SELECT (SELECT count(*) FROM observations WHERE status='done')+(SELECT count(*) FROM visual_jobs WHERE status='done')+(SELECT count(*) FROM entries WHERE status='done')",[],|r|r.get(0))?;
        let successes = completed + crate::prediction::runtime::progress_token(s)? as i64;
        if same_stage == Some(p.stage) && successes == last_successes {
            consecutive += 1;
        } else {
            same_stage = Some(p.stage);
            consecutive = 1;
        }
        last_successes = successes;
        p.recoveries.push(json!({"stage":p.stage,"at_ms":now(),"automatic":true,"reason":p.error.clone().unwrap_or_else(||"unfinished durable work or changed review".into())}));
        if consecutive > 3 {
            if finish_unavailable_phase(s, &mut p)? {
                continue;
            }
            p.state = RunState::NeedsAttention;
            p.error=Some("Automatic recovery repeatedly stopped in the same phase. Saved work is intact; check the worker or source availability before resuming.".into());
            save(s, &mut p)?;
            return Err(anyhow::anyhow!(p.error.unwrap()));
        }
        p.state = RunState::Recovering;
        save(s, &mut p)?;
        progress(Progress {
            stage: format!(
                "Recovering {} automatically",
                p.stage.as_str().replace('_', " ")
            ),
            completed: p.completed.len(),
            total: STAGES.len(),
            reused: 0,
            failed: 0,
            elapsed_seconds: checkpoint_seconds(&p),
        });
        let delay_ms = if unavailable_source {
            2_000 * consecutive
        } else {
            250 * consecutive
        };
        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
    }
}

fn run_once(
    s: &mut Store,
    o: Options<'_>,
    finish_review: bool,
    expected_review: Option<&str>,
    assets: Option<&Path>,
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    ensure!(
        o.percent.is_finite() && o.percent > 0. && o.percent <= 100.,
        "Percentage must be in (0,100]"
    );
    ensure!(
        o.max_seconds.is_none_or(|n| (60..=21600).contains(&n)),
        "Visual budget must be 60..21600 seconds"
    );
    let stop_after = o.stop_after.map(str::parse::<PipelineStage>).transpose()?;
    ensure!(
        stop_after.is_none_or(|stage| STAGES.contains(&stage)),
        "Unknown checkpoint stage"
    );
    let mut previous = saved(s)?;
    crate::analysis_assets::validate_run_selection(s)?;
    ensure!(
        !finish_review || previous.is_some(),
        "No face review is waiting for approval"
    );
    if let Some(p) = previous.as_mut()
        && matches!(
            p.state,
            RunState::Complete | RunState::CompleteWithErrors | RunState::BudgetExhausted
        )
        && crate::prediction::runtime::phase_state(s)?.pending()
    {
        // Restored providers or changed analytical inputs resume the remaining
        // dossier allowance; upstream sample/image work stays frozen and cached.
        p.stage = PipelineStage::Reconcile;
        p.state = RunState::Pending;
        p.completed
            .retain(|stage| !matches!(stage, PipelineStage::Reconcile | PipelineStage::Export));
        save(s, p)?;
    }
    if previous.as_ref().is_some_and(|p| {
        matches!(
            p.state,
            RunState::Complete | RunState::CompleteWithErrors | RunState::BudgetExhausted
        )
    }) {
        return status(s);
    }
    let fresh = previous.is_none();
    let mut p = if let Some(p) = previous {
        ensure!(
            crate::execution::unattended(s)?,
            "Missing automatic run policy"
        );
        ensure!(
            o.archives.is_empty() || o.archives == p.archives,
            "Resume must use the saved archive set"
        );
        ensure!(
            o.percent == p.percent
                && o.max_seconds.is_none_or(
                    |n| Some(n) == p.requested_max_seconds || Some(n) == p.visual_max_seconds
                ),
            "Resume cannot change the frozen run budget/sample"
        );
        p
    } else {
        ensure!(
            !o.archives.is_empty(),
            "Select the export ZIP parts for a fresh run"
        );
        ensure!(
            s.get("inventory")?.is_none() && s.get("candidates")?.is_none(),
            "Use a new workspace for this fresh workflow"
        );
        let root = assets.context("A fresh run requires prepared shared analysis assets")?;
        crate::analysis_assets::freeze_for_new_regional_run(s, root)?;
        crate::execution::initialize_pilot(s, o.max_seconds, true)?;
        Plan {
            version: RUN_VERSION.into(),
            archives: o.archives.to_vec(),
            percent: o.percent,
            native_digest: String::new(),
            inference_digest: String::new(),
            model_digest: String::new(),
            requested_max_seconds: o.max_seconds,
            visual_max_seconds: None,
            forecast: Value::Null,
            stage: PipelineStage::Import,
            state: RunState::Pending,
            started_ms: now(),
            updated_ms: now(),
            completed: vec![],
            outcomes: Default::default(),
            error: None,
            recoveries: vec![],
        }
    };
    let order = STAGES;
    ensure!(
        stop_after.is_none_or(|stage| order.contains(&stage)),
        "Checkpoint is not part of the saved run policy"
    );
    // Save selected archives before hashing large model files so cancellation
    // is resumable. A saved run is left untouched: reopening the review must
    // not change it.
    if fresh {
        save(s, &mut p)?;
    }
    // The pins are checked before the review opens or Continue is saved: a run
    // whose workers or model changed (an app update mid-run) can never finish,
    // so it must not offer a review whose Continue then always fails.
    let pins = (|| -> Result<(String, String, String)> {
        Ok((
            pin_digest(PinKind::Native, o.native)?,
            pin_digest(PinKind::Inference, o.inference)?,
            pin_digest(PinKind::Model, o.model)?,
        ))
    })();
    let (native, inference, model) = match pins {
        Ok(v) => v,
        Err(e) => {
            p.state = RunState::NeedsAttention;
            p.error = Some(format!("{e:#}"));
            save(s, &mut p)?;
            return Err(e);
        }
    };
    // Nothing is saved on a mismatch: status reports it live from the
    // paths the app passes, and the matching version continues as before.
    if !p.native_digest.is_empty()
        && (p.native_digest != native || p.inference_digest != inference || p.model_digest != model)
    {
        anyhow::bail!(PINS_CHANGED);
    }
    // Seed the status cache so polls need not re-read the model.
    for (kind, path, value) in [
        (PinKind::Native, o.native, &native),
        (PinKind::Inference, o.inference, &inference),
        (PinKind::Model, o.model, &model),
    ] {
        remember_pin(s, kind, path, value);
    }
    let approved = p.completed.contains(&PipelineStage::FaceReview);
    ensure!(
        !finish_review || approved || p.stage == PipelineStage::FaceReview,
        "Finish initial scouting before approving face review"
    );
    ensure!(
        !finish_review
            || approved
            || p.outcomes
                .get("face_review")
                .is_some_and(|v| v["confirmed_ms"].is_u64())
            || (p.state == RunState::AwaitingFaceReview
                && p.outcomes
                    .get("initial_animal_grouping")
                    .is_some_and(|v| v["ready"] == true)),
        "Wait for people and pet preparation before continuing analysis"
    );
    if finish_review && !approved && !p.outcomes.contains_key("face_review") {
        // The report is written about the person marked "This is me". The
        // check and the confirmation share one write, so no edit slips between.
        let tx = s.edit()?;
        // Only a completed face scan that found no face at all leaves no one
        // to mark; that run continues without an owner. Hidden groups still
        // count as faces found.
        if let Some(token) = expected_review {
            let snapshot = crate::review::snapshot(s)?;
            ensure!(
                snapshot["token"] == token && snapshot["animals"]["ready"] == true,
                "review_changed: Review the updated choices before continuing."
            );
        }
        let excluded = crate::evidence::excluded(s)?;
        let owners = scouting::people(s)?
            .iter()
            .filter(|p| p.owner && p.faces.iter().any(|f| !excluded.contains(&f.asset)))
            .count();
        ensure!(
            owners == 1 || (owners == 0 && scouting::no_faces_found(s)?),
            "Mark one person as \u{201c}This is me\u{201d} before continuing analysis"
        );
        p.outcomes.insert(
            "face_review".into(),
            json!({"state":"confirmed","outcome":"user_confirmed","confirmed_ms":now()}),
        );
        // The review is closed from here on: a run stopped before its next
        // save (a quit, a crash, an app update) must come back as resumable,
        // not as a review that can no longer be edited or continued.
        p.state = RunState::Pending;
        save(s, &mut p)?;
        tx.commit()?;
    }
    let confirmed_ms = p
        .outcomes
        .get("face_review")
        .and_then(|v| v["confirmed_ms"].as_u64());
    let finish_review = finish_review || confirmed_ms.is_some();
    if p.stage == PipelineStage::FaceReview
        && !finish_review
        && p.state == RunState::AwaitingFaceReview
    {
        return open_face_review(s, &mut p, o.native, &mut progress);
    }
    p.native_digest = native;
    p.inference_digest = inference;
    p.model_digest = model;
    save(s, &mut p)?;
    if s.get("fresh_preflight")?.is_none() {
        match crate::preflight::run_with_progress(
            s,
            &p.archives,
            o.native,
            o.inference,
            o.model,
            &mut progress,
        ) {
            Ok(v) => {
                s.write(|tx| tx.set("fresh_preflight", &v.to_string()))?;
                p.outcomes.insert(
                    "preflight".into(),
                    json!({"wall_seconds":v["elapsed_seconds"]}),
                );
            }
            Err(e) => {
                p.state = RunState::NeedsAttention;
                p.error = Some(format!("{e:#}"));
                save(s, &mut p)?;
                return Err(e);
            }
        }
    }
    let begin = if p.stage == PipelineStage::Finished {
        order.len()
    } else {
        order
            .iter()
            .position(|x| *x == p.stage)
            .context("Unknown saved workflow phase")?
    };
    for (i, stage) in order.iter().copied().enumerate().skip(begin) {
        if stage == PipelineStage::FaceReview && !finish_review {
            return open_face_review(s, &mut p, o.native, &mut progress);
        }
        p.stage = stage;
        p.state = RunState::Running;
        p.error = None;
        save(s, &mut p)?;
        progress(Progress {
            stage: format!("Preparing {}", stage.as_str().replace('_', " ")),
            completed: i,
            total: order.len(),
            reused: 0,
            failed: 0,
            elapsed_seconds: checkpoint_seconds(&p),
        });
        let stage_start = Instant::now();
        let result = (|| -> Result<Value> {
            match stage {
                PipelineStage::Import => {
                    let mut worker = Worker::start(o.native, &[])?;
                    let preflight = s.get_json::<Value>("fresh_preflight")?;
                    let readable = preflight
                        .as_ref()
                        .and_then(|value| value.get("readable_archives"))
                        .map(|paths| serde_json::from_value::<Vec<PathBuf>>(paths.clone()))
                        .transpose()?;
                    let mut reused = 0;
                    let inv = inventory::import(
                        s,
                        readable.as_deref().unwrap_or(&p.archives),
                        Some(&mut worker),
                        None,
                        |event| {
                            if event.stage == "inventory" {reused = event.reused;}
                            progress(event)
                        },
                    )?;
                    crate::report::export(s, &s.root.join("inventory.md"))?;
                    let unavailable_parts = s
                        .get_json::<Vec<String>>("unavailable_archive_parts")?
                        .map_or(0, |parts| parts.len());
                    let unreadable_archives = unavailable_parts
                        + preflight
                            .as_ref()
                            .and_then(|value| value["unreadable_archives"].as_array())
                            .map_or(0, Vec::len);
                    Ok(
                        json!({"assets":inv.assets.len(),"complete":inv.complete,"unreadable_archives":unreadable_archives,
                            "reused_entries":reused, "failed_entries":inv.coverage.failed_entries,
                            "skipped_entries":inv.coverage.skipped_videos + inv.coverage.skipped_video_sidecars + inv.coverage.skipped_unsupported_entries}),
                    )
                }
                PipelineStage::RegionalAssets => crate::analysis_assets::regional::prepare_for_run(s, &mut progress),
                PipelineStage::Candidates => {
                    let plan = freeze_candidates(s, p.percent, "atlas-1", 2, 2)?;
                    p.forecast = forecast(
                        s,
                        plan.target,
                        &p.model_digest,
                        &p.inference_digest,
                        p.requested_max_seconds,
                    );
                    p.visual_max_seconds = p.forecast["observation_allowance_seconds"].as_u64();
                    Ok(json!({"target":plan.target,"forecast":p.forecast}))
                }
                PipelineStage::ScoutBootstrap | PipelineStage::ScoutFinal => {
                    scout_stage(s, o.native, &mut progress)
                }
                PipelineStage::ExpandProbes => sampling::complete_bootstrap(s),
                PipelineStage::EarlyDocuments | PipelineStage::MainDocuments => {
                    connected::extraction::run(s, o.inference, o.model, &mut progress)
                }
                PipelineStage::Preview => super::preview::run(s, o.inference, o.model, &mut progress),
                PipelineStage::FaceReview => {
                    if !p.outcomes.contains_key("initial_face_grouping") {
                        let tx = s.edit()?;
                        let grouping = scouting::refine_before_review(&tx)?;
                        tx.commit()?;
                        p.outcomes.insert("initial_face_grouping".into(), grouping);
                    }
                    Ok(json!({"state":"complete","outcome":if confirmed_ms.is_some(){"user_confirmed"}else{"automatic_unreviewed"},"confirmed_ms":confirmed_ms}))
                }
                PipelineStage::Freeze => {
                    scouting::freeze_identity_base(s)?;
                    Ok(serde_json::to_value(profile::freeze(s)?)?)
                }
                PipelineStage::Observe => {
                    visual::start_observe_width(s)?;
                    visual::enrich(
                        s,
                        o.native,
                        o.inference,
                        o.model,
                        p.visual_max_seconds
                            .context("Missing frozen image allowance")?,
                        true,
                        &mut progress,
                    )
                }
                // The dossier uses saved evidence only; no separate context pass runs.
                PipelineStage::Context => {
                    Ok(json!({"state":"complete","policy":"saved-evidence-only","new_sources":0}))
                }
                PipelineStage::Documents => connected::extraction::run(s, o.inference, o.model, &mut progress),
                PipelineStage::Reconcile => {
                    crate::prediction::runtime::run(s, o.native, o.inference, o.model, &mut progress)
                }
                PipelineStage::Export => crate::prediction::publication::export(s),
                PipelineStage::Finished => anyhow::bail!("Finished is not an executable stage"),
            }
        })().and_then(|mut payload| {
            if matches!(stage, PipelineStage::Observe | PipelineStage::Reconcile) {
                payload["state"] = json!(continuation(s, stage)?);
            }
            if payload.is_object() {
                let prior = p.outcomes.get(stage.as_str()).and_then(|v| v["wall_seconds"].as_f64()).unwrap_or(0.);
                payload["wall_seconds"] = json!(prior + stage_start.elapsed().as_secs_f64());
                if stage == PipelineStage::Observe {
                    payload["charged_seconds"] = payload["elapsed_seconds"].clone();
                    payload["elapsed_seconds"] = payload["wall_seconds"].clone();
                }
            }
            PhaseOutcome::from_value(stage, payload)
        });
        match result {
            Ok(outcome) => {
                p.outcomes.insert(stage.to_string(), outcome.payload);
                if outcome.state.pending() {
                    p.state = RunState::Interrupted;
                    save(s, &mut p)?;
                    return status(s);
                }
                if !p.completed.contains(&stage) {
                    p.completed.push(stage);
                }
            }
            Err(e) => {
                p.state = RunState::NeedsAttention;
                p.error = Some(format!("{e:#}"));
                save(s, &mut p)?;
                return Err(e);
            }
        }
        // Publish face-review readiness in the same transaction as regrouping.
        // An explicit stop at the preview retains its existing checkpoint.
        let next = order.get(i + 1).copied().unwrap_or(PipelineStage::Finished);
        if next == PipelineStage::FaceReview && !finish_review && stop_after != Some(stage) {
            return open_face_review(s, &mut p, o.native, &mut progress);
        }
        p.stage = next;
        p.state = RunState::Pending;
        save(s, &mut p)?;
        if stop_after == Some(stage) && i + 1 < order.len() {
            p.state = RunState::Interrupted;
            save(s, &mut p)?;
            return status(s);
        }
    }
    let start = Instant::now();
    progress(Progress::step("Checking the saved report", 0, 1, start));
    let status = finalize(s, p)?;
    progress(Progress::step("Checking the saved report", 1, 1, start));
    Ok(status)
}

/// Settle the run's terminal state. The checks rebuild the publication basis,
/// so they run outside the writer lock; the result commits only if no feedback
/// or edit landed meanwhile. After repeated contention the checks run under the
/// lock so the run still finishes.
fn finalize(s: &Store, p: Plan) -> Result<Value> {
    let start = Instant::now();
    const OPTIMISTIC_ATTEMPTS: usize = 2;
    for attempt in 0..=OPTIMISTIC_ATTEMPTS {
        let mut next = p.clone();
        let tx = if attempt == OPTIMISTIC_ATTEMPTS {
            let tx = s.edit()?;
            settle(s, &mut next)?;
            tx
        } else {
            let before = s.revision_token()?;
            settle(s, &mut next)?;
            let tx = s.edit()?;
            if s.revision_token()? != before {
                drop(tx);
                continue;
            }
            tx
        };
        if let Some(audit) = next.outcomes.get_mut("completion_audit") {
            audit["wall_seconds"] = json!(start.elapsed().as_secs_f64());
        }
        save(s, &mut next)?;
        tx.commit()?;
        return status(s);
    }
    unreachable!("the final attempt always settles under the writer lock")
}

/// Decide the terminal or reopened state from current saved work, without writing.
fn settle(s: &Store, p: &mut Plan) -> Result<()> {
    let current_observation = continuation(s, PipelineStage::Observe)?;
    if current_observation == PhaseState::Pending {
        p.stage = PipelineStage::Observe;
        p.state = RunState::Interrupted;
        p.completed.retain(|stage| {
            ![
                PipelineStage::Observe,
                PipelineStage::MainDocuments,
                PipelineStage::Context,
                PipelineStage::Documents,
                PipelineStage::Reconcile,
                PipelineStage::Export,
            ]
            .contains(stage)
        });
        return Ok(());
    }
    let mut current_visual = visual::status(s)?;
    current_visual["state"] = json!(current_observation);
    if let Some(wall) = p
        .outcomes
        .get("observe")
        .and_then(|v| v.get("wall_seconds"))
    {
        current_visual["charged_seconds"] = current_visual["elapsed_seconds"].clone();
        current_visual["wall_seconds"] = wall.clone();
        current_visual["elapsed_seconds"] = wall.clone();
    }
    p.outcomes.insert("observe".into(), current_visual);
    let current_reconciliation = continuation(s, PipelineStage::Reconcile)?;
    if current_reconciliation == PhaseState::Pending {
        p.stage = PipelineStage::Reconcile;
        p.state = RunState::Interrupted;
        p.completed
            .retain(|stage| ![PipelineStage::Reconcile, PipelineStage::Export].contains(stage));
        return Ok(());
    }
    let expected_revision = crate::prediction::publication::derive(s)?.1.basis_hash;
    // Older or partially migrated plans can lack an outcome; treat it as absent.
    let export = p.outcomes.get("export").unwrap_or(&Value::Null);
    if export["state"] != "refresh_needed" && export["revision"] != expected_revision {
        p.stage = PipelineStage::Export;
        p.state = RunState::Interrupted;
        p.completed.retain(|stage| *stage != PipelineStage::Export);
        return Ok(());
    }
    p.outcomes
        .get_mut("reconcile")
        .context("Missing reconciliation outcome")?["state"] = json!(current_reconciliation);
    p.outcomes
        .get_mut("reconcile")
        .context("Missing reconciliation outcome")?["stale"] = json!(false);
    // Live source exclusions may settle earlier failed work. Audit the active
    // queues now rather than preserving a stale stage summary as an error.
    let mut documents = connected::extraction::status(s)?;
    if p.outcomes
        .get("automatic_gaps")
        .is_some_and(|v| v.get("documents").is_some())
    {
        documents["state"] = json!("complete_with_gaps");
    }
    if let Some(wall) = p
        .outcomes
        .get("documents")
        .and_then(|v| v.get("wall_seconds"))
    {
        documents["wall_seconds"] = wall.clone();
    }
    p.outcomes.insert("documents".into(), documents);
    let audit = crate::prediction::runtime::final_audit(s)?;
    p.outcomes.insert("completion_audit".into(), audit);
    let observation = &p.outcomes["observe"];
    let rec = &p.outcomes["reconcile"];
    let budget_exhausted = p
        .outcomes
        .values()
        .any(|v| v["state"] == "budget_exhausted");
    let coverage_errors = p.outcomes["completion_audit"]["complete"] != true;
    let gaps = coverage_errors
        || p.outcomes.contains_key("automatic_gaps")
        || p.outcomes.get("import").unwrap_or(&Value::Null)["unreadable_archives"]
            .as_u64()
            .unwrap_or(0)
            > 0
        || observation["unresolved_active"].as_u64().unwrap_or(0) > 0
        || rec["successful_packets"] != rec["planned_packets"]
        || rec["stale"] == true
        || p.outcomes.iter().any(|(k, v)| {
            ["observe", "context", "documents", "reconcile"].contains(&k.as_str())
                && v["state"] != "complete"
        });
    p.state = if budget_exhausted {
        RunState::BudgetExhausted
    } else if gaps {
        RunState::CompleteWithErrors
    } else {
        RunState::Complete
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarted_observation_forecast_uses_complete_history_and_only_dispatched_photos() {
        let dir = tempfile::tempdir().unwrap();
        let old = Store::open(&dir.path().join("resumed")).unwrap();
        old.write(|tx| {
            tx.set("visual_config", &json!({"version":"fixture","contract":"fixture","model_digest":"m","worker_digest":"w","sample":"fixture","max_tokens":1,"max_seconds":99999,"max_repairs":3,"max_batch_width":1,"max_alignment_tokens":1,"max_input_tokens":1,"mode":"fixture"}).to_string())?;
            // Ninety completed before a hard stop. Only the last ten
            // contributed to the measured checkpoint after restart.
            tx.set("fresh_pipeline", &json!({"outcomes":{"observe":{"successful":100,"wall_seconds":600.0}}}).to_string())?;
            for i in 0..100 {
                tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context) VALUES(?,?,'observe','fixture','done',1,'{}')",rusqlite::params![format!("job-{i}"),format!("p{i}")])?;
                tx.execute("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-observation',?,60000,'complete',?)",rusqlite::params![i*60000,format!("job-{i}")])?;
            }
            tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context) VALUES('reuse','preview','observe','fixture','done',0,'{}')",[])?;
            tx.execute("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-observation',0,240000,'interrupted_upper_bound','lost'),('visual-native-source',0,900000,'complete','native')",[])?;
            Ok(())
        }).unwrap();
        let next = Store::open(&dir.path().join("new-run")).unwrap();
        let f = forecast(&next, 100, "m", "w", None);
        assert_eq!(f["matching_local_runs"], 1);
        assert_eq!(f["seconds_per_image"], 60.0);
        assert_eq!(f["observation_estimate_seconds"], 6000);
    }
}
