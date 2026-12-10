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
    assert_eq!(initial.seconds, 135.); // ceil(101 × 2%) × 45.
    assert_eq!(initial.kind, EstimateKind::InitialImages);
    assert_eq!(
        serde_json::to_value(initial.kind).unwrap(),
        "initial_images"
    );
    assert!(initial.basis.contains("archive photo count"));
    assert!(initial.basis.contains("Excludes archive import"));
    assert!(initial.basis.contains("after feedback"));
    p.stage = PipelineStage::ScoutBootstrap;
    p.forecast =
        json!({"selected_images":2,"seconds_per_image":7,"observation_allowance_seconds":999999});
    let candidate = eta::estimate(&store, &p).unwrap().unwrap();
    assert_eq!(candidate.seconds, 90.);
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
    assert_eq!(eta::estimate(&store, &p).unwrap().unwrap().seconds, 450.);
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
    assert_eq!(eta::estimate(&store, &p).unwrap().unwrap().seconds, 45.);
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
        assert_eq!(eta::estimate(&read, &p).unwrap().unwrap().seconds, 180.);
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
    assert_eq!(eta::estimate(&store, &p).unwrap().unwrap().seconds, 90.);
}
