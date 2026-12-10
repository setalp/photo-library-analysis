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
    time::{SystemTime, UNIX_EPOCH},
};

/// The one supported run policy: import, regional map assets, people/pet
/// feedback, then the predictive dossier. Older saved policies are not resumed.
pub const RUN_VERSION: &str = "atlas-feedback-dossier-4";
pub const ANIMAL_PREVIEW_SECONDS: u64 = 90;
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
        "This workspace was created by an older Library Atlas run policy and cannot be resumed. Saved reports remain available read-only; start a new run"
    );
    plan.map(serde_json::from_value)
        .transpose()
        .map_err(Into::into)
}
fn identity_review_open(plan: &Plan) -> bool {
    (plan.stage == PipelineStage::FaceReview && plan.state == RunState::AwaitingFaceReview)
        || plan.completed.contains(&PipelineStage::FaceReview)
}

pub(crate) fn identity_review_ready(s: &Store) -> Result<bool> {
    Ok(saved(s)?.as_ref().is_none_or(identity_review_open))
}

pub fn status(s: &Store) -> Result<Value> {
    let Some(p) = saved(s)? else {
        return Ok(json!({"available":false}));
    };
    let image_estimate = super::eta::estimate(s, &p)?;
    let estimate = image_estimate.as_ref().map(|estimate| estimate.seconds);
    let kind = image_estimate.as_ref().map(|estimate| estimate.kind);
    let basis = image_estimate
        .as_ref()
        .map(|estimate| estimate.basis.as_str());
    Ok(
        json!({"available":true,"identity_review_ready":identity_review_open(&p),"remaining_estimate_seconds":estimate,"remaining_estimate_kind":kind,"estimate_basis":basis,"resumable":p.state.resumable(),"plan":p}),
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

fn open_face_review(s: &Store, p: &mut Plan, native: &Path) -> Result<Value> {
    // Native preview work must not hold the writer while it talks to a worker.
    // Save the stage first so cancellation resumes here, before any full analysis.
    if p.state == RunState::AwaitingFaceReview {
        return status(s);
    }
    p.stage = PipelineStage::FaceReview;
    p.state = RunState::Running;
    save(s, p)?;
    if !p.outcomes.contains_key("initial_face_grouping") {
        let tx = s.edit()?;
        p.outcomes.insert(
            "initial_face_grouping".into(),
            scouting::refine_before_review(&tx)?,
        );
        save(s, p)?;
        tx.commit()?;
    }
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
    p.outcomes.insert("initial_animal_grouping".into(), preview);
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
                    "SELECT count(*) FROM visual_jobs WHERE phase='observe' AND status='done'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let millis:i64=c.query_row("SELECT COALESCE(sum(elapsed_ms),0) FROM runtime_ledger WHERE phase IN ('visual-preparation','visual-preflight','visual-startup','visual-observation','visual-text-verification','visual-native-source')",[],|r|r.get(0)).unwrap_or(0);
            if n >= 10 && millis > 0 {
                rates.push(millis as f64 / 1000. / n as f64);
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
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    let mut same_stage = None;
    let mut consecutive = 0;
    let mut last_successes = -1i64;
    loop {
        let result = run_once(s, o, finish_review, assets, &mut progress);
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
            elapsed_seconds: now().saturating_sub(p.started_ms) as f64 / 1000.,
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
        p.outcomes.insert(
            "face_review".into(),
            json!({"state":"confirmed","outcome":"user_confirmed","confirmed_ms":now()}),
        );
        save(s, &mut p)?;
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
        return open_face_review(s, &mut p, o.native);
    }
    // Save selected archives before hashing large model files so cancellation is resumable.
    save(s, &mut p)?;
    let pins = (|| -> Result<(String, String, String)> {
        Ok((
            visual::file_digest(o.native)?,
            visual::file_digest(o.inference)?,
            digest(&serde_json::to_vec(&visual::fingerprint_model(o.model)?)?),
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
    ensure!(
        p.native_digest.is_empty()
            || (p.native_digest == native
                && p.inference_digest == inference
                && p.model_digest == model),
        "Pinned workers/model changed; saved work is preserved"
    );
    p.native_digest = native;
    p.inference_digest = inference;
    p.model_digest = model;
    save(s, &mut p)?;
    if s.get("fresh_preflight")?.is_none() {
        progress(Progress {
            stage: "Preflight: checking archives, storage and local model".into(),
            completed: 0,
            total: 1,
            reused: 0,
            failed: 0,
            elapsed_seconds: 0.,
        });
        match crate::preflight::run(s, &p.archives, o.native, o.inference, o.model) {
            Ok(v) => {
                s.write(|tx| tx.set("fresh_preflight", &v.to_string()))?;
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
            return open_face_review(s, &mut p, o.native);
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
            elapsed_seconds: now().saturating_sub(p.started_ms) as f64 / 1000.,
        });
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
                    let inv = inventory::import(
                        s,
                        readable.as_deref().unwrap_or(&p.archives),
                        Some(&mut worker),
                        None,
                        &mut progress,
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
                        json!({"assets":inv.assets.len(),"complete":inv.complete,"unreadable_archives":unreadable_archives}),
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
                    let mut worker = Worker::start(o.native, &[])?;
                    scouting::run(s, &mut worker, &mut progress)?;
                    scouting::run(s, &mut worker, &mut progress)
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
                    visual::set_batch_width_limit(s, 1)?;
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
            return open_face_review(s, &mut p, o.native);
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
    finalize(s, p)
}

/// Settle the run's terminal state. The checks rebuild the publication basis,
/// so they run outside the writer lock; the result commits only if no feedback
/// or edit landed meanwhile. After repeated contention the checks run under the
/// lock so the run still finishes.
fn finalize(s: &Store, p: Plan) -> Result<Value> {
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
