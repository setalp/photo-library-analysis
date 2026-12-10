//! Authored relationship mechanics; these are not empirical accuracy fixtures.
use library_atlas::prediction::{comparison, index::EvidenceIndex, relationships, *};
use std::collections::{BTreeMap, BTreeSet};

fn person(id: &str) -> SubjectRef {
    SubjectRef {
        kind: SubjectKind::Person,
        id: id.into(),
        generation: "fixture".into(),
        membership_revision: None,
    }
}
fn row(source: &str, feature: EvidenceFeature) -> EvidenceRecord {
    let mut row = EvidenceRecord {
        id: String::new(),
        feature,
        producer_version: "fictional".into(),
        sources: vec![SourceRegion {
            source_id: source.into(),
            region_id: None,
            bbox: None,
            utf8_span: None,
        }],
        root_sources: BTreeSet::from([source.into()]),
        copy_units: BTreeSet::from([source.into()]),
        episode_units: BTreeSet::from([format!("episode-{source}")]),
        dependencies: BTreeSet::new(),
        binding: BindingReliability::SourceBound,
        transcription: TranscriptionQuality::LiteralSource,
        observed: Period::default(),
    };
    row.id = row.content_id().unwrap();
    row
}
fn context(source: &str, feature: ContextFeature) -> EvidenceRecord {
    row(
        source,
        EvidenceFeature::Context {
            feature,
            subjects: vec![person("a"), person("b")],
            polarity: Polarity::Positive,
        },
    )
}
fn statement(source: &str, predicate: Predicate) -> EvidenceRecord {
    row(
        source,
        EvidenceFeature::Statement {
            predicate,
            subject: person("a"),
            object: Some(person("b")),
            polarity: Polarity::Positive,
            literal: "An explicitly attributed fictional relationship statement".into(),
            speaker: None,
        },
    )
}
fn fixture(rows: Vec<EvidenceRecord>) -> (EvidenceIndex, Prediction) {
    let mut index = EvidenceIndex {
        scope: None,
        schema_version: SCHEMA_VERSION.into(),
        revision: "fixture".into(),
        entities: BTreeMap::new(),
        sources: BTreeMap::new(),
        providers: BTreeMap::new(),
        evidence: rows.into_iter().map(|row| (row.id.clone(), row)).collect(),
    };
    let prediction = relationships::derive(&mut index, &[], "fixture")
        .unwrap()
        .remove(0);
    (index, prediction)
}
fn leading(p: &Prediction) -> BTreeSet<Predicate> {
    p.candidates
        .iter()
        .filter(|c| c.leading)
        .map(|c| c.predicate)
        .collect()
}

#[test]
fn generic_context_cannot_establish_roles_even_when_a_model_says_supported() {
    let (index, mut p) = fixture(vec![
        context("home", ContextFeature::Copresence),
        context("home", ContextFeature::DomesticRoutine),
        context("trip", ContextFeature::Copresence),
        context("trip", ContextFeature::PairedTravel),
        context("trip", ContextFeature::SocialInteraction),
        context("office", ContextFeature::ProfessionalInteraction),
        context("school", ContextFeature::EducationalInteraction),
    ]);
    assert_eq!(
        p.candidates.len(),
        1,
        "Generic context must not populate role alternatives"
    );
    // A historical/arbitrary packet can still contain those roles. Neither its
    // positive model label nor duplicate contextual features may promote them.
    for predicate in [
        Predicate::PartnerOf,
        Predicate::RelativeOf,
        Predicate::HouseholdConnection,
        Predicate::FriendOf,
        Predicate::ColleagueOf,
        Predicate::SchoolConnection,
    ] {
        let mut legacy = p.candidates[0].clone();
        legacy.id = format!("legacy-{predicate:?}");
        legacy.predicate = predicate;
        legacy.support = index
            .evidence
            .values()
            .filter(|row| {
                let EvidenceFeature::Context { feature, .. } = &row.feature else {
                    return false;
                };
                match predicate {
                    Predicate::FriendOf => matches!(
                        feature,
                        ContextFeature::DomesticRoutine
                            | ContextFeature::PairedTravel
                            | ContextFeature::SocialInteraction
                    ),
                    Predicate::ColleagueOf => *feature == ContextFeature::ProfessionalInteraction,
                    Predicate::SchoolConnection => {
                        *feature == ContextFeature::EducationalInteraction
                    }
                    _ => matches!(
                        feature,
                        ContextFeature::DomesticRoutine | ContextFeature::PairedTravel
                    ),
                }
            })
            .map(|row| row.id.clone())
            .collect();
        p.candidates.push(legacy);
    }
    for c in &mut p.candidates {
        c.assessment = Assessment::Supported;
        c.assessment_method = "hypothesis-comparison-v1".into();
    }
    relationships::rank(&mut p, &index.evidence).unwrap();
    assert_eq!(
        leading(&p),
        BTreeSet::from([Predicate::UnresolvedConnection])
    );
    assert_eq!(p.wording, "Observed connection");
    assert!(p.detail.contains("2 independent source groups"));
    assert!(p.detail.contains("relationship is not established"));
    assert!(comparison::packets(&index, &p).unwrap().is_empty());
    p.validate(&index.evidence).unwrap();
}

#[test]
fn repeated_generic_social_context_stays_observational() {
    let (index, mut p) = fixture(
        (0..8)
            .flat_map(|n| {
                [
                    context(&format!("s{n}"), ContextFeature::SocialInteraction),
                    context(&format!("s{n}"), ContextFeature::Copresence),
                ]
            })
            .collect(),
    );
    relationships::rank(&mut p, &index.evidence).unwrap();
    assert_eq!(
        leading(&p),
        BTreeSet::from([Predicate::UnresolvedConnection])
    );
    assert!(p.detail.contains("8 independent source groups"));
    assert!(comparison::packets(&index, &p).unwrap().is_empty());
}

#[test]
fn explicit_attributed_compatible_roles_remain_useful() {
    let (index, p) = fixture(vec![
        statement("friend", Predicate::FriendOf),
        statement("work", Predicate::ColleagueOf),
    ]);
    assert_eq!(
        leading(&p),
        BTreeSet::from([Predicate::FriendOf, Predicate::ColleagueOf])
    );
    assert_eq!(comparison::packets(&index, &p).unwrap().len(), 1);
}

#[test]
fn a_validated_role_assessment_can_resolve_explicit_alternatives_without_stale_fallback_text() {
    let (index, mut p) = fixture(vec![
        statement("parent", Predicate::ParentOf),
        statement("partner", Predicate::PartnerOf),
    ]);
    assert_eq!(
        leading(&p),
        BTreeSet::from([Predicate::UnresolvedConnection])
    );
    assert!(p.detail.contains("does not establish"));
    p.candidates
        .iter_mut()
        .find(|c| c.predicate == Predicate::ParentOf)
        .unwrap()
        .assessment = Assessment::Supported;
    relationships::rank(&mut p, &index.evidence).unwrap();
    assert_eq!(leading(&p), BTreeSet::from([Predicate::ParentOf]));
    assert!(!p.detail.contains("does not establish"));
    assert!(p.detail.contains("attributed relationship statements"));
}

#[test]
fn ambiguous_or_uncertain_ocr_statements_cannot_establish_a_role() {
    for (binding, quality) in [
        (
            BindingReliability::Ambiguous,
            TranscriptionQuality::LiteralSource,
        ),
        (
            BindingReliability::SourceBound,
            TranscriptionQuality::UncertainOcr,
        ),
    ] {
        let mut evidence = statement("s", Predicate::ParentOf);
        evidence.binding = binding;
        evidence.transcription = quality;
        evidence.id = evidence.content_id().unwrap();
        let (index, p) = fixture(vec![evidence]);
        assert_eq!(
            leading(&p),
            BTreeSet::from([Predicate::UnresolvedConnection])
        );
        assert!(comparison::packets(&index, &p).unwrap().is_empty());
    }
}

#[test]
fn proposed_attributed_statement_is_cautious_and_generic_alternatives_do_not_block_it() {
    let mut rows = vec![
        context("a", ContextFeature::DomesticRoutine),
        context("b", ContextFeature::PairedTravel),
    ];
    for source in ["a", "b"] {
        let mut evidence = statement(source, Predicate::ParentOf);
        evidence.binding = BindingReliability::ProposedMultisignal;
        evidence.id = evidence.content_id().unwrap();
        rows.push(evidence);
    }
    let (index, p) = fixture(rows);
    assert_eq!(leading(&p), BTreeSet::from([Predicate::ParentOf]));
    assert_eq!(p.wording, "Possible parent");
    assert!(
        p.candidates
            .iter()
            .filter(|c| c.leading)
            .all(|c| c.evidence_tier <= 2)
    );
    p.validate(&index.evidence).unwrap();
}

#[test]
fn negative_model_assessments_never_lead_despite_positive_source_counts() {
    let mut negative = statement("opposing", Predicate::FriendOf);
    if let EvidenceFeature::Statement { polarity, .. } = &mut negative.feature {
        *polarity = Polarity::Negative;
    }
    negative.id = negative.content_id().unwrap();
    let (index, original) = fixture(vec![
        statement("a", Predicate::FriendOf),
        statement("b", Predicate::FriendOf),
        negative,
    ]);
    for assessment in [Assessment::Unsupported, Assessment::Contradicted] {
        let mut p = original.clone();
        let role = p
            .candidates
            .iter_mut()
            .find(|c| c.predicate == Predicate::FriendOf)
            .unwrap();
        role.assessment = assessment;
        relationships::rank(&mut p, &index.evidence).unwrap();
        assert_eq!(
            leading(&p),
            BTreeSet::from([Predicate::UnresolvedConnection])
        );
        // The model's rejection never erases the original source evidence.
        assert_eq!(
            p.candidates
                .iter()
                .find(|c| c.predicate == Predicate::FriendOf)
                .unwrap()
                .support
                .len(),
            2
        );
    }
}

#[test]
fn participant_assertion_can_establish_an_otherwise_unresolved_role() {
    let (mut index, mut p) = fixture(vec![context("s", ContextFeature::SocialInteraction)]);
    let mut role = p.candidates[0].clone();
    role.id = "participant-friend".into();
    role.predicate = Predicate::FriendOf;
    p.candidates.push(role);
    let mut asserted = row(
        "s",
        EvidenceFeature::UserAssertion {
            correction_id: "edit-1".into(),
            predicate: Predicate::FriendOf,
            subject: person("a"),
            object: Some(person("b")),
            value: CandidateValue::Role,
            polarity: Polarity::Positive,
            literal: "The participant confirmed this friendship".into(),
        },
    );
    asserted.dependencies.insert(Dependency {
        id: "edit-1".into(),
        revision: "r1".into(),
        kind: DependencyKind::UserCorrection,
    });
    asserted.id = asserted.content_id().unwrap();
    p.period.evidence_ids.insert(asserted.id.clone());
    let role = p
        .candidates
        .iter_mut()
        .find(|c| c.predicate == Predicate::FriendOf)
        .unwrap();
    role.support.insert(asserted.id.clone());
    role.assessment = Assessment::Supported;
    role.assessment_method = "participant_confirmed".into();
    // A later explicit confirmation is independent of the old weak attribution.
    role.binding = BindingReliability::Ambiguous;
    index.evidence.insert(asserted.id.clone(), asserted);
    relationships::rank(&mut p, &index.evidence).unwrap();
    assert_eq!(leading(&p), BTreeSet::from([Predicate::FriendOf]));
    p.validate(&index.evidence).unwrap();
}

#[test]
fn owner_named_scope_filters_before_context_neighbor_caps_and_comparison_dispatch() {
    let mut crowd: Vec<_> = (0..200)
        .map(|n| person(&format!("unnamed-{n:03}")))
        .collect();
    // The eligible target is beyond the old raw first-32 crowd cutoff.
    crowd.extend([person("a"), person("b")]);
    let crowd_row = row(
        "crowd",
        EvidenceFeature::Context {
            feature: ContextFeature::Copresence,
            subjects: crowd,
            polarity: Polarity::Positive,
        },
    );
    let (mut index, original) = fixture(vec![statement("named", Predicate::FriendOf)]);
    index.evidence.insert(crowd_row.id.clone(), crowd_row);
    index.scope = Some(scope::DossierScope {
        version: scope::VERSION.into(),
        owner: Some(person("a")),
        named_subject_ids: BTreeSet::from(["b".into()]),
        status: "ready".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    let derived = relationships::derive(&mut index, &[], "fixture").unwrap();
    assert_eq!(derived.len(), 1);
    assert_eq!(derived[0].subjects, vec![person("a"), person("b")]);
    assert!(
        derived[0]
            .candidates
            .iter()
            .find(|c| c.predicate == Predicate::UnresolvedConnection)
            .unwrap()
            .support
            .len()
            >= 2
    );
    assert_eq!(comparison::packets(&index, &derived[0]).unwrap().len(), 1);
    // A saved, once-eligible question cannot bypass a later naming/scope change.
    index.scope.as_mut().unwrap().named_subject_ids.clear();
    assert!(
        relationships::derive(&mut index, &[], "fixture")
            .unwrap()
            .is_empty()
    );
    assert!(comparison::packets(&index, &original).unwrap().is_empty());
    index
        .scope
        .as_mut()
        .unwrap()
        .named_subject_ids
        .insert("b".into());
    index.scope.as_mut().unwrap().owner = None;
    assert!(
        relationships::derive(&mut index, &[], "fixture")
            .unwrap()
            .is_empty()
    );
    assert!(comparison::packets(&index, &original).unwrap().is_empty());
}
