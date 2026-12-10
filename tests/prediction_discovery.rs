use library_atlas::{
    prediction::{
        jobs::{self, JobInput, TaskKind, Tranche},
        policy::{self, EffortPolicy},
    },
    store::Store,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
fn input(source: &str) -> JobInput {
    JobInput {
        task: TaskKind::Observe,
        selected_input: json!({"source":source}),
        dependencies: BTreeSet::new(),
        source_id: Some(source.into()),
        stages: BTreeSet::new(),
        aliases: BTreeMap::new(),
        worker_version: "mock".into(),
        model_version: "mock".into(),
        prompt_version: "fixture".into(),
        policy_version: policy::EFFORT.into(),
    }
}
fn selection(id: &str, start: usize, broad: usize) -> Tranche {
    Tranche {
        id: id.into(),
        sources: (start..start + 6).map(|n| format!("s{n}")).collect(),
        broad_sources: (start..start + broad).map(|n| format!("s{n}")).collect(),
        broad_exhausted: false,
    }
}
#[test]
fn dispatch_requires_saved_tranche_preserves_broad_slots_and_charges_failed_sources() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    store
        .write(|tx| {
            jobs::freeze(
                tx,
                EffortPolicy::freeze(10, (0..20).map(|n| format!("s{n}")).collect()),
            )
        })
        .unwrap();
    assert!(jobs::reserve(&store, input("s0"), false, 1).is_err());
    assert!(jobs::authorize_tranche(&store, selection("one", 0, 2)).is_err());
    jobs::checkpoint(&store, "initial", "basis", true, None).unwrap();
    assert!(jobs::authorize_tranche(&store, selection("one", 0, 0)).is_err());
    let tranche = selection("one", 0, 2);
    jobs::authorize_tranche(&store, tranche.clone()).unwrap();
    jobs::authorize_tranche(&store, tranche).unwrap();
    for source in ["s0", "s1", "s2", "s3", "s4", "s5"] {
        let job = jobs::reserve(&store, input(source), false, 1).unwrap();
        jobs::settle(
            &store,
            &job.id,
            12,
            Err("fictional failure".into()),
            false,
            |_, _| Ok(None),
        )
        .unwrap();
    }
    assert!(jobs::reserve(&store, input("s6"), false, 1).is_err());
    let budget = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(budget.visual_sources.len(), 6);
    assert_eq!(budget.broad_sources.len(), 2);
    assert_eq!(budget.followup_charged_ms, 72);
    jobs::checkpoint(&store, "one", "basis", true, Some(false)).unwrap();
    assert!(jobs::authorize_tranche(&store, selection("two", 6, 2)).is_err());
    // Re-reading or rewriting a checkpoint cannot give the source slots back.
    jobs::checkpoint(&store, "one", "basis", true, Some(true)).unwrap();
    assert_eq!(
        jobs::ledger(&store).unwrap().unwrap().visual_sources.len(),
        6
    );
}
#[test]
fn two_no_gain_rounds_stop_before_more_allowance_is_spent() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    store
        .write(|tx| {
            jobs::freeze(
                tx,
                EffortPolicy::freeze(200, (0..100).map(|n| format!("s{n}")).collect()),
            )
        })
        .unwrap();
    jobs::checkpoint(&store, "initial", "basis", true, None).unwrap();
    for (id, start, broad) in [("one", 0, 4), ("two", 6, 0)] {
        jobs::authorize_tranche(&store, selection(id, start, broad)).unwrap();
        for n in start..start + 6 {
            let job = jobs::reserve(&store, input(&format!("s{n}")), false, 1).unwrap();
            jobs::settle(
                &store,
                &job.id,
                1,
                Ok(json!({"no_relevant_evidence":true})),
                false,
                |_, _| Ok(None),
            )
            .unwrap();
        }
        jobs::checkpoint(
            &store,
            id,
            "unchanged independent evidence",
            true,
            Some(false),
        )
        .unwrap();
    }
    let before = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(before.policy.additional_sources, 20);
    assert_eq!(before.visual_sources.len(), 12);
    assert!(jobs::authorize_tranche(&store, selection("three", 12, 0)).is_err());
    assert_eq!(
        jobs::ledger(&store).unwrap().unwrap().followup_charged_ms,
        before.followup_charged_ms
    );
}
#[test]
fn native_reservation_failure_rolls_back_shared_job_and_runtime() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    store
        .write(|tx| {
            jobs::freeze(
                tx,
                EffortPolicy::freeze(10, (0..20).map(|n| format!("s{n}")).collect()),
            )
        })
        .unwrap();
    jobs::checkpoint(&store, "initial", "basis", true, None).unwrap();
    jobs::authorize_tranche(&store, selection("one", 0, 2)).unwrap();
    let mut request = input("s0");
    request.task = TaskKind::Probe;
    request.stages.insert("faces".into());
    let id = request.id().unwrap();
    assert!(
        jobs::reserve_adopting(&store, request, false, 1, |_, _| anyhow::bail!(
            "Concurrent native stage change"
        ))
        .is_err()
    );
    assert!(jobs::load(&store, &id).unwrap().is_none());
    assert_eq!(
        jobs::ledger(&store).unwrap().unwrap().followup_charged_ms,
        0
    );
}
