use library_atlas::{
    prediction::{
        discovery,
        jobs::{self, FailureKind, JobInput, JobStatus, TaskKind},
        policy::{self, EffortPolicy},
    },
    store::Store,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

fn policy_id() -> String {
    format!("{}{}", jobs::COMPARISON_PASS_PREFIX, "a".repeat(64))
}
fn sources() -> BTreeSet<String> {
    BTreeSet::from(["already-observed-a".into(), "already-observed-b".into()])
}
fn input(version: &str, n: usize) -> JobInput {
    JobInput {
        task: TaskKind::Comparison,
        selected_input: json!({"domain":"relationships","fixture_question":n}),
        dependencies: BTreeSet::new(),
        source_id: None,
        stages: BTreeSet::new(),
        aliases: BTreeMap::new(),
        worker_version: "fictional-worker-pin".into(),
        model_version: "fictional-model-pin".into(),
        prompt_version: "fixture-comparison".into(),
        policy_version: version.into(),
    }
}
fn scene(version: &str, source: &str, n: usize) -> JobInput {
    let mut request = input(version, n);
    request.task = TaskKind::Observe;
    request.source_id = Some(source.into());
    request.prompt_version = "relationship-scene-v1".into();
    request.selected_input =
        json!({"version":"relationship-scene-v1","source_id":source,"fixture_revision":n});
    request
}
fn setup() -> (tempfile::TempDir, Store, String) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    store
        .write(|tx| jobs::freeze(tx, EffortPolicy::freeze(10, BTreeSet::new())))
        .unwrap();
    let version = policy_id();
    store
        .write(|tx| jobs::freeze_comparison_pass(tx, &version, &sources()))
        .unwrap();
    (root, store, version)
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
fn named_pass_requires_registration_exact_source_set_and_allowed_task() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let version = policy_id();
    assert!(jobs::reserve(&store, input(&version, 0), false, 0).is_err());
    for invalid in [
        "relationship-refinement-v1:short",
        "relationship-refinement-v2:unknown",
    ] {
        assert!(
            store
                .write(|tx| jobs::freeze_comparison_pass(tx, invalid, &sources()))
                .is_err()
        );
    }
    let initial = store
        .write(|tx| jobs::freeze_comparison_pass(tx, &version, &sources()))
        .unwrap();
    assert_eq!(initial.policy.comparisons, 24);
    assert_eq!(initial.policy.text_runtime_ms, 1_200_000);
    assert_eq!(initial.policy.followup_runtime_ms, 1_200_000);
    assert_eq!(initial.policy.native_sources, 0);
    assert_eq!(initial.policy.enrichments, 0);
    let enlarged: BTreeSet<_> = (0..25).map(|i| format!("source-{i}")).collect();
    assert!(
        store
            .write(|tx| jobs::freeze_comparison_pass(tx, &version, &enlarged))
            .is_err()
    );
    assert!(
        store
            .write(|tx| jobs::freeze_comparison_pass(tx, &version, &BTreeSet::new()))
            .is_err()
    );
    for task in [
        TaskKind::Enrichment,
        TaskKind::Probe,
        TaskKind::Extract,
        TaskKind::Observe,
    ] {
        let mut request = input(&version, 0);
        request.task = task;
        assert!(jobs::reserve(&store, request, false, 0).is_err());
    }
    let mut wrong_domain = input(&version, 0);
    wrong_domain.selected_input["domain"] = json!("places");
    assert!(jobs::reserve(&store, wrong_domain, false, 0).is_err());
    assert!(
        jobs::reserve(
            &store,
            scene(&version, "outside-frozen-selection", 0),
            false,
            0
        )
        .is_err()
    );
    assert_eq!(
        jobs::ledger_for_policy(&store, &version).unwrap().unwrap(),
        initial
    );
    assert!(jobs::ledger(&store).unwrap().is_none());
}

#[test]
fn twenty_four_comparisons_and_repeated_freeze_never_refill_or_touch_original() {
    let (_root, store, version) = setup();
    let original = jobs::ledger(&store).unwrap();
    let mut first = None;
    for n in 0..24 {
        let job = jobs::reserve(&store, input(&version, n), false, n as u64).unwrap();
        let success = settle(&store, &job, 1);
        assert_eq!(success.status, JobStatus::Success);
        if n == 0 {
            first = Some(success);
        }
    }
    let budget = jobs::ledger_for_policy(&store, &version).unwrap().unwrap();
    assert_eq!(budget.comparison_jobs.len(), 24);
    assert_eq!(budget.text_charged_ms, 24);
    assert!(jobs::reserve(&store, input(&version, 25), false, 25).is_err());
    assert_eq!(
        store
            .write(|tx| jobs::freeze_comparison_pass(tx, &version, &sources()))
            .unwrap(),
        budget
    );
    assert_eq!(
        jobs::reserve(&store, input(&version, 0), false, 999).unwrap(),
        first.unwrap()
    );
    assert_eq!(
        jobs::ledger_for_policy(&store, &version).unwrap().unwrap(),
        budget
    );
    assert_eq!(jobs::ledger(&store).unwrap(), original);
}

#[test]
fn scenes_and_comparisons_share_twenty_minutes_and_keep_actual_overrun_charges() {
    let (_root, store, version) = setup();
    let original = jobs::ledger(&store).unwrap();
    for (request, reserved) in [
        (scene(&version, "already-observed-a", 0), 360_000),
        (input(&version, 0), 360_000),
        (scene(&version, "already-observed-b", 0), 240_000),
    ] {
        let job = jobs::reserve(&store, request, false, 0).unwrap();
        assert_eq!(job.attempts[0].reserved_ms, reserved);
        settle(&store, &job, reserved);
    }
    assert!(jobs::reserve(&store, scene(&version, "already-observed-a", 1), false, 0).is_err());
    let final_job = jobs::reserve(&store, input(&version, 1), false, 0).unwrap();
    assert_eq!(final_job.attempts[0].reserved_ms, 240_000);
    let failed = settle(&store, &final_job, 240_001);
    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(failed.attempts[0].failure_kind, Some(FailureKind::Deadline));
    let budget = jobs::ledger_for_policy(&store, &version).unwrap().unwrap();
    assert_eq!(
        budget.text_charged_ms + budget.followup_charged_ms,
        1_200_001
    );
    assert!(jobs::reserve(&store, input(&version, 2), false, 0).is_err());
    assert!(jobs::reserve(&store, scene(&version, "already-observed-a", 1), false, 0).is_err());
    assert_eq!(
        store
            .write(|tx| jobs::freeze_comparison_pass(tx, &version, &sources()))
            .unwrap(),
        budget
    );
    assert_eq!(jobs::ledger(&store).unwrap(), original);
}

#[test]
fn scene_subcap_counts_interrupted_reservations_and_isolates_named_from_original() {
    let (root, store, version) = setup();
    let original_policy = jobs::ledger(&store).unwrap().unwrap().policy;
    let named = jobs::reserve(&store, scene(&version, "already-observed-a", 0), false, 0).unwrap();
    settle(&store, &named, 1);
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
    let original = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(original.policy, original_policy);
    assert_eq!(original.followup_charged_ms, 600_000);
    assert!(original.followup_charged_ms < original.policy.followup_runtime_ms);
    assert!(jobs::reserve(&store, scene(policy::EFFORT, "third-source", 0), false, 0).is_err());
    assert_eq!(
        jobs::reserve(&store, first.input.clone(), false, 0)
            .unwrap()
            .attempts
            .len(),
        1
    );
    assert_eq!(jobs::ledger(&store).unwrap().unwrap(), original);
    let independent =
        jobs::reserve(&store, scene(&version, "already-observed-b", 0), false, 0).unwrap();
    assert_eq!(independent.attempts[0].reserved_ms, 360_000);
}

#[test]
fn interrupted_raw_replay_and_recovery_are_isolated_to_the_selected_ledger() {
    let (root, store, version) = setup();
    let ordinary = jobs::reserve(&store, input(policy::EFFORT, 0), false, 1).unwrap();
    let job = jobs::reserve(&store, input(&version, 0), false, 2).unwrap();
    jobs::record_response(&store, &job.id, json!({"raw":"saved before interruption"})).unwrap();
    let original = jobs::ledger(&store).unwrap();
    let named = jobs::ledger_for_policy(&store, &version).unwrap();
    drop(store);
    let store = Store::open(root.path()).unwrap();
    assert_eq!(jobs::recover_for_policy(&store, &version).unwrap(), 1);
    assert_eq!(jobs::recover_for_policy(&store, &version).unwrap(), 0);
    assert_eq!(jobs::load(&store, &ordinary.id).unwrap().unwrap(), ordinary);
    assert_eq!(jobs::ledger(&store).unwrap(), original);
    let replay = jobs::replay_recorded(
        &store,
        &job.id,
        Ok(json!({"validated":true})),
        false,
        None,
        |_, _| Ok(None),
        |_, _| Ok(()),
    )
    .unwrap();
    assert_eq!(replay.status, JobStatus::Success);
    assert_eq!(replay.attempts.len(), 1);
    assert_eq!(replay.attempts[0].charged_ms, 360_000);
    assert_eq!(
        jobs::ledger_for_policy(&store, &version)
            .unwrap()
            .unwrap()
            .text_charged_ms,
        named.unwrap().text_charged_ms
    );
    let second = jobs::reserve(&store, input(&version, 1), false, 3).unwrap();
    let named = jobs::ledger_for_policy(&store, &version).unwrap();
    assert_eq!(jobs::recover(&store).unwrap(), 1);
    assert_eq!(jobs::load(&store, &second.id).unwrap().unwrap(), second);
    assert_eq!(jobs::ledger_for_policy(&store, &version).unwrap(), named);
}

#[test]
fn scene_source_attempt_cap_survives_changed_input_ids_and_stays_out_of_discovery_records() {
    let (_root, store, version) = setup();
    for n in 0..2 {
        let job =
            jobs::reserve(&store, scene(&version, "already-observed-a", n), false, 0).unwrap();
        settle(&store, &job, 1);
    }
    assert!(jobs::reserve(&store, scene(&version, "already-observed-a", 2), false, 0).is_err());
    assert!(discovery::records(&store).unwrap().is_empty());
    let ledger = jobs::ledger_for_policy(&store, &version).unwrap().unwrap();
    assert_eq!(
        ledger.stage_attempts["relationship-scene/already-observed-a"],
        2
    );
    assert!(ledger.visual_sources.is_empty() && ledger.probe_sources.is_empty());
}

#[test]
fn original_scene_branch_uses_remaining_allowance_without_consuming_discovery_slots() {
    let (_root, store, _version) = setup();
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
fn named_scene_schema_repair_uses_same_source_two_attempts_and_no_refill() {
    let (_root, store, version) = setup();
    let request = scene(&version, "already-observed-a", 0);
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
    let budget = jobs::ledger_for_policy(&store, &version).unwrap().unwrap();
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
    assert_eq!(
        jobs::ledger_for_policy(&store, &version).unwrap().unwrap(),
        budget
    );
}

fn scoped_fixture() -> (tempfile::TempDir, Store) {
    use library_atlas::{
        model::{Asset, FORMAT, Inventory, Metadata},
        scouting,
    };
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "refinement-fixture".into(),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: (0..2)
            .map(|n| Asset {
                id: format!("source-{n}"),
                kind: "still".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some(format!("2024-0{}-01", n + 1)),
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "camera".into(),
            })
            .collect(),
    };
    store.write(|tx| {
        tx.execute("INSERT INTO snapshots(id,body) VALUES(?,?)", rusqlite::params![inventory.snapshot,serde_json::to_string(&inventory)?])?;
        tx.set("inventory", &inventory.snapshot)?;
        tx.set("scout_version", "refinement-face-fixture")?;
        tx.set("fresh_pipeline", &json!({"version":"atlas-feedback-dossier-4","archives":[],"percent":2.,"native_digest":"fixture-native","inference_digest":"fixture-worker","model_digest":"fixture-model","requested_max_seconds":null,"visual_max_seconds":null,"forecast":{},"stage":"finished","state":"complete","started_ms":0,"updated_ms":0,"completed":["face_review"],"outcomes":{},"error":null,"recoveries":[]}).to_string())?;
        for asset in &inventory.assets {
            let faces = json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.,"embedding":[1.,0.],"thumbnail":""},{"box":[0.5,0.1,0.2,0.3],"detection_confidence":1.,"embedding":[0.,1.],"thumbnail":""}]});
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','refinement-face-fixture','done',?,1)", rusqlite::params![format!("faces-{}",asset.id),asset.id,faces.to_string()])?;
            let observed=json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"people","detail":"People standing together","face_id":null}],"documentary":[],"uncertainties":[]},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fictional engineering fixture","native_fields":[]});
            tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','refinement-fixture','done',1,'{}',?)",rusqlite::params![format!("observe-{}",asset.id),asset.id,observed.to_string()])?;
        }
        let mut exhausted = EffortPolicy::freeze(2, BTreeSet::new());
        exhausted.text_runtime_ms = 0;
        exhausted.followup_runtime_ms = 0;
        jobs::freeze(tx, exhausted)?;
        Ok(())
    }).unwrap();
    scouting::freeze_identity_base(&store).unwrap();
    let people = scouting::people(&store).unwrap();
    let owner = &people
        .iter()
        .find(|p| p.faces.iter().any(|f| f.index == 0))
        .unwrap()
        .id;
    let other = &people
        .iter()
        .find(|p| p.faces.iter().any(|f| f.index == 1))
        .unwrap()
        .id;
    scouting::feedback(&store, "owner", json!({"person":owner})).unwrap();
    scouting::feedback(
        &store,
        "name",
        json!({"person":other,"label":"Fictional named connection"}),
    )
    .unwrap();
    (root, store)
}

#[test]
fn supplemental_scene_output_and_new_publications_reuse_exact_pass_and_parent_lineage() {
    use library_atlas::prediction::{
        self, Dependency, DependencyKind, publication, refinement, relationship_scene,
    };
    use std::path::Path;
    let (root, store) = scoped_fixture();
    let original = jobs::ledger(&store).unwrap();
    let initial = publication::export_with_checkpoint(&store, || Ok(())).unwrap();
    let saved = publication::load(&store, None).unwrap();
    let artifact_bytes: Vec<_> = saved
        .manifest
        .artifacts
        .iter()
        .map(|a| {
            let path = root.path().join(&a.path);
            (path.clone(), std::fs::read(path).unwrap())
        })
        .collect();
    drop(saved);
    let worker = Path::new("/absent-fixture-worker");
    let model = Path::new("/absent-fixture-model");
    let first = refinement::run(&store, worker, model, |_| {}).unwrap();
    let plan: refinement::Plan = serde_json::from_value(first["plan"].clone()).unwrap();
    assert_eq!(plan.parent_publication_id, initial["publication_id"]);
    assert!(!plan.scenes.sources.is_empty());
    let input = &plan.scenes.sources[0];
    let aliases: Vec<_> = input.faces.keys().cloned().collect();
    let output = json!({"medium":"photograph","layout":"single_scene","physical_people_count":2,"scene":"Two visible people near a bench.","people":aliases.iter().enumerate().map(|(n,alias)|json!({"face_id":alias,"life_stage":if n==0{"older_adult"}else{"young_adult"},"description":"Visible facial features","clothing":"plain shirt","action":"standing","expression":"smiling","interaction":"standing beside another person","with_face_id":aliases[1-n]})).collect::<Vec<_>>()});
    let output =
        serde_json::to_value(relationship_scene::validate(&output, input).unwrap()).unwrap();
    let request = JobInput {
        task: TaskKind::Observe,
        selected_input: serde_json::to_value(input).unwrap(),
        dependencies: BTreeSet::from([
            Dependency {
                id: format!("{}/source/{}", relationship_scene::VERSION, input.source_id),
                revision: prediction::fingerprint(input).unwrap(),
                kind: DependencyKind::Observed,
            },
            Dependency {
                id: format!("{}/pins", relationship_scene::VERSION),
                revision: prediction::fingerprint(&("fixture-worker", "fixture-model")).unwrap(),
                kind: DependencyKind::Policy,
            },
        ]),
        source_id: Some(input.source_id.clone()),
        stages: BTreeSet::new(),
        aliases: BTreeMap::new(),
        worker_version: "fixture-worker".into(),
        model_version: "fixture-model".into(),
        prompt_version: relationship_scene::VERSION.into(),
        policy_version: plan.policy_version.clone(),
    };
    let job = jobs::reserve(&store, request, false, 1).unwrap();
    jobs::save_prepared(&store, &job.id, json!({"id":job.id,"input_tokens":100})).unwrap();
    jobs::settle(&store, &job.id, 123, Ok(output), false, |_, d| {
        Ok(Some(d.revision.clone()))
    })
    .unwrap();
    let (_, derived) = publication::derive(&store).unwrap();
    assert!(
        derived
            .evidence
            .values()
            .any(|e| e.producer_version == relationship_scene::VERSION)
    );
    drop(derived);
    let budget = jobs::ledger_for_policy(&store, &plan.policy_version)
        .unwrap()
        .unwrap();
    publication::export_with_checkpoint(&store, || Ok(())).unwrap();
    let repeated = refinement::run(&store, worker, model, |_| {}).unwrap();
    assert_eq!(repeated["plan"]["policy_version"], plan.policy_version);
    assert_eq!(
        repeated["plan"]["parent_publication_id"],
        initial["publication_id"]
    );
    assert_eq!(
        jobs::ledger_for_policy(&store, &plan.policy_version)
            .unwrap()
            .unwrap(),
        budget
    );
    assert_eq!(jobs::ledger(&store).unwrap(), original);
    for (path, bytes) in artifact_bytes {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    assert!(publication::load(&store, Some(initial["publication_id"].as_str().unwrap())).is_ok());
    assert_eq!(
        jobs::load(&store, &job.id).unwrap().unwrap().attempts.len(),
        1
    );
}
