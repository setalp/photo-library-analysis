//! Relationship scene jobs share the run's one dossier ledger. The named
//! relationship pass was removed: its jobs, left in older workspaces, are
//! never charged against, reserved under or recovered into the run's ledger.
use library_atlas::{
    prediction::{
        discovery,
        jobs::{self, FailureKind, JobInput, TaskKind},
        persistence::{self, RecordKind},
        policy::{self, EffortPolicy},
    },
    store::Store,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const RETIRED: &str =
    "relationship-refinement-v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn scene(version: &str, source: &str, n: usize) -> JobInput {
    JobInput {
        task: TaskKind::Observe,
        selected_input: json!({"version":"relationship-scene-v1","source_id":source,"fixture_revision":n}),
        dependencies: BTreeSet::new(),
        source_id: Some(source.into()),
        stages: BTreeSet::new(),
        aliases: BTreeMap::new(),
        worker_version: "fictional-worker-pin".into(),
        model_version: "fictional-model-pin".into(),
        prompt_version: "relationship-scene-v1".into(),
        policy_version: version.into(),
    }
}
fn setup() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    store
        .write(|tx| jobs::freeze(tx, EffortPolicy::freeze(10, BTreeSet::new())))
        .unwrap();
    (root, store)
}
fn settle(store: &Store, job: &jobs::Job, elapsed: u64) -> jobs::Job {
    jobs::settle(
        store,
        &job.id,
        elapsed,
        Ok(json!({"fictional":"validated result"})),
        false,
        |_, _| Ok(None),
    )
    .unwrap()
}

#[test]
fn retired_named_pass_versions_are_refused() {
    let (_root, store) = setup();
    let original = jobs::ledger(&store).unwrap();
    assert!(jobs::ledger_for_policy(&store, RETIRED).is_err());
    assert!(jobs::reserve(&store, scene(RETIRED, "already-observed-a", 0), false, 0).is_err());
    assert!(jobs::recover_for_policy(&store, RETIRED).is_err());
    assert_eq!(jobs::ledger(&store).unwrap(), original);
}

#[test]
fn a_retired_running_job_is_neither_charged_nor_recovered_into_the_run_ledger() {
    let (root, store) = setup();
    // Reserve under the run's policy, then rewrite the saved job as if an older
    // build had left it running under the removed named pass.
    let job = jobs::reserve(
        &store,
        scene(policy::EFFORT, "already-observed-a", 0),
        false,
        0,
    )
    .unwrap();
    let mut retired = job.clone();
    retired.input.policy_version = RETIRED.into();
    store
        .write(|tx| persistence::runtime(tx, RecordKind::Job, &job.id, &retired))
        .unwrap();
    let before = jobs::ledger(&store).unwrap().unwrap();
    drop(store);
    let store = Store::open(root.path()).unwrap();
    assert_eq!(jobs::recover(&store).unwrap(), 0);
    assert_eq!(jobs::ledger(&store).unwrap().unwrap(), before);
    // Its charge does not shrink the run's relationship scene allowance.
    let next = jobs::reserve(
        &store,
        scene(policy::EFFORT, "already-observed-b", 0),
        false,
        0,
    )
    .unwrap();
    assert_eq!(next.attempts[0].reserved_ms, policy::MODEL_DEADLINE_MS);
}

#[test]
fn scene_subcap_counts_interrupted_reservations() {
    let (root, store) = setup();
    let original_policy = jobs::ledger(&store).unwrap().unwrap().policy;
    let first = jobs::reserve(
        &store,
        scene(policy::EFFORT, "already-observed-a", 0),
        false,
        0,
    )
    .unwrap();
    assert_eq!(first.attempts[0].reserved_ms, 360_000);
    settle(&store, &first, 360_000);
    let second = jobs::reserve(
        &store,
        scene(policy::EFFORT, "already-observed-b", 0),
        false,
        0,
    )
    .unwrap();
    assert_eq!(second.attempts[0].reserved_ms, 240_000);
    drop(store);
    let store = Store::open(root.path()).unwrap();
    assert_eq!(jobs::recover(&store).unwrap(), 1);
    let ledger = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(ledger.policy, original_policy);
    assert_eq!(ledger.followup_charged_ms, 600_000);
    assert!(ledger.followup_charged_ms < ledger.policy.followup_runtime_ms);
    assert!(jobs::reserve(&store, scene(policy::EFFORT, "third-source", 0), false, 0).is_err());
    assert_eq!(
        jobs::reserve(&store, first.input.clone(), false, 0)
            .unwrap()
            .attempts
            .len(),
        1
    );
    assert_eq!(jobs::ledger(&store).unwrap().unwrap(), ledger);
}

#[test]
fn scene_source_attempt_cap_survives_changed_input_ids_and_stays_out_of_discovery_records() {
    let (_root, store) = setup();
    for n in 0..2 {
        let job = jobs::reserve(
            &store,
            scene(policy::EFFORT, "already-observed-a", n),
            false,
            0,
        )
        .unwrap();
        settle(&store, &job, 1);
    }
    assert!(
        jobs::reserve(
            &store,
            scene(policy::EFFORT, "already-observed-a", 2),
            false,
            0
        )
        .is_err()
    );
    assert!(discovery::records(&store).unwrap().is_empty());
    let ledger = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(
        ledger.stage_attempts["relationship-scene/already-observed-a"],
        2
    );
    assert!(ledger.visual_sources.is_empty() && ledger.probe_sources.is_empty());
}

#[test]
fn scene_branch_uses_remaining_allowance_without_consuming_discovery_slots() {
    let (_root, store) = setup();
    let original = jobs::ledger(&store).unwrap().unwrap();
    let request = scene(policy::EFFORT, "already-observed-a", 0);
    assert!(
        jobs::reserve_adopting(&store, request.clone(), false, 0, |_, _| anyhow::bail!(
            "changed owner/source eligibility"
        ))
        .is_err()
    );
    assert_eq!(jobs::ledger(&store).unwrap().unwrap(), original);
    let job = jobs::reserve(&store, request, false, 0).unwrap();
    settle(&store, &job, 30_000);
    let after = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(after.policy, original.policy);
    assert_eq!(after.visual_sources, original.visual_sources);
    assert_eq!(after.active_tranche, original.active_tranche);
    assert_eq!(after.round, original.round);
    assert_eq!(after.followup_charged_ms, 30_000);
    assert_eq!(
        after.stage_attempts["relationship-scene/already-observed-a"],
        1
    );
    let mut ordinary = scene(policy::EFFORT, "already-observed-b", 0);
    ordinary.prompt_version = "question-discovery-v1".into();
    assert!(jobs::reserve(&store, ordinary, false, 0).is_err());
}

#[test]
fn scene_schema_repair_uses_same_source_two_attempts_and_no_refill() {
    let (_root, store) = setup();
    let request = scene(policy::EFFORT, "already-observed-a", 0);
    let first = jobs::reserve(&store, request.clone(), false, 0).unwrap();
    jobs::settle_classified(
        &store,
        &first.id,
        1_000,
        Err("fictional schema failure".into()),
        true,
        Some(FailureKind::Schema),
        |_, _| Ok(None),
    )
    .unwrap();
    let repair = jobs::reserve(&store, request.clone(), true, 2_000).unwrap();
    assert!(repair.attempts[1].repair);
    settle(&store, &repair, 2_000);
    let budget = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(budget.followup_charged_ms, 3_000);
    assert_eq!(budget.repair_count, 1);
    assert_eq!(
        budget.stage_attempts["relationship-scene/already-observed-a"],
        2
    );
    assert_eq!(
        jobs::reserve(&store, request, false, 4_000)
            .unwrap()
            .attempts
            .len(),
        2
    );
    assert_eq!(jobs::ledger(&store).unwrap().unwrap(), budget);
}
