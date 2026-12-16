mod support;
use library_atlas::{
    model::digest,
    store::Store,
    workflow::{
        eta::{self, EstimateKind},
        pipeline::{Plan, RUN_VERSION},
        state::{PipelineStage, RunState},
    },
};
use serde_json::json;
use support::FixtureStore;

fn plan() -> Plan {
    Plan {
        version: RUN_VERSION.into(),
        archives: vec![],
        percent: 2.,
        native_digest: "native".into(),
        inference_digest: "worker".into(),
        model_digest: "model".into(),
        requested_max_seconds: None,
        visual_max_seconds: None,
        forecast: serde_json::Value::Null,
        stage: PipelineStage::Import,
        state: RunState::Running,
        started_ms: 1000,
        updated_ms: 1000,
        completed: vec![],
        outcomes: Default::default(),
        error: None,
        recoveries: vec![],
    }
}

fn sample(store: &Store, ids: &[&str]) {
    let selected: Vec<_> = ids
        .iter()
        .map(|id| json!({"asset":id,"reason":"fictional"}))
        .collect();
    store
        .seed(
            "INSERT INTO samples VALUES('sample','inventory',?)",
            [json!({"selected":selected}).to_string()],
        )
        .unwrap();
    store.set("visual_sample", "sample").unwrap();
}

fn job(store: &Store, id: &str, phase: &str, version: &str, state: &str, attempts: i64) {
    store.seed("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context) VALUES(?,?,?,?,?,?,'{}')",
        rusqlite::params![format!("{id}/{phase}/{version}"),id,phase,version,state,attempts]).unwrap();
}

fn timing(store: &Store, phase: &str, status: &str, start: i64, millis: i64) {
    store.seed("INSERT INTO runtime_ledger(phase,status,started_ms,elapsed_ms,detail) VALUES(?,?,?,?,'fixture')",
        rusqlite::params![phase,status,start,millis]).unwrap();
}

#[test]
fn initial_estimate_appears_during_import_then_uses_candidate_count() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    assert!(eta::estimate(&store, &p).unwrap().is_none());
    store
        .set("fresh_preflight", &json!({"photos":101}).to_string())
        .unwrap();
    let initial = eta::estimate(&store, &p).unwrap().unwrap();
    // Images: the share is ceil(101 × 2%) = 3; its focused sample is 2 at
    // 45 s each, with no preview, which a focused sample skips. Scan: faces on half of this small
    // library (51) and text on 6 photos, at 0.25 s each.
    assert!((initial.seconds - (90. + 57. * 0.25)).abs() < 1e-9);
    assert_eq!(initial.kind, EstimateKind::ScanAndImages);
    assert_eq!(
        serde_json::to_value(initial.kind).unwrap(),
        "scan_and_images"
    );
    assert!(
        initial
            .basis
            .starts_with("On-device scan estimate: 57 photos")
    );
    assert!(initial.basis.contains("archive photo count"));
    assert!(initial.basis.contains("Excludes archive import"));
    assert!(initial.basis.contains("after feedback"));
    // Scanned photos leave the estimate.
    store
        .seed(
            "INSERT INTO observations(request_id,asset,stage,version,status,attempts) VALUES('r1','A1','faces','v','done',1)",
            [],
        )
        .unwrap();
    let scanning = eta::estimate(&store, &p).unwrap().unwrap();
    assert!((scanning.seconds - (90. + 56. * 0.25)).abs() < 1e-9);
    // Once the scan is finished, only images count.
    p.completed.push(PipelineStage::ScoutFinal);
    let images = eta::estimate(&store, &p).unwrap().unwrap();
    assert_eq!(images.seconds, 90.);
    assert_eq!(images.kind, EstimateKind::InitialImages);
    p.stage = PipelineStage::ScoutBootstrap;
    p.forecast =
        json!({"selected_images":2,"seconds_per_image":7,"observation_allowance_seconds":999999});
    let candidate = eta::estimate(&store, &p).unwrap().unwrap();
    // A share of 2 focuses to 1 photo.
    assert_eq!(candidate.seconds, 45.);
    assert!(candidate.basis.contains("candidate image count"));
    assert!(candidate.basis.contains("prior runs"));
    assert!(candidate.basis.contains("current-run timing will replace"));
}

#[test]
fn feedback_wait_terminal_and_unknown_later_work_do_not_count_down() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.forecast = json!({"selected_images":10});
    p.stage = PipelineStage::FaceReview;
    p.state = RunState::AwaitingFaceReview;
    assert!(eta::estimate(&store, &p).unwrap().is_none());
    p.state = RunState::Running;
    // A share of 10 focuses to 4 photos and skips the preview.
    assert_eq!(eta::estimate(&store, &p).unwrap().unwrap().seconds, 180.);
    p.completed.push(PipelineStage::Observe);
    assert!(eta::estimate(&store, &p).unwrap().is_none());
    p.completed.clear();
    p.stage = PipelineStage::Finished;
    assert!(eta::estimate(&store, &p).unwrap().is_none());
    p.stage = PipelineStage::Export;
    p.state = RunState::CompleteWithGaps;
    assert!(eta::estimate(&store, &p).unwrap().is_none());
}

#[test]
fn actual_selection_exclusions_and_settled_jobs_replace_early_forecast() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.forecast = json!({"selected_images":100});
    sample(
        &store,
        &[
            "done",
            "excluded",
            "blocked",
            "exhausted",
            "retry",
            "queued",
        ],
    );
    job(&store, "done", "observe", "v", "done", 1);
    job(&store, "blocked", "observe", "v", "invalid_input", 0);
    job(&store, "exhausted", "observe", "v", "failed", 2);
    job(&store, "retry", "observe", "v", "failed", 1);
    store
        .seed("INSERT INTO exclusions VALUES('excluded',1,'fixture')", [])
        .unwrap();
    let estimate = eta::estimate(&store, &p).unwrap().unwrap();
    assert_eq!(estimate.seconds, 90.);
    assert!(estimate.basis.contains("actual active frozen selection"));
}

#[test]
fn measured_success_cost_counts_images_not_batches_and_ignores_reservations() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.stage = PipelineStage::Observe;
    p.forecast = json!({"selected_images":100});
    sample(&store, &["one", "two", "three", "four"]);
    job(&store, "one", "observe", "v", "done", 1);
    job(&store, "two", "observe", "v", "done", 1);
    timing(&store, "visual-observation", "complete", 1000, 30000); // Two images in one batch.
    timing(&store, "visual-observation", "failed", 1100, 10000);
    timing(
        &store,
        "visual-observation",
        "interrupted_upper_bound",
        1200,
        240000,
    );
    timing(&store, "visual-observation", "running", 1300, 240000);
    timing(&store, "visual-observation", "complete", 999, 900000); // Before this plan.
    timing(&store, "visual-native-source", "complete", 1400, 90000);
    let measured = eta::estimate(&store, &p).unwrap().unwrap();
    assert_eq!(measured.seconds, 40.); // (30 + 10) / 2 successful images × 2 remaining.
    assert_eq!(measured.kind, EstimateKind::MeasuredImages);
    assert_eq!(
        serde_json::to_value(measured.kind).unwrap(),
        "measured_images"
    );
}

#[test]
fn preview_timings_are_usable_but_one_success_is_still_initial() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.forecast = json!({"selected_images":3});
    p.stage = PipelineStage::Preview;
    job(&store, "one", "image-preview", "v", "done", 1);
    timing(&store, "image-preview", "complete", 1000, 10000);
    assert_eq!(
        eta::estimate(&store, &p).unwrap().unwrap().kind,
        EstimateKind::InitialImages
    );
    job(&store, "two", "image-preview", "v", "done", 1);
    timing(&store, "image-preview", "complete", 1100, 20000);
    // A share of 3 focuses to 2 photos; both preview images are done.
    assert_eq!(eta::estimate(&store, &p).unwrap().unwrap().seconds, 30.);
}

#[test]
fn pinned_selection_does_not_credit_unrelated_job_versions_or_models() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.forecast = json!({"selected_images":50});
    sample(&store, &["one", "two", "three"]);
    let config = json!({"model_digest":"model","worker_digest":"worker"}).to_string();
    store.set("visual_config", &config).unwrap();
    let version = digest(config.as_bytes());
    job(&store, "one", "observe", "old", "done", 1);
    job(&store, "two", "observe", "old", "done", 1);
    timing(&store, "visual-observation", "complete", 1000, 40000);
    assert_eq!(eta::estimate(&store, &p).unwrap().unwrap().seconds, 135.);
    job(&store, "one", "observe", &version, "done", 1);
    job(&store, "two", "observe", &version, "done", 1);
    p.model_digest = "different-model".into();
    let estimate = eta::estimate(&store, &p).unwrap().unwrap();
    assert_eq!(estimate.kind, EstimateKind::InitialImages);
    assert_eq!(estimate.seconds, 45.);
}

#[test]
fn estimate_is_read_only_and_never_opens_the_inventory_or_budget() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.forecast = json!({"selected_images":4});
    store
        .set("inventory", "unreadable-inventory-fixture")
        .unwrap();
    store.set("dossier_effort", "not parsed by an ETA").unwrap();
    store
        .seed(
            "INSERT INTO snapshots VALUES('unreadable-inventory-fixture','not JSON')",
            [],
        )
        .unwrap();
    let read = Store::open_read_snapshot(root.path()).unwrap();
    let files = || {
        ["atlas.sqlite3", "atlas.sqlite3-wal"]
            .map(|name| std::fs::read(root.path().join(name)).unwrap())
    };
    let before = files();
    for _ in 0..3 {
        assert_eq!(eta::estimate(&read, &p).unwrap().unwrap().seconds, 90.);
    }
    assert_eq!(before, files());
    assert_eq!(
        store.get("dossier_effort").unwrap().as_deref(),
        Some("not parsed by an ETA")
    );
}

#[test]
fn invalid_or_oversized_inputs_never_produce_unbounded_eta() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    store
        .set("fresh_preflight", &json!({"photos":100}).to_string())
        .unwrap();
    for percent in [0., -1., 101., f64::NAN, f64::INFINITY] {
        p.percent = percent;
        assert!(eta::estimate(&store, &p).unwrap().is_none());
    }
    p.forecast = json!({"selected_images":u64::MAX});
    assert!(eta::estimate(&store, &p).unwrap().is_none());
    p.forecast = json!({"selected_images":2});
    store
        .seed(
            "INSERT INTO samples VALUES('large','fixture',?)",
            ["x".repeat(8 * 1024 * 1024 + 1)],
        )
        .unwrap();
    store.set("visual_sample", "large").unwrap();
    assert_eq!(eta::estimate(&store, &p).unwrap().unwrap().seconds, 45.);
}

#[test]
fn a_slowed_machine_is_flagged_and_forecast_at_its_recent_pace() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.stage = PipelineStage::Observe;
    p.forecast = json!({"selected_images":100});
    let ids: Vec<String> = (0..22).map(|i| format!("photo{i}")).collect();
    sample(&store, &ids.iter().map(String::as_str).collect::<Vec<_>>());
    for (i, id) in ids.iter().take(20).enumerate() {
        job(&store, id, "observe", "v", "done", 1);
        // The first ten take 40 s, the latest ten 80 s: a throttled Mac.
        let millis = if i < 10 { 40_000 } else { 80_000 };
        timing(
            &store,
            "visual-observation",
            "complete",
            1000 + i as i64,
            millis,
        );
    }
    let estimate = eta::estimate(&store, &p).unwrap().unwrap();
    assert!(estimate.slowed);
    assert_eq!(estimate.seconds, 160.); // Two remaining at the recent 80 s.
}

#[test]
fn a_steady_machine_is_not_flagged() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.stage = PipelineStage::Observe;
    p.forecast = json!({"selected_images":100});
    let ids: Vec<String> = (0..22).map(|i| format!("photo{i}")).collect();
    sample(&store, &ids.iter().map(String::as_str).collect::<Vec<_>>());
    for (i, id) in ids.iter().take(20).enumerate() {
        job(&store, id, "observe", "v", "done", 1);
        timing(
            &store,
            "visual-observation",
            "complete",
            1000 + i as i64,
            45_000,
        );
    }
    let estimate = eta::estimate(&store, &p).unwrap().unwrap();
    assert!(!estimate.slowed);
    assert_eq!(estimate.seconds, 90.);
}

#[test]
fn request_deadlines_follow_the_measured_speed() {
    use library_atlas::visual::{REQUEST_FLOOR_SECONDS, paced_deadline};
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let deadline =
        |store: &Store| paced_deadline(store, "visual-observation", REQUEST_FLOOR_SECONDS).unwrap();
    assert_eq!(deadline(&store), 240); // Nothing measured yet.
    timing(&store, "visual-observation", "complete", 1000, 50_000);
    assert_eq!(deadline(&store), 240); // Fast requests keep the floor.
    timing(&store, "visual-observation", "complete", 1001, 130_000);
    assert_eq!(deadline(&store), 390); // Three times the slowest recent request.
    timing(&store, "visual-observation", "failed", 1002, 900_000);
    // A request that ran out of time doubles the allowance, at most twice.
    assert_eq!(deadline(&store), 780);
    timing(&store, "visual-observation", "failed", 1003, 900_000);
    assert_eq!(deadline(&store), 960);
    timing(&store, "visual-observation", "complete", 1004, 50_000);
    assert_eq!(deadline(&store), 390); // A completion resets it.
    timing(&store, "visual-observation", "complete", 1005, 600_000);
    assert_eq!(deadline(&store), 960); // At most four times the floor.
}

#[test]
fn batched_requests_are_forecast_per_photo() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.stage = PipelineStage::Observe;
    p.forecast = json!({"selected_images":100});
    let ids: Vec<String> = (0..42).map(|i| format!("photo{i}")).collect();
    sample(&store, &ids.iter().map(String::as_str).collect::<Vec<_>>());
    for id in ids.iter().take(40) {
        job(&store, id, "observe", "v", "done", 1);
    }
    // Ten requests of four photos each, 160 s a request: 40 s a photo.
    for i in 0..10 {
        store.seed("INSERT INTO runtime_ledger(phase,status,started_ms,elapsed_ms,detail) VALUES('visual-observation','complete',?,160000,?)",
            rusqlite::params![1000 + i, json!({"metrics":{"batch_width":4}}).to_string()]).unwrap();
    }
    let estimate = eta::estimate(&store, &p).unwrap().unwrap();
    assert_eq!(estimate.seconds, 80.); // Two remaining at 40 s, not 160 s.
}

#[test]
fn a_machine_that_speeds_up_is_forecast_at_its_recent_pace() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.stage = PipelineStage::Observe;
    p.forecast = json!({"selected_images":100});
    let ids: Vec<String> = (0..62).map(|i| format!("photo{i}")).collect();
    sample(&store, &ids.iter().map(String::as_str).collect::<Vec<_>>());
    for (i, id) in ids.iter().take(60).enumerate() {
        job(&store, id, "observe", "v", "done", 1);
        // The first thirty take 80 s while charging, the latest thirty 40 s.
        let millis = if i < 30 { 80_000 } else { 40_000 };
        timing(
            &store,
            "visual-observation",
            "complete",
            1000 + i as i64,
            millis,
        );
    }
    let estimate = eta::estimate(&store, &p).unwrap().unwrap();
    assert!(!estimate.slowed);
    assert_eq!(estimate.seconds, 80.); // Two remaining at the recent 40 s.
}

#[test]
fn queued_documents_count_at_their_own_pace() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.stage = PipelineStage::EarlyDocuments;
    p.completed.push(PipelineStage::ScoutFinal);
    for (i, state) in ["queued", "queued", "running", "done"].iter().enumerate() {
        job(&store, &format!("d{i}"), "profile-extract", "v", state, 1);
    }
    // Three documents left at the initial 30 s each; no image count yet.
    let initial = eta::estimate(&store, &p).unwrap().unwrap();
    assert_eq!(initial.seconds, 90.);
    assert!(initial.basis.contains("3 queued documents"));
    // A full window of measured requests replaces the default.
    for i in 0..10 {
        timing(&store, "connected-request", "complete", 1000 + i, 20000);
    }
    assert_eq!(eta::estimate(&store, &p).unwrap().unwrap().seconds, 60.);
}

#[test]
fn the_report_is_bounded_by_its_remaining_allowance() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut p = plan();
    p.stage = PipelineStage::Reconcile;
    p.completed = vec![PipelineStage::ScoutFinal, PipelineStage::Observe];
    // Image analysis over and no ledger yet: nothing known.
    assert!(eta::estimate(&store, &p).unwrap().is_none());
    let ledger = json!({
        "policy": {"comparisons": 10, "initial_comparisons": 5, "enrichments": 4,
                   "initial_enrichments": 2, "additional_sources": 3,
                   "text_runtime_ms": 3_600_000, "followup_runtime_ms": 120_000},
        "comparison_jobs": ["c1"], "enrichment_jobs": ["e1"], "visual_sources": ["v1"],
        "text_charged_ms": 80_000, "followup_charged_ms": 60_000
    });
    store
        .seed(
            "INSERT INTO derived_plans VALUES('dossier-run-ledger-v1','dossier-ledger-v1','r',?)",
            [ledger.to_string()],
        )
        .unwrap();
    let report = eta::estimate(&store, &p).unwrap().unwrap();
    // Text: 9 + 3 = 12 jobs at the measured 40 s. Follow-up: 2 photos at the
    // initial 45 s, capped by the 60 s of follow-up time left.
    assert_eq!(report.seconds, 12. * 40. + 60.);
    assert_eq!(report.kind, EstimateKind::Report);
    assert_eq!(serde_json::to_value(report.kind).unwrap(), "report");
    assert!(
        report
            .basis
            .contains("at most 12 text jobs and 2 follow-up photos")
    );
    // Export and the finished report have no estimate.
    p.stage = PipelineStage::Export;
    assert!(eta::estimate(&store, &p).unwrap().is_none());
}

#[test]
fn the_planned_focused_sample_counts_a_few_photos_per_named_person() {
    use library_atlas::profile::planned_focused_size;
    // A small share: a third of it with the owner plus a twentieth.
    assert_eq!(planned_focused_size(3), 2);
    assert_eq!(planned_focused_size(60), 23);
    // A larger share expects the most the pair tiers take (twelve named
    // people at four photos, eighteen at two: 84), not a third of the share,
    // plus a twentieth of it.
    assert_eq!(planned_focused_size(300), 84 + 15);
    assert_eq!(planned_focused_size(3_000), 84 + 150);
    // Up to 252 photos, a third of the share is the smaller bound.
    assert_eq!(planned_focused_size(150), 50 + 8);
    // Never more than the share.
    assert_eq!(planned_focused_size(1), 1);
}
