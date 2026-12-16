use library_atlas::{
    prediction::{
        jobs::{self, JobInput, JobStatus, TaskKind},
        persistence::{self, RecordKind},
        policy::EffortPolicy,
        *,
    },
    store::Store,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

fn subject(id: &str) -> SubjectRef {
    SubjectRef {
        kind: SubjectKind::Person,
        id: id.into(),
        generation: "faces-v1".into(),
        membership_revision: Some("members-1".into()),
    }
}
fn evidence() -> EvidenceRecord {
    let mut row = EvidenceRecord {
        id: String::new(),
        feature: EvidenceFeature::Statement {
            predicate: Predicate::ParentOf,
            subject: subject("p1"),
            object: Some(subject("p2")),
            polarity: Polarity::Positive,
            literal: "A is B's parent".into(),
            speaker: None,
        },
        producer_version: "literal-v1".into(),
        sources: vec![SourceRegion {
            source_id: "source-a".into(),
            region_id: None,
            bbox: Some([0.1, 0.1, 0.2, 0.3]),
            utf8_span: None,
        }],
        root_sources: BTreeSet::from(["source-a".into()]),
        copy_units: BTreeSet::from(["copy-a".into()]),
        episode_units: BTreeSet::from(["episode-a".into()]),
        dependencies: BTreeSet::new(),
        binding: BindingReliability::SourceBound,
        transcription: TranscriptionQuality::LiteralSource,
        observed: Period::default(),
    };
    row.id = row.content_id().unwrap();
    row
}
fn prediction() -> Prediction {
    let row = evidence();
    let mut p = Prediction {
        id: String::new(),
        revision: String::new(),
        domain: "relationships".into(),
        semantic_slot: "directed-relationship".into(),
        subjects: vec![subject("p1"), subject("p2")],
        period: PeriodSegment {
            id: "period-1".into(),
            observed: Period::default(),
            effective: Period::default(),
            evidence_ids: BTreeSet::from([row.id.clone()]),
            source_ids: BTreeSet::from(["source-a".into()]),
            predecessors: BTreeSet::new(),
        },
        candidates: vec![Candidate {
            id: "candidate-parent".into(),
            predicate: Predicate::ParentOf,
            subject: subject("p1"),
            object: Some(subject("p2")),
            value: CandidateValue::Role,
            role_group: "kinship".into(),
            compatible_with: BTreeSet::new(),
            support: BTreeSet::from([row.id]),
            opposition: BTreeSet::new(),
            binding: BindingReliability::SourceBound,
            assessment: Assessment::Supported,
            assessment_method: "rules_fallback".into(),
            model_preference: None,
            assessment_reason: "Grounded statement".into(),
            evidence_tier: 3,
            net_independent_support: 1,
            leading: true,
        }],
        derivation: Derivation {
            input_hash: "input-1".into(),
            dependencies: BTreeSet::new(),
            policy_version: policy::CANDIDATES.into(),
            model_version: "baseline".into(),
            prompt_version: policy::COMPARISON.into(),
        },
        wording: "Likely parent".into(),
        detail: String::new(),
        source_examples: vec!["source-a".into()],
    };
    p.id = p.semantic_id().unwrap();
    p.revision = p.analytical_revision().unwrap();
    p
}
fn input(task: TaskKind) -> JobInput {
    JobInput {
        task,
        selected_input: json!({"literal":"quoted evidence"}),
        dependencies: BTreeSet::new(),
        source_id: None,
        stages: BTreeSet::new(),
        aliases: BTreeMap::new(),
        worker_version: "worker-1".into(),
        model_version: "baseline".into(),
        prompt_version: "prompt-1".into(),
        policy_version: policy::EFFORT.into(),
    }
}

#[test]
fn semantic_identity_excludes_labels_membership_and_period_bounds_but_revision_pins_them() {
    let mut p = prediction();
    let id = p.id.clone();
    let revision = p.revision.clone();
    p.wording = "A renamed presentation".into();
    assert_eq!(p.analytical_revision().unwrap(), revision);
    p.subjects[0].membership_revision = Some("members-2".into());
    assert_eq!(p.semantic_id().unwrap(), id);
    assert_ne!(p.analytical_revision().unwrap(), revision);
    p.period.observed.start = Some(DateValue::Year {
        year: 2020,
        calendar: "gregorian".into(),
    });
    assert_eq!(p.semantic_id().unwrap(), id);
    p.subjects.reverse();
    assert_ne!(p.semantic_id().unwrap(), id);
}
#[test]
fn strict_evidence_and_candidate_scope_reject_corruption() {
    let row = evidence();
    row.validate().unwrap();
    let rows = BTreeMap::from([(row.id.clone(), row.clone())]);
    let mut p = prediction();
    p.validate(&rows).unwrap();
    p.candidates[0].object = Some(subject("unrelated"));
    p.revision = p.analytical_revision().unwrap();
    assert!(p.validate(&rows).is_err());
    let mut invalid = row;
    invalid.sources[0].bbox = Some([0.9, 0.9, 0.2, 0.2]);
    invalid.id = invalid.content_id().unwrap();
    assert!(invalid.validate().is_err());
    let mut value = serde_json::to_value(&p).unwrap();
    value["silent_future_field"] = json!(true);
    assert!(serde_json::from_value::<Prediction>(value).is_err());
}
#[test]
fn cyclic_numeric_regions_preserve_evidence_ids_after_reloads() {
    let mut row = evidence();
    row.sources[0].bbox = Some([5.904_683_541_031_949e-251, 0.1, 0.2, 0.3]);
    row.id = row.content_id().unwrap();
    let id = row.id.clone();
    for _ in 0..32 {
        row.validate().unwrap();
        assert_eq!(row.content_id().unwrap(), id);
        row = serde_json::from_slice(&serde_json::to_vec(&row).unwrap()).unwrap();
    }
}
#[test]
fn recurrence_preserves_leap_day_and_cross_year_window() {
    for (start, end, wraps) in [
        (
            MonthDay { month: 2, day: 29 },
            MonthDay { month: 2, day: 29 },
            false,
        ),
        (
            MonthDay { month: 12, day: 28 },
            MonthDay { month: 1, day: 3 },
            true,
        ),
        (
            MonthDay { month: 5, day: 28 },
            MonthDay { month: 6, day: 3 },
            false,
        ),
    ] {
        let d = DateValue::RecurringWindow {
            start,
            end,
            wraps_year: wraps,
            calendar: "gregorian".into(),
            conversion_provenance: Some("source-gregorian".into()),
        };
        d.validate().unwrap();
        assert_eq!(
            serde_json::from_value::<DateValue>(serde_json::to_value(&d).unwrap()).unwrap(),
            d
        );
    }
    assert!(
        DateValue::Day {
            year: 2023,
            month: 2,
            day: 29,
            calendar: "gregorian".into(),
            source_offset: None
        }
        .validate()
        .is_err()
    );
}
#[test]
fn dependency_cycles_cannot_be_laundered_through_alias_revisions() {
    let dep = |id: &str| {
        BTreeSet::from([Dependency {
            id: id.into(),
            revision: "older-revision".into(),
            kind: DependencyKind::Predicted,
        }])
    };
    assert!(
        validate_dependencies(&BTreeMap::from([
            ("link".into(), dep("alias")),
            ("alias".into(), dep("link"))
        ]))
        .is_err()
    );
    validate_dependencies(&BTreeMap::from([("link".into(), dep("evidence"))])).unwrap();
}
#[test]
fn period_extension_reuses_identity_but_split_creates_lineage() {
    let old = PeriodSegment {
        id: "saved-segment".into(),
        observed: Period::default(),
        effective: Period::default(),
        evidence_ids: BTreeSet::from(["a".into(), "b".into()]),
        source_ids: BTreeSet::from(["a".into(), "b".into()]),
        predecessors: BTreeSet::new(),
    };
    let newer = Period {
        start: Some(DateValue::Year {
            year: 2018,
            calendar: "gregorian".into(),
        }),
        end: None,
    };
    let extended = segments::reconcile(
        std::slice::from_ref(&old),
        &[(newer, BTreeSet::from(["a".into(), "b".into(), "c".into()]))],
        "g1",
    )
    .unwrap();
    assert_eq!(extended[0].id, old.id);
    let split = segments::reconcile(
        &[old],
        &[
            (Period::default(), BTreeSet::from(["a".into()])),
            (Period::default(), BTreeSet::from(["b".into()])),
        ],
        "g1",
    )
    .unwrap();
    assert_ne!(split[0].id, split[1].id);
    assert!(split.iter().all(|s| s.id != "saved-segment"
        && s.predecessors.contains("saved-segment")
        && s.effective == Period::default()));
}
#[test]
fn rows_sharing_sources_keep_their_segments_on_the_next_derivation() {
    // An observed visit and a guessed role at one place cite the same photos.
    let rows = [
        (
            Period::default(),
            BTreeSet::from(["visit".to_string()]),
            BTreeSet::from(["photo".to_string()]),
        ),
        (
            Period::default(),
            BTreeSet::from(["guess".to_string()]),
            BTreeSet::from(["photo".to_string()]),
        ),
    ];
    let first = segments::reconcile_sources(&[], &rows, "g1").unwrap();
    let second = segments::reconcile_sources(&first, &rows, "g1").unwrap();
    let third = segments::reconcile_sources(&second, &rows, "g1").unwrap();
    assert_ne!(first[0].id, first[1].id);
    let ids = |rows: &[PeriodSegment]| rows.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&first), ids(&second));
    assert_eq!(ids(&second), ids(&third));
}
#[test]
fn effort_empty_library_retains_text_work_without_new_sources() {
    let p = EffortPolicy::freeze(0, BTreeSet::new());
    assert_eq!(
        (p.additional_sources, p.native_sources, p.discovery_rounds),
        (0, 0, 0)
    );
    // A small library gets the document floor and may use it all at once.
    assert_eq!((p.comparisons, p.enrichments, p.repairs), (12, 12, 5));
    assert_eq!((p.initial_comparisons, p.initial_enrichments), (12, 12));
    let p = EffortPolicy::freeze(40, BTreeSet::new());
    assert_eq!((p.enrichments, p.initial_enrichments), (4, 2));
    let p = EffortPolicy::freeze(10_000, (0..1000).map(|i| i.to_string()).collect());
    assert_eq!(
        (
            p.additional_sources,
            p.native_sources,
            p.discovery_rounds,
            p.broad_reserve
        ),
        (64, 192, 3, 13)
    );
    assert_eq!((p.comparisons, p.enrichments), (96, 24));
}
#[test]
fn a_focused_sample_keeps_one_narrow_follow_up_round() {
    let full = EffortPolicy::freeze(300, (0..1000).map(|i| i.to_string()).collect());
    let p = full.clone().focused();
    // One round of one tranche, with no broad reserve.
    assert_eq!(
        (p.discovery_rounds, p.broad_reserve, p.additional_sources),
        (1, 0, policy::TRANCHE)
    );
    // Text work is unchanged.
    assert_eq!(
        (
            p.comparisons,
            p.enrichments,
            p.native_sources,
            p.main_target
        ),
        (full.comparisons, full.enrichments, full.native_sources, 300)
    );
    // A library with nothing left to fetch stays at none.
    let empty = EffortPolicy::freeze(0, BTreeSet::new()).focused();
    assert_eq!((empty.discovery_rounds, empty.additional_sources), (0, 0));
}
#[test]
fn reservation_crash_settlement_and_success_reuse_never_reset_allowance() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(dir.path()).unwrap();
    let policy = EffortPolicy::freeze(10, BTreeSet::new());
    s.write(|tx| jobs::freeze(tx, policy.clone())).unwrap();
    let request = input(TaskKind::Comparison);
    let job = jobs::reserve(&s, request.clone(), false, 100).unwrap();
    assert_eq!(jobs::ledger(&s).unwrap().unwrap().text_charged_ms, 360_000);
    assert!(jobs::reserve(&s, request.clone(), false, 200).is_err());
    assert_eq!(jobs::recover(&s).unwrap(), 1);
    assert_eq!(jobs::recover(&s).unwrap(), 0);
    let retry = jobs::reserve(&s, request.clone(), false, 300).unwrap();
    assert_eq!(retry.attempts.len(), 2);
    let success = jobs::settle(
        &s,
        &job.id,
        1000,
        Ok(json!({"valid":true})),
        false,
        |_, _| Ok(None),
    )
    .unwrap();
    assert_eq!(success.status, JobStatus::Success);
    assert_eq!(jobs::ledger(&s).unwrap().unwrap().text_charged_ms, 361_000);
    assert_eq!(jobs::reserve(&s, request, false, 400).unwrap(), success);
    s.write(|tx| jobs::freeze(tx, policy.clone())).unwrap();
    assert_eq!(jobs::ledger(&s).unwrap().unwrap().text_charged_ms, 361_000);
    assert!(
        s.write(|tx| jobs::freeze(tx, EffortPolicy::freeze(100, BTreeSet::new())))
            .is_err()
    );
}
#[test]
fn numeric_cycles_reuse_successful_jobs_after_database_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store
        .write(|tx| jobs::freeze(tx, EffortPolicy::freeze(10, BTreeSet::new())))
        .unwrap();
    let mut request = input(TaskKind::Comparison);
    request.selected_input =
        json!({"cycle":5.904_683_541_031_949e-251,"tail":-8.084_917_856_989_876e-44});
    let id = request.id().unwrap();
    jobs::reserve(&store, request.clone(), false, 100).unwrap();
    jobs::settle(
        &store,
        &id,
        500,
        Ok(json!({"valid":true})),
        false,
        |_, _| Ok(None),
    )
    .unwrap();
    let charged = jobs::ledger(&store).unwrap().unwrap().text_charged_ms;
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    for _ in 0..32 {
        request = serde_json::from_slice(&serde_json::to_vec(&request).unwrap()).unwrap();
        assert_eq!(request.id().unwrap(), id);
        let reused = jobs::reserve(&store, request.clone(), false, 2000).unwrap();
        assert_eq!(reused.status, JobStatus::Success);
        assert_eq!(reused.attempts.len(), 1);
        assert_eq!(
            jobs::ledger(&store).unwrap().unwrap().text_charged_ms,
            charged
        );
    }
}
#[test]
fn late_response_is_saved_charged_and_inapplicable_under_writer() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(dir.path()).unwrap();
    s.write(|tx| jobs::freeze(tx, EffortPolicy::freeze(10, BTreeSet::new())))
        .unwrap();
    let mut request = input(TaskKind::Comparison);
    request.dependencies.insert(Dependency {
        id: "person".into(),
        revision: "m1".into(),
        kind: DependencyKind::Membership,
    });
    let job = jobs::reserve(&s, request.clone(), false, 1).unwrap();
    let result = jobs::settle(
        &s,
        &job.id,
        20,
        Ok(json!({"answer":true})),
        false,
        |_, _| Ok(Some("m2".into())),
    )
    .unwrap();
    assert_eq!(result.status, JobStatus::Inapplicable);
    assert!(result.response.is_some());
    assert_eq!(jobs::ledger(&s).unwrap().unwrap().text_charged_ms, 20);
    assert!(jobs::reserve(&s, request, false, 2).is_err());
}
#[test]
fn immutable_records_and_runtime_writes_have_separate_identity() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(dir.path()).unwrap();
    let p = prediction();
    s.write(|tx| persistence::immutable(tx, RecordKind::Prediction, "record-1", &p.revision, &p))
        .unwrap();
    assert!(
        s.write(|tx| persistence::immutable(tx, RecordKind::Prediction, "record-1", "changed", &p))
            .is_err()
    );
    assert!(
        s.write(|tx| persistence::runtime(tx, RecordKind::Prediction, "record-1", &p))
            .is_err()
    );
    s.write(|tx| jobs::freeze(tx, EffortPolicy::freeze(10, BTreeSet::new())))
        .unwrap();
    assert_eq!(
        persistence::read::<Prediction>(&s, RecordKind::Prediction, "record-1")
            .unwrap()
            .unwrap(),
        p
    );
}

#[test]
fn checked_rust_swift_contract_fixture() {
    // Keep this historical wire/fingerprint fixture pinned while current
    // analytical policies evolve. New person evidence has separate controls.
    let mut historical = prediction();
    historical.derivation.policy_version = "candidate-policy-v2".into();
    historical.derivation.prompt_version = "hypothesis-comparison-v1".into();
    historical.revision = historical.analytical_revision().unwrap();
    let fixture = json!({"schema_version":SCHEMA_VERSION,"predictions":[historical],"evidence":[evidence()],
        "dates":[DateValue::RecurringWindow{start:MonthDay{month:2,day:29},end:MonthDay{month:2,day:29},wraps_year:false,calendar:"gregorian".into(),conversion_provenance:Some("literal Gregorian date".into())},
        DateValue::RecurringWindow{start:MonthDay{month:12,day:28},end:MonthDay{month:1,day:3},wraps_year:true,calendar:"gregorian".into(),conversion_provenance:Some("attributed celebrations".into())}],
        "providers":{"animals":ProviderState::Unavailable{reason:"Individual matching not evaluated".into()}},
        "effort":EffortPolicy::freeze(100,BTreeSet::from(["outside-a".into(),"outside-b".into()]))});
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("contracts/predictive-dossier-v1.fixture.json");
    if std::env::var("ATLAS_UPDATE_CONTRACT_FIXTURE").as_deref() == Ok("1") {
        std::fs::write(
            &path,
            format!("{}\n", serde_json::to_string_pretty(&fixture).unwrap()),
        )
        .unwrap();
    }
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved, fixture, "Versioned Rust/Swift fixture drift");
    let decoded: Prediction = serde_json::from_value(saved["predictions"][0].clone()).unwrap();
    decoded
        .validate(&BTreeMap::from([(evidence().id, evidence())]))
        .unwrap();
}

#[test]
fn observed_connection_wording_does_not_invalidate_analytical_work() {
    use library_atlas::prediction::{comparison, relationships};
    let mut p = prediction();
    p.wording = "Recurring connection".into();
    let analytical = p.analytical_revision().unwrap();
    let question = comparison::question_revision(&p).unwrap();
    p.wording = relationships::label(Predicate::UnresolvedConnection).into();
    assert_eq!(p.wording, "Observed connection");
    assert_eq!(p.analytical_revision().unwrap(), analytical);
    assert_eq!(comparison::question_revision(&p).unwrap(), question);
}
