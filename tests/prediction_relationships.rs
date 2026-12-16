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
        appearances: Default::default(),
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
fn copresence_nominates_guessable_roles_and_the_model_preference_selects_one() {
    let (index, mut p) = fixture(vec![
        context("home", ContextFeature::Copresence),
        context("home", ContextFeature::DomesticRoutine),
        context("trip", ContextFeature::Copresence),
        context("trip", ContextFeature::PairedTravel),
        context("trip", ContextFeature::SocialInteraction),
        context("office", ContextFeature::ProfessionalInteraction),
        context("school", ContextFeature::EducationalInteraction),
    ]);
    // Guess-first policy: the anchor plus partner, both parent directions,
    // sibling, relative, friend and colleague compete.
    assert_eq!(p.candidates.len(), 8);
    // Photo-only roles are guessed from pair photos, not the text comparison.
    assert!(comparison::packets(&index, &p).unwrap().is_empty());
    // Rules alone never promote a role, even when labelled supported.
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
    // The current comparison's preferred role becomes the published guess.
    for c in &mut p.candidates {
        c.assessment = Assessment::Plausible;
        c.assessment_method = "hypothesis-comparison-v8".into();
        c.model_preference = Some(c.predicate == Predicate::PartnerOf);
    }
    relationships::rank(&mut p, &index.evidence).unwrap();
    assert_eq!(leading(&p), BTreeSet::from([Predicate::PartnerOf]));
    assert_eq!(p.wording, "Possible partner");
    assert!(p.detail.contains("possibility"));
    p.validate(&index.evidence).unwrap();
}

#[test]
fn repeated_copresence_stays_observational_without_a_text_question() {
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
    // With no stated role there is nothing for the text comparison to weigh.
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

fn guess_fixture(name: Option<&str>, photos_b: &[&str]) -> (EvidenceIndex, Vec<Prediction>) {
    let (mut index, prediction) = fixture(vec![
        context("s1", ContextFeature::Copresence),
        context("s2", ContextFeature::Copresence),
    ]);
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(person("a")),
        named_subject_ids: BTreeSet::from(["b".to_string()]),
        status: "fixture".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    let set = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    index.appearances = BTreeMap::from([
        ("a".to_string(), set(&["s1", "s2", "s3", "s4", "s5"])),
        ("b".to_string(), set(photos_b)),
        ("c".to_string(), set(&["s5"])),
    ]);
    if let Some(name) = name {
        index.entities.insert(
            "b".into(),
            DossierEntity {
                subject: person("b"),
                entity_revision: "fixture".into(),
                display_label: name.into(),
                aliases: vec![],
                origin: EntityOrigin::FaceCluster,
                owner: false,
                source_subject_links: BTreeSet::new(),
                thumbnail_source: None,
                distinct_days: 0,
                coverage: BTreeMap::new(),
            },
        );
    }
    (index, vec![prediction])
}

#[test]
fn without_a_model_choice_a_kinship_name_gives_the_guess_and_its_direction() {
    let (index, mut p) = guess_fixture(Some("Mom"), &["s1", "s2"]);
    assert_eq!(
        leading(&p[0]),
        BTreeSet::from([Predicate::UnresolvedConnection])
    );
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    let lead: Vec<_> = p[0].candidates.iter().filter(|c| c.leading).collect();
    assert_eq!(lead.len(), 1);
    assert_eq!(lead[0].predicate, Predicate::ParentOf);
    // The named person is the parent of the owner, not the reverse.
    assert_eq!(lead[0].subject, person("b"));
    assert_eq!(lead[0].assessment_method, relationships::LIBRARY_PRIOR);
    assert_eq!(p[0].wording, "Possible parent");
    assert!(p[0].detail.contains("name you gave"));
    p[0].validate(&index.evidence).unwrap();
}

#[test]
fn without_a_name_cue_library_counts_give_a_default_guess_and_a_model_choice_wins() {
    let (index, mut p) = guess_fixture(None, &["s1", "s2"]);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::FriendOf]));
    assert_eq!(p[0].wording, "Possible friend");
    // A role the current comparison preferred is never replaced by the rule.
    let (index, mut p) = guess_fixture(Some("Mom"), &["s1", "s2"]);
    for c in &mut p[0].candidates {
        c.assessment = Assessment::Plausible;
        c.assessment_method = "hypothesis-comparison-v8".into();
        c.model_preference = Some(c.predicate == Predicate::SiblingOf);
    }
    relationships::rank(&mut p[0], &index.evidence).unwrap();
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::SiblingOf]));
}

#[test]
fn a_pair_photo_guess_leads_with_its_direction_and_ordinary_names_carry_no_role() {
    let verdict = |predicate, other_is_parent| {
        BTreeMap::from([(
            "b".to_string(),
            pair_scene::Verdict {
                predicate,
                other_is_parent,
            },
        )])
    };
    // "Anna" and "Son" are names, not roles: the photos decide.
    for name in [
        "Anna",
        "Min Son",
        "Nana Lopez",
        "John's wife",
        "Sam\u{2019}s mom",
        "Father John",
        "Business Partner",
        "Dad's friend Bob",
    ] {
        let (index, mut p) = guess_fixture(Some(name), &["s1", "s2"]);
        relationships::guess_from_pair_scenes(
            &index,
            &mut p,
            &verdict(Predicate::PartnerOf, false),
        )
        .unwrap();
        assert_eq!(
            leading(&p[0]),
            BTreeSet::from([Predicate::PartnerOf]),
            "{name}"
        );
    }
    // The owner is the parent when the named person is the child.
    let (index, mut p) = guess_fixture(None, &["s1", "s2"]);
    relationships::guess_from_pair_scenes(&index, &mut p, &verdict(Predicate::ParentOf, false))
        .unwrap();
    let lead: Vec<_> = p[0].candidates.iter().filter(|c| c.leading).collect();
    assert_eq!(lead.len(), 1);
    assert_eq!(
        (lead[0].predicate, &lead[0].subject),
        (Predicate::ParentOf, &person("a"))
    );
    assert_eq!(lead[0].assessment_method, relationships::PAIR_SCENE);
    p[0].validate(&index.evidence).unwrap();
    // The later library rule keeps the photo guess.
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::ParentOf]));
    // A role word in the reviewed name still outranks the photos.
    let (index, mut p) = guess_fixture(Some("Mom"), &["s1", "s2"]);
    relationships::guess_from_pair_scenes(&index, &mut p, &verdict(Predicate::FriendOf, false))
        .unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::ParentOf]));
    for name in ["My Mom", "Mom Jane", "mum"] {
        let (index, mut p) = guess_fixture(Some(name), &["s1", "s2"]);
        relationships::guess_from_pair_scenes(&index, &mut p, &BTreeMap::new()).unwrap();
        assert_eq!(
            leading(&p[0]),
            BTreeSet::from([Predicate::ParentOf]),
            "{name}"
        );
    }
    // No verdict and no name cue changes nothing.
    let (index, mut p) = guess_fixture(None, &["s1", "s2"]);
    let before = leading(&p[0]);
    relationships::guess_from_pair_scenes(&index, &mut p, &BTreeMap::new()).unwrap();
    assert_eq!(leading(&p[0]), before);
}

fn dated(index: &mut EvidenceIndex, days: &[(&str, &str)]) {
    use library_atlas::model::{Asset, Metadata};
    for (id, day) in days {
        index.sources.insert(
            (*id).into(),
            Asset {
                id: (*id).into(),
                kind: "still".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some((*day).into()),
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "camera".into(),
            },
        );
    }
}

fn named(index: &mut EvidenceIndex, id: &str, label: &str) {
    index.entities.insert(
        id.into(),
        DossierEntity {
            subject: person(id),
            entity_revision: "fixture".into(),
            display_label: label.into(),
            aliases: vec![],
            origin: EntityOrigin::FaceCluster,
            owner: id == "a",
            source_subject_links: BTreeSet::new(),
            thumbnail_source: None,
            distinct_days: 0,
            coverage: BTreeMap::new(),
        },
    );
}

#[test]
fn the_library_prior_never_calls_someone_a_generation_apart_a_partner() {
    let photos = ["s1", "s2", "s3", "s4", "s5"];
    let days = [
        ("s1", "2019-03-01"),
        ("s2", "2019-09-01"),
        ("s3", "2020-03-01"),
        ("s4", "2021-03-01"),
        ("s5", "2021-09-01"),
    ];
    let (mut index, mut p) = guess_fixture(None, &photos);
    dated(&mut index, &days);
    // Without an age reading the counts fit a child too: no partner guess.
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert!(!leading(&p[0]).contains(&Predicate::PartnerOf));
    let (mut index, mut p) = guess_fixture(None, &photos);
    dated(&mut index, &days);
    let similar = relationships::Ages {
        similar: BTreeSet::from(["b".to_string()]),
        ..Default::default()
    };
    relationships::guess_from_library(&index, &mut p, &similar).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::PartnerOf]));
    // Two teenagers are of similar age too: never a partner guess, whether
    // the other person or the owner reads as a minor.
    let (mut index, mut p) = guess_fixture(None, &photos);
    dated(&mut index, &days);
    let teen = relationships::Ages {
        similar: BTreeSet::from(["b".to_string()]),
        minors: BTreeSet::from(["b".to_string()]),
        ..Default::default()
    };
    relationships::guess_from_library(&index, &mut p, &teen).unwrap();
    assert!(!leading(&p[0]).contains(&Predicate::PartnerOf));
    let (mut index, mut p) = guess_fixture(None, &photos);
    dated(&mut index, &days);
    let young_owner = relationships::Ages {
        similar: BTreeSet::from(["b".to_string()]),
        owner_stages: vec![(2020, 2), (2020, 2), (2021, 2)],
        ..Default::default()
    };
    relationships::guess_from_library(&index, &mut p, &young_owner).unwrap();
    assert!(!leading(&p[0]).contains(&Predicate::PartnerOf));
    // The same counts for a young child: family, not partner.
    let (mut index, mut p) = guess_fixture(None, &photos);
    dated(&mut index, &days);
    let apart = relationships::Ages {
        apart: BTreeSet::from(["b".to_string()]),
        ..Default::default()
    };
    relationships::guess_from_library(&index, &mut p, &apart).unwrap();
    let lead: Vec<_> = p[0].candidates.iter().filter(|c| c.leading).collect();
    assert_eq!(lead.len(), 1);
    assert_eq!(
        (lead[0].predicate, &lead[0].subject),
        (Predicate::ParentOf, &person("a"))
    );
    // The published wording names the role from the owner's side.
    relationships::refresh_wording(&index, &mut p);
    assert_eq!(p[0].wording, "Possible child");
    // Seen together in one year only, the same child is just family.
    let (mut index, mut p) = guess_fixture(None, &photos);
    dated(
        &mut index,
        &[
            ("s1", "2021-01-01"),
            ("s2", "2021-03-01"),
            ("s3", "2021-05-01"),
            ("s4", "2021-07-01"),
            ("s5", "2021-09-01"),
        ],
    );
    relationships::guess_from_library(&index, &mut p, &apart).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::RelativeOf]));
}

/// The leading role for one named person: (predicate, subject, object).
fn lead_of(predictions: &[Prediction], other: &str) -> Option<(Predicate, SubjectRef, SubjectRef)> {
    let p = predictions
        .iter()
        .find(|p| p.subjects.contains(&person(other)))?;
    let lead: Vec<_> = p.candidates.iter().filter(|c| c.leading).collect();
    match lead.as_slice() {
        [c] => Some((c.predicate, c.subject.clone(), c.object.clone()?)),
        _ => None,
    }
}

#[test]
fn one_day_together_gives_no_guess_and_a_shared_family_name_decides_nothing() {
    let (mut index, mut p) = guess_fixture(None, &["s1", "s2"]);
    dated(&mut index, &[("s1", "2020-05-01"), ("s2", "2020-05-01")]);
    let before = leading(&p[0]);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(leading(&p[0]), before);
    // Relatives often have different family names and unrelated people share
    // common ones, so a shared one gives the same guess as different ones.
    let guess = |owner: &str| {
        let (mut index, mut p) = guess_fixture(Some("Sam Morgan"), &["s1", "s2"]);
        named(&mut index, "a", owner);
        relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
        leading(&p[0])
    };
    assert_eq!(guess("Alex Morgan"), guess("Alex Taylor"));
    assert_ne!(
        guess("Alex Morgan"),
        BTreeSet::from([Predicate::RelativeOf])
    );
    // A kinship word typed in review still decides after one day together.
    let (mut index, mut p) = guess_fixture(Some("Mom"), &["s1", "s2"]);
    dated(&mut index, &[("s1", "2020-05-01"), ("s2", "2020-05-01")]);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::ParentOf]));
}

#[test]
fn office_scenes_support_only_the_colleague_role_and_lead_the_rule_guess() {
    let (mut index, prediction) = fixture(vec![
        context("s1", ContextFeature::Copresence),
        context("s2", ContextFeature::Copresence),
        context("s1", ContextFeature::ProfessionalInteraction),
        context("s2", ContextFeature::ProfessionalInteraction),
    ]);
    let office: BTreeSet<_> = index
        .evidence
        .values()
        .filter(|r| {
            matches!(&r.feature, EvidenceFeature::Context { feature, .. }
                if *feature == ContextFeature::ProfessionalInteraction)
        })
        .map(|r| r.id.clone())
        .collect();
    let support = |predicate| {
        prediction
            .candidates
            .iter()
            .find(|c| c.predicate == predicate)
            .unwrap()
            .support
            .clone()
    };
    assert!(office.is_subset(&support(Predicate::ColleagueOf)));
    assert!(office.is_disjoint(&support(Predicate::PartnerOf)));
    assert!(office.is_disjoint(&support(Predicate::FriendOf)));
    prediction.validate(&index.evidence).unwrap();
    // With no name cue, the rule guess follows the office scenes.
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(person("a")),
        named_subject_ids: BTreeSet::from(["b".to_string()]),
        status: "fixture".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    let set = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    index.appearances = BTreeMap::from([
        ("a".to_string(), set(&["s1", "s2"])),
        ("b".to_string(), set(&["s1", "s2"])),
    ]);
    let mut p = vec![prediction];
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::ColleagueOf]));
}

/// A fictional library: (photo, day, people in it). "a" is the owner. Photos
/// with the owner become co-presence rows; recurring groups become circle rows
/// as the index builder makes them.
fn library(photos: &[(&str, &str, &[&str])]) -> (EvidenceIndex, Vec<Prediction>) {
    let mut index = EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        schema_version: SCHEMA_VERSION.into(),
        revision: "fixture".into(),
        entities: BTreeMap::new(),
        sources: BTreeMap::new(),
        providers: BTreeMap::new(),
        evidence: BTreeMap::new(),
    };
    let mut people = BTreeSet::new();
    // An old photo of nobody, so the library spans enough years for a few
    // years to count as a compact period.
    dated(&mut index, &[("old", "2003-06-01")]);
    for (photo, day, members) in photos {
        dated(&mut index, &[(*photo, *day)]);
        for m in *members {
            people.insert(m.to_string());
            index
                .appearances
                .entry(m.to_string())
                .or_default()
                .insert(photo.to_string());
        }
        // Face co-presence rows cover at most four reviewed people.
        if members.contains(&"a") && (2..=4).contains(&members.len()) {
            let r = row(
                photo,
                EvidenceFeature::Context {
                    feature: ContextFeature::Copresence,
                    subjects: members.iter().map(|m| person(m)).collect(),
                    polarity: Polarity::Positive,
                },
            );
            index.evidence.insert(r.id.clone(), r);
        }
    }
    for id in &people {
        named(&mut index, id, &format!("Fictional {id}"));
    }
    let others: BTreeSet<String> = people.iter().filter(|p| *p != "a").cloned().collect();
    let circles =
        library_atlas::prediction::circles::find(&index.appearances, &index.sources, &others);
    for circle in library_atlas::prediction::circles::with_owner(circles, &index.appearances, "a") {
        for (member, photos) in &circle.photos {
            for photo in photos {
                let r = row(
                    photo,
                    EvidenceFeature::Context {
                        feature: ContextFeature::LibraryCircle,
                        subjects: vec![person("a"), person(member)],
                        polarity: Polarity::Positive,
                    },
                );
                index.evidence.insert(r.id.clone(), r);
            }
        }
    }
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(person("a")),
        named_subject_ids: people,
        status: "fixture".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    let predictions = relationships::derive(&mut index, &[], "fixture").unwrap();
    (index, predictions)
}

fn role_of(predictions: &[Prediction], other: &str) -> (BTreeSet<Predicate>, String) {
    let p = predictions
        .iter()
        .find(|p| p.subjects.contains(&person(other)))
        .unwrap_or_else(|| panic!("no finding for {other}"));
    (leading(p), p.detail.clone())
}

fn verdicts(rows: &[(&str, Predicate, bool)]) -> BTreeMap<String, pair_scene::Verdict> {
    rows.iter()
        .map(|(id, predicate, other_is_parent)| {
            (
                id.to_string(),
                pair_scene::Verdict {
                    predicate: *predicate,
                    other_is_parent: *other_is_parent,
                },
            )
        })
        .collect()
}

/// The owner's birth year as a leading date-of-birth finding.
fn born(predictions: &mut Vec<Prediction>, year: i32) {
    born_of(predictions, "a", year);
}

/// A person's birth year as a leading date-of-birth finding.
fn born_of(predictions: &mut Vec<Prediction>, id: &str, year: i32) {
    let mut p = predictions[0].clone();
    p.domain = "dates".into();
    p.semantic_slot = "date_of_birth".into();
    let mut c = p.candidates[0].clone();
    c.predicate = Predicate::DateOfBirth;
    c.subject = person(id);
    c.object = None;
    c.value = CandidateValue::Date {
        value: DateValue::Year {
            year,
            calendar: "gregorian".into(),
        },
    };
    c.leading = true;
    p.candidates = vec![c];
    predictions.push(p);
}

#[test]
fn a_strong_partner_pattern_replaces_a_friends_reading_of_posed_photos() {
    let (index, mut p) = library(&[
        ("p1", "2019-02-01", &["a", "b"]),
        ("p2", "2019-08-01", &["a", "b"]),
        ("p3", "2020-05-01", &["a", "b"]),
        ("p4", "2021-03-01", &["a", "b"]),
        ("p5", "2022-01-01", &["a", "b", "c"]),
        ("p6", "2022-06-01", &["a", "c"]),
    ]);
    // Posed couple photos look like friends to the pair-photo reading.
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[("b", Predicate::FriendOf, false)]),
    )
    .unwrap();
    assert_eq!(role_of(&p, "b").0, BTreeSet::from([Predicate::FriendOf]));
    // Without a reading of their ages the pattern could be a child or a
    // parent too: it does not replace the friend reading.
    let mut unread = p.clone();
    relationships::guess_from_library(&index, &mut unread, &relationships::Ages::default())
        .unwrap();
    assert_eq!(
        role_of(&unread, "b").0,
        BTreeSet::from([Predicate::FriendOf])
    );
    // Of similar age but never at the owner's home or away just the two of
    // them: a sibling or a best friend fits as well, so it does not either.
    let ages = relationships::Ages {
        similar: BTreeSet::from(["b".to_string()]),
        ..Default::default()
    };
    let mut counts_only = p.clone();
    relationships::guess_from_library(&index, &mut counts_only, &ages).unwrap();
    assert_eq!(
        role_of(&counts_only, "b").0,
        BTreeSet::from([Predicate::FriendOf])
    );
    // With two trips just the two of them, far from the owner's home, it does.
    let mut index = index;
    let home = [10.0, 20.0];
    for (i, day) in [
        "2019-01-07",
        "2019-03-11",
        "2019-05-13",
        "2019-09-09",
        "2019-11-11",
        "2020-01-13",
    ]
    .iter()
    .enumerate()
    {
        located(&mut index, &format!("h{i}"), day, 20, home);
    }
    // A home photographed through the year, not a few visits.
    for month in 1..=12 {
        for day in [3, 24] {
            let date = format!("2019-{month:02}-{day:02}");
            located(&mut index, &format!("e{date}"), &date, 21, home);
        }
    }
    located(&mut index, "p1", "2019-02-01", 12, [12.0, 20.0]);
    located(&mut index, "p3", "2020-05-01", 12, [10.0, 23.0]);
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    let (role, detail) = role_of(&p, "b");
    assert_eq!(role, BTreeSet::from([Predicate::PartnerOf]), "{detail}");
    assert!(detail.contains("more than anyone else"), "{detail}");
    assert!(detail.contains("2 trips just the two of you"), "{detail}");
    // A kinship reading of the pair photos is not replaced.
    let (index, mut p) = library(&[
        ("p1", "2019-02-01", &["a", "b"]),
        ("p2", "2019-08-01", &["a", "b"]),
        ("p3", "2020-05-01", &["a", "b"]),
        ("p4", "2021-03-01", &["a", "b"]),
    ]);
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[("b", Predicate::SiblingOf, false)]),
    )
    .unwrap();
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(role_of(&p, "b").0, BTreeSet::from([Predicate::SiblingOf]));
}

#[test]
fn someone_often_pictured_just_with_the_likely_parent_is_the_second_parent() {
    let photos: &[(&str, &str, &[&str])] = &[
        ("f1", "2016-01-01", &["a", "m", "f"]),
        ("f2", "2018-04-01", &["a", "m", "f"]),
        ("q1", "2017-02-01", &["m", "f"]),
        ("q2", "2019-03-01", &["m", "f"]),
        ("q3", "2021-05-01", &["m", "f"]),
    ];
    let (index, mut p) = library(photos);
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[("m", Predicate::ParentOf, true)]),
    )
    .unwrap();
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    let second = p
        .iter()
        .find(|p| p.subjects.contains(&person("f")))
        .unwrap();
    let lead: Vec<_> = second.candidates.iter().filter(|c| c.leading).collect();
    assert_eq!(lead.len(), 1);
    // The second person is the parent of the owner, not the reverse.
    assert_eq!(
        (lead[0].predicate, &lead[0].subject),
        (Predicate::ParentOf, &person("f"))
    );
    assert!(second.detail.contains("likely parent"));
    // Someone the pair photos put at the owner's age is not a parent.
    let (index, mut p) = library(photos);
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[("m", Predicate::ParentOf, true)]),
    )
    .unwrap();
    let ages = relationships::Ages {
        similar: BTreeSet::from(["f".to_string()]),
        ..Default::default()
    };
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    assert!(!role_of(&p, "f").0.contains(&Predicate::ParentOf));
    // Nor is someone a generation younger: the owner's child, pictured with
    // the owner's parent.
    let (index, mut p) = library(photos);
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[("m", Predicate::ParentOf, true)]),
    )
    .unwrap();
    let younger = relationships::Ages {
        apart: BTreeSet::from(["f".to_string()]),
        ..Default::default()
    };
    relationships::guess_from_library(&index, &mut p, &younger).unwrap();
    // The owner's child, pictured with the owner over two years: the owner
    // is the parent, never the reverse.
    assert_eq!(
        lead_of(&p, "f"),
        Some((Predicate::ParentOf, person("a"), person("f")))
    );
    // With no age reading the pattern is only a rough guess.
    assert!(detail_of_unknown_age(photos).contains("rough guess"));
}

fn detail_of_unknown_age(photos: &[(&str, &str, &[&str])]) -> String {
    let (index, mut p) = library(photos);
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[("m", Predicate::ParentOf, true)]),
    )
    .unwrap();
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    role_of(&p, "f").1
}

/// A team photographed together on weekdays in 2024-2025, rarely with the
/// owner, plus one photo of the owner with them.
fn team() -> (EvidenceIndex, Vec<Prediction>) {
    library(&[
        ("t1", "2024-03-04", &["x", "y", "z"]),
        ("t2", "2024-05-07", &["x", "y", "z"]),
        ("t3", "2024-09-10", &["x", "y", "z"]),
        ("t4", "2025-01-14", &["x", "y", "z"]),
        ("t5", "2025-06-24", &["x", "y", "z"]),
        ("t6", "2025-11-26", &["a", "x", "y", "z", "w1", "w2"]),
    ])
}

#[test]
fn a_recurring_group_is_colleagues_or_classmates_by_the_owners_age_then() {
    // Owner born 1990: 34 in 2024, so colleagues.
    let (index, mut p) = team();
    born(&mut p, 1990);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    for member in ["x", "y", "z"] {
        let (role, detail) = role_of(&p, member);
        assert_eq!(role, BTreeSet::from([Predicate::ColleagueOf]), "{member}");
        assert!(detail.contains("between 2024 and 2025"), "{detail}");
    }
    // Owner born 2006: 18 in 2024, so school or college connections.
    let (index, mut p) = team();
    born(&mut p, 2006);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(
        role_of(&p, "x").0,
        BTreeSet::from([Predicate::SchoolConnection])
    );
    // A student's weekday base is their school: a group photographed there
    // stays school connections, not colleagues.
    let (mut index, mut p) = team();
    born(&mut p, 2006);
    let (home, base) = ([10.0, 20.0], [10.05, 20.0]);
    for (i, day) in [
        "2024-01-08",
        "2024-02-19",
        "2024-03-11",
        "2024-04-08",
        "2024-05-13",
        "2024-07-08",
        "2024-08-12",
        "2024-09-09",
        "2024-10-14",
        "2024-11-11",
    ]
    .iter()
    .enumerate()
    {
        located(&mut index, &format!("h{i}"), day, 18, home);
        located(&mut index, &format!("w{i}"), day, 8, base);
    }
    located(&mut index, "t1", "2024-03-04", 8, base);
    located(&mut index, "t2", "2024-05-07", 8, base);
    located(&mut index, "t3", "2024-09-10", 8, base);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    let (role, detail) = role_of(&p, "x");
    assert_eq!(
        role,
        BTreeSet::from([Predicate::SchoolConnection]),
        "{detail}"
    );
    // A group holding someone a generation apart (pupils with a teacher,
    // children with their parents) is not a group of colleagues.
    let (index, mut p) = team();
    born(&mut p, 1990);
    let apart = relationships::Ages {
        apart: BTreeSet::from(["x".to_string()]),
        ..Default::default()
    };
    relationships::guess_from_library(&index, &mut p, &apart).unwrap();
    assert!(!role_of(&p, "y").0.contains(&Predicate::ColleagueOf));
    // Without a birth date the group's role stays a rough friend guess.
    let (index, mut p) = team();
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    let (role, detail) = role_of(&p, "x");
    assert_eq!(role, BTreeSet::from([Predicate::FriendOf]));
    assert!(detail.contains("rough guess"));
}

#[test]
fn without_a_birth_date_the_owners_life_stage_in_photos_decides_the_group() {
    let stages = |stage: usize| relationships::Ages {
        owner_stages: vec![(2024, stage), (2025, stage), (2025, stage)],
        ..Default::default()
    };
    // Past study age in the pair photos of those years: colleagues.
    let (index, mut p) = team();
    relationships::guess_from_library(&index, &mut p, &stages(4)).unwrap();
    let (role, detail) = role_of(&p, "x");
    assert_eq!(role, BTreeSet::from([Predicate::ColleagueOf]), "{detail}");
    assert!(detail.contains("past study age"), "{detail}");
    // A teenager then: school connections.
    let (index, mut p) = team();
    relationships::guess_from_library(&index, &mut p, &stages(2)).unwrap();
    assert_eq!(
        role_of(&p, "x").0,
        BTreeSet::from([Predicate::SchoolConnection])
    );
    // A young adult could be at college or at work: only a rough guess.
    let (index, mut p) = team();
    relationships::guess_from_library(&index, &mut p, &stages(3)).unwrap();
    assert_eq!(role_of(&p, "x").0, BTreeSet::from([Predicate::FriendOf]));
    // A single reading is not enough to stand in for a birth date.
    let (index, mut p) = team();
    let one = relationships::Ages {
        owner_stages: vec![(2024, 4)],
        ..Default::default()
    };
    relationships::guess_from_library(&index, &mut p, &one).unwrap();
    assert_eq!(role_of(&p, "x").0, BTreeSet::from([Predicate::FriendOf]));
}

#[test]
fn a_work_group_follows_the_local_working_week() {
    // Sunday to Thursday, where the weekend is Friday and Saturday: half the
    // days are on a Saturday-Sunday weekend, but every one is a working day.
    let rows: &[(&str, &str, &[&str])] = &[
        ("t1", "2024-03-03", &["x", "y", "z"]),
        ("t2", "2024-05-07", &["x", "y", "z"]),
        ("t3", "2024-09-08", &["x", "y", "z"]),
        ("t4", "2025-01-14", &["x", "y", "z"]),
        ("t5", "2025-06-22", &["x", "y", "z"]),
        ("t6", "2025-11-26", &["a", "x", "y", "z", "w1", "w2"]),
    ];
    let role_at = |gps: Option<[f64; 2]>| {
        let (mut index, mut p) = library(rows);
        for (id, _, _) in rows {
            if let Some(asset) = index.sources.get_mut(*id) {
                asset.gps = gps;
            }
        }
        born(&mut p, 1990);
        relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
        role_of(&p, "x").0
    };
    // A city with a Friday-Saturday weekend.
    assert_eq!(
        role_at(Some([24.71, 46.68])),
        BTreeSet::from([Predicate::ColleagueOf])
    );
    // Unlocated, the usual Saturday-Sunday weekend: not clearly work days.
    assert_eq!(role_at(None), BTreeSet::from([Predicate::FriendOf]));
}

#[test]
fn someone_pictured_mostly_with_the_owners_family_is_a_relative() {
    let (index, mut p) = library(&[
        ("h1", "2018-01-01", &["a", "m", "s", "k"]),
        ("h2", "2019-01-01", &["a", "m", "k"]),
        ("h3", "2020-01-01", &["m", "s", "k"]),
        ("h4", "2021-01-01", &["s", "k"]),
        ("h5", "2022-01-01", &["a", "s"]),
    ]);
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[
            ("m", Predicate::ParentOf, true),
            ("s", Predicate::SiblingOf, false),
        ]),
    )
    .unwrap();
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    let (role, detail) = role_of(&p, "k");
    assert_eq!(role, BTreeSet::from([Predicate::RelativeOf]));
    assert!(detail.contains("your family"), "{detail}");
}

#[test]
fn a_group_needs_clearly_more_weekdays_than_chance_and_an_adult_owner() {
    // The same group photographed on weekends: friends, not colleagues.
    let (index, mut p) = library(&[
        ("t1", "2024-03-02", &["x", "y", "z"]),
        ("t2", "2024-05-04", &["x", "y", "z"]),
        ("t3", "2024-09-08", &["x", "y", "z"]),
        ("t4", "2025-01-12", &["x", "y", "z"]),
        ("t5", "2025-06-21", &["x", "y", "z"]),
        ("t6", "2025-11-26", &["a", "x", "y", "z", "w1", "w2"]),
    ]);
    born(&mut p, 1990);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(role_of(&p, "x").0, BTreeSet::from([Predicate::FriendOf]));
    // Photos from the owner's early childhood are not school photos.
    let (index, mut p) = team();
    born(&mut p, 2022);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(role_of(&p, "x").0, BTreeSet::from([Predicate::FriendOf]));
}

#[test]
fn a_group_holding_family_or_one_the_owner_never_joins_gives_no_group_role() {
    // The owner's sibling is in the group: a family circle, not colleagues.
    let (index, mut p) = library(&[
        ("t1", "2024-03-04", &["x", "y", "z"]),
        ("t2", "2024-05-07", &["x", "y", "z"]),
        ("t3", "2024-09-10", &["x", "y", "z"]),
        ("t4", "2025-01-14", &["x", "y", "z"]),
        ("t5", "2025-06-24", &["x", "y", "z"]),
        ("t6", "2025-11-26", &["a", "x", "y", "z", "w1", "w2"]),
        ("s1", "2024-12-25", &["a", "x"]),
        ("s2", "2025-12-25", &["a", "x"]),
    ]);
    born(&mut p, 1990);
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[("x", Predicate::SiblingOf, false)]),
    )
    .unwrap();
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert_eq!(role_of(&p, "x").0, BTreeSet::from([Predicate::SiblingOf]));
    for member in ["y", "z"] {
        assert!(
            !role_of(&p, member).0.contains(&Predicate::ColleagueOf),
            "{member}"
        );
    }
    // A group the owner never appears with (say, a child's team) links no one
    // to the owner.
    let (_, p) = library(&[
        ("t1", "2024-03-04", &["x", "y", "z"]),
        ("t2", "2024-05-07", &["x", "y", "z"]),
        ("t3", "2024-09-10", &["x", "y", "z"]),
        ("t4", "2025-01-14", &["x", "y", "z"]),
        ("t5", "2025-06-24", &["x", "y", "z"]),
        ("t6", "2025-11-26", &["x", "y", "z"]),
        ("o1", "2025-02-01", &["a", "q"]),
        ("o2", "2025-03-01", &["a", "q"]),
    ]);
    assert!(p.iter().all(|p| !p.subjects.contains(&person("x"))));
}

/// A located photo taken at `hour`:40 UTC; at longitude 20 that is about
/// `hour + 1` local time on the solar clock.
fn located(index: &mut EvidenceIndex, id: &str, day: &str, hour: u32, gps: [f64; 2]) {
    use library_atlas::model::{Asset, Metadata};
    index.sources.insert(
        id.into(),
        Asset {
            id: id.into(),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some(day.into()),
            capture_utc: Some(format!("{day}T{hour:02}:40:00Z")),
            date_conflict: false,
            gps: Some(gps),
            gps_conflict: false,
            origin: "camera".into(),
        },
    );
}

#[test]
fn someone_photographed_at_the_owners_workplace_in_working_hours_is_a_colleague() {
    let home = [10.0, 20.0];
    let work = [10.05, 20.0];
    let routine = |index: &mut EvidenceIndex| {
        // Evenings at home and weekday mornings at work through 2023.
        for (i, day) in [
            "2023-01-09",
            "2023-02-20",
            "2023-03-13",
            "2023-04-10",
            "2023-05-08",
            "2023-07-10",
            "2023-08-14",
            "2023-09-11",
            "2023-10-09",
            "2023-11-13",
        ]
        .iter()
        .enumerate()
        {
            located(index, &format!("h{i}"), day, 18, home);
            located(index, &format!("w{i}"), day, 8, work);
        }
        // A home photographed through the year, not a few visits.
        for month in 1..=12 {
            for day in [3, 24] {
                let date = format!("2023-{month:02}-{day:02}");
                located(index, &format!("e{date}"), &date, 21, home);
            }
        }
    };
    let (mut index, mut p) = library(&[
        ("c1", "2023-03-06", &["a", "c"]),
        ("c2", "2023-06-21", &["a", "c"]),
    ]);
    routine(&mut index);
    located(&mut index, "c1", "2023-03-06", 8, work);
    located(&mut index, "c2", "2023-06-21", 8, work);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    let (role, detail) = role_of(&p, "c");
    assert_eq!(role, BTreeSet::from([Predicate::ColleagueOf]), "{detail}");
    assert!(detail.contains("at your workplace"), "{detail}");
    // No analysed photo shows a work setting: the base could be a daycare
    // or a campus, so this is only a rough guess.
    assert!(detail.contains("rough guess"), "{detail}");

    // An owner of school age then: a weekday base is not a workplace.
    let (mut index, mut p) = library(&[
        ("c1", "2023-03-06", &["a", "c"]),
        ("c2", "2023-06-21", &["a", "c"]),
    ]);
    routine(&mut index);
    located(&mut index, "c1", "2023-03-06", 8, work);
    located(&mut index, "c2", "2023-06-21", 8, work);
    born(&mut p, 2010);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert!(!role_of(&p, "c").0.contains(&Predicate::ColleagueOf));

    // The same two photos taken on a weekend say nothing about work.
    let (mut index, mut p) = library(&[
        ("c1", "2023-03-04", &["a", "c"]),
        ("c2", "2023-06-24", &["a", "c"]),
    ]);
    routine(&mut index);
    located(&mut index, "c1", "2023-03-04", 8, work);
    located(&mut index, "c2", "2023-06-24", 8, work);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    let (role, _) = role_of(&p, "c");
    assert!(!role.contains(&Predicate::ColleagueOf));
}

#[test]
fn an_older_person_often_pictured_just_with_the_partner_is_the_partners_parent() {
    let rows: &[(&str, &str, &[&str])] = &[
        ("p1", "2020-02-01", &["a", "p"]),
        ("p2", "2020-08-01", &["a", "p"]),
        ("p3", "2021-02-01", &["a", "p"]),
        ("p4", "2021-08-01", &["a", "p"]),
        ("p5", "2022-02-01", &["a", "p"]),
        ("m1", "2020-05-01", &["p", "m"]),
        ("m2", "2021-05-01", &["p", "m"]),
        ("m3", "2022-05-01", &["p", "m"]),
        ("m4", "2021-12-25", &["a", "p", "m"]),
        ("m5", "2022-12-25", &["a", "p", "m"]),
    ];
    let older = relationships::Ages {
        apart: BTreeSet::from(["m".to_string()]),
        older: BTreeSet::from(["m".to_string()]),
        similar: BTreeSet::from(["p".to_string()]),
        ..Default::default()
    };
    let (index, mut p) = library(rows);
    relationships::guess_from_library(&index, &mut p, &older).unwrap();
    assert_eq!(role_of(&p, "p").0, BTreeSet::from([Predicate::PartnerOf]));
    let (role, detail) = role_of(&p, "m");
    assert_eq!(role, BTreeSet::from([Predicate::RelativeOf]), "{detail}");
    assert!(detail.contains("partner's parent"), "{detail}");
    // When the would-be partner already has another role (here a colleague
    // from the pair photos), the dossier claims no partner, so no in-law.
    let (index, mut p) = library(rows);
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[("p", Predicate::ColleagueOf, false)]),
    )
    .unwrap();
    relationships::guess_from_library(&index, &mut p, &older).unwrap();
    assert!(!role_of(&p, "m").1.contains("partner's parent"));
    // A generation younger (the owner's own child, pictured with the
    // partner) is never a partner's parent.
    let younger = relationships::Ages {
        apart: BTreeSet::from(["m".to_string()]),
        ..Default::default()
    };
    let (index, mut p) = library(rows);
    relationships::guess_from_library(&index, &mut p, &younger).unwrap();
    assert!(!role_of(&p, "m").1.contains("partner's parent"));
    // Without a generation gap the same pattern names no in-law.
    let (index, mut p) = library(rows);
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert!(!role_of(&p, "m").1.contains("partner's parent"));
}

/// One pair-photo answer: the owner's and the other person's life stage,
/// who looks older ("owner", "other" or "similar") and the relationship read.
fn pair_row(
    other: &str,
    source: &str,
    stages: (&str, &str),
    older: &str,
    relation: &str,
) -> pair_scene::Row {
    pair_scene::Row {
        other: other.into(),
        source: source.into(),
        input: String::new(),
        owner_stage: stages.0.into(),
        other_stage: stages.1.into(),
        older: older.into(),
        relation: relation.into(),
        interaction: String::new(),
    }
}

/// A relationship-scene appearance row, as the scene step writes it.
fn appearance(index: &mut EvidenceIndex, source: &str, id: &str, stage: &str) {
    let r = row(
        source,
        EvidenceFeature::PersonAppearance {
            subject: person(id),
            description: format!(
                "Approximate visible life stage: {stage} (appearance estimate). Sitting on a bench."
            ),
            clothing: String::new(),
            action: String::new(),
            expression: String::new(),
            interaction: String::new(),
            with_subject: None,
            scene: String::new(),
        },
    );
    index.evidence.insert(r.id.clone(), r);
}

/// The owner (Alex) with a child (Sam), photographed from babyhood over the
/// years, and with Alex's own parent (Robin), plus a friend. Sam is the
/// person pictured with Alex most, often just the two of them: the partner
/// pattern, a generation younger.
fn family_library() -> (EvidenceIndex, Vec<Prediction>) {
    let (mut index, predictions) = library(&[
        ("k1", "2015-06-01", &["a", "k"]),
        ("k2", "2016-07-01", &["a", "k"]),
        ("k3", "2018-08-01", &["a", "k"]),
        ("k4", "2020-09-01", &["a", "k"]),
        ("k5", "2022-10-01", &["a", "k", "r"]),
        ("r1", "2016-12-25", &["a", "r"]),
        ("r2", "2019-12-25", &["a", "r"]),
        ("f1", "2017-04-01", &["a", "f"]),
        ("f2", "2021-04-01", &["a", "f"]),
    ]);
    named(&mut index, "a", "Alex Morgan");
    // A surname shared or not decides nothing.
    named(&mut index, "k", "Sam Morgan");
    named(&mut index, "r", "Robin Lee");
    named(&mut index, "f", "Casey Springfield");
    (index, predictions)
}

#[test]
fn a_child_is_guessed_from_pair_photos_and_a_parent_stays_a_parent() {
    let (index, mut p) = family_library();
    let rows = vec![
        // Sam grows up across the library; the model misreads closeness as a
        // couple once, and once as siblings.
        pair_row(
            "k",
            "k1",
            ("young_adult", "baby"),
            "owner",
            "parent_and_child",
        ),
        pair_row("k", "k2", ("young_adult", "baby"), "owner", "couple"),
        pair_row("k", "k3", ("young_adult", "child"), "owner", "siblings"),
        pair_row(
            "k",
            "k4",
            ("middle_adult", "child"),
            "owner",
            "parent_and_child",
        ),
        pair_row(
            "r",
            "r1",
            ("young_adult", "older_adult"),
            "other",
            "parent_and_child",
        ),
        pair_row(
            "r",
            "r2",
            ("young_adult", "older_adult"),
            "other",
            "parent_and_child",
        ),
        pair_row(
            "f",
            "f1",
            ("young_adult", "young_adult"),
            "similar",
            "friends",
        ),
        pair_row(
            "f",
            "f2",
            ("middle_adult", "middle_adult"),
            "similar",
            "friends",
        ),
    ];
    let verdicts = pair_scene::decide(&rows);
    let ages = pair_scene::ages(&rows, &index);
    assert!(ages.apart.contains("k") && !ages.older.contains("k"));
    assert!(ages.older.contains("r"));
    relationships::guess_from_pair_scenes(&index, &mut p, &verdicts).unwrap();
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    relationships::refresh_wording(&index, &mut p);
    // Alex is Sam's parent, never the reverse, and Sam is not a partner.
    assert_eq!(
        lead_of(&p, "k"),
        Some((Predicate::ParentOf, person("a"), person("k")))
    );
    let wording = |id: &str| {
        p.iter()
            .find(|p| p.subjects.contains(&person(id)))
            .unwrap()
            .wording
            .clone()
    };
    assert_eq!(wording("k"), "Possible child");
    // Robin is Alex's parent.
    assert_eq!(
        lead_of(&p, "r"),
        Some((Predicate::ParentOf, person("r"), person("a")))
    );
    assert_eq!(wording("r"), "Possible parent");
    assert_eq!(role_of(&p, "f").0, BTreeSet::from([Predicate::FriendOf]));
    for prediction in &p {
        prediction.validate(&index.evidence).unwrap();
    }
}

#[test]
fn without_pair_photos_scene_life_stages_make_a_child_a_child_not_a_partner() {
    // No ages at all: the counts alone never make a partner.
    let (index, mut p) = family_library();
    relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
    assert!(!role_of(&p, "k").0.contains(&Predicate::PartnerOf));
    // The relationship scenes read Sam as a child beside an adult Alex.
    let (mut index, mut p) = family_library();
    for (source, alex, sam) in [
        ("k1", "young adult", "child"),
        ("k3", "young adult", "child"),
        ("k4", "middle adult", "teen"),
    ] {
        appearance(&mut index, source, "a", alex);
        appearance(&mut index, source, "k", sam);
    }
    // An unclear reading is no reading.
    appearance(&mut index, "k5", "k", "unclear");
    let ages = pair_scene::ages(&[], &index);
    assert!(ages.apart.contains("k") && !ages.older.contains("k"));
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    relationships::refresh_wording(&index, &mut p);
    assert_eq!(
        lead_of(&p, "k"),
        Some((Predicate::ParentOf, person("a"), person("k")))
    );
    let (_, detail) = role_of(&p, "k");
    assert!(detail.contains("generation younger"), "{detail}");
    // A pair-photo reading of the same photo wins over the scene reading.
    let similar = [
        pair_row(
            "k",
            "k1",
            ("young_adult", "young_adult"),
            "similar",
            "couple",
        ),
        pair_row(
            "k",
            "k3",
            ("young_adult", "young_adult"),
            "similar",
            "couple",
        ),
        pair_row(
            "k",
            "k4",
            ("middle_adult", "middle_adult"),
            "similar",
            "couple",
        ),
    ];
    let ages = pair_scene::ages(&similar, &index);
    assert!(!ages.apart.contains("k") && ages.similar.contains("k"));
}

#[test]
fn a_younger_person_often_pictured_just_with_the_partner_is_the_owners_child() {
    let rows: &[(&str, &str, &[&str])] = &[
        ("p1", "2020-02-01", &["a", "p"]),
        ("p2", "2020-08-01", &["a", "p"]),
        ("p3", "2021-02-01", &["a", "p"]),
        ("p4", "2021-08-01", &["a", "p"]),
        ("p5", "2022-02-01", &["a", "p"]),
        // A stepchild or a child mostly photographed by the owner with the
        // partner; with the owner on one weekend only.
        ("c1", "2020-05-01", &["p", "c"]),
        ("c2", "2021-05-01", &["p", "c"]),
        ("c3", "2022-05-01", &["p", "c"]),
        ("c4", "2021-12-25", &["a", "p", "c"]),
        ("c5", "2021-12-26", &["a", "p", "c"]),
    ];
    let younger = relationships::Ages {
        apart: BTreeSet::from(["c".to_string()]),
        similar: BTreeSet::from(["p".to_string()]),
        ..Default::default()
    };
    let (index, mut p) = library(rows);
    relationships::guess_from_library(&index, &mut p, &younger).unwrap();
    assert_eq!(role_of(&p, "p").0, BTreeSet::from([Predicate::PartnerOf]));
    assert_eq!(
        lead_of(&p, "c"),
        Some((Predicate::ParentOf, person("a"), person("c")))
    );
    assert!(role_of(&p, "c").1.contains("likely partner"));
    // A generation older in the same pattern is the partner's parent, a
    // relative, not the owner's child.
    let older = relationships::Ages {
        apart: BTreeSet::from(["c".to_string()]),
        older: BTreeSet::from(["c".to_string()]),
        ..Default::default()
    };
    let (index, mut p) = library(rows);
    relationships::guess_from_library(&index, &mut p, &older).unwrap();
    assert_eq!(role_of(&p, "c").0, BTreeSet::from([Predicate::RelativeOf]));
}

#[test]
fn step_and_child_words_typed_in_review_give_the_direction() {
    for (name, parent_is_other) in [
        ("My daughter", false),
        ("Stepdaughter", false),
        ("Stepson", false),
        ("Stepdad", true),
        ("Stepmum", true),
    ] {
        let (index, mut p) = guess_fixture(Some(name), &["s1", "s2"]);
        relationships::guess_from_library(&index, &mut p, &relationships::Ages::default()).unwrap();
        relationships::refresh_wording(&index, &mut p);
        let lead: Vec<_> = p[0].candidates.iter().filter(|c| c.leading).collect();
        assert_eq!(lead.len(), 1, "{name}");
        assert_eq!(lead[0].predicate, Predicate::ParentOf, "{name}");
        let expected = if parent_is_other {
            person("b")
        } else {
            person("a")
        };
        assert_eq!(lead[0].subject, expected, "{name}");
        let wording = if parent_is_other {
            "Possible parent"
        } else {
            "Possible child"
        };
        assert_eq!(p[0].wording, wording, "{name}");
    }
}

#[test]
fn comparison_asks_last_about_owner_pairs_a_publication_guess_will_lead() {
    let verdicts = BTreeMap::from([(
        "b".to_string(),
        pair_scene::Verdict {
            predicate: Predicate::FriendOf,
            other_is_parent: false,
        },
    )]);
    // A pair-photo verdict replaces any comparison answer at publication.
    let (index, p) = guess_fixture(None, &["s1", "s2"]);
    assert_eq!(
        comparison::overridden_by_guess(&index, &p, &verdicts),
        BTreeSet::from([p[0].id.clone()])
    );
    // So does a role word in the reviewed name ("Mom"), even with no verdict.
    let (index, p) = guess_fixture(Some("Mom"), &["s1", "s2"]);
    assert_eq!(
        comparison::overridden_by_guess(&index, &p, &BTreeMap::new()),
        BTreeSet::from([p[0].id.clone()])
    );
    // An ordinary name and no verdict: the comparison answer is what leads.
    let (index, p) = guess_fixture(Some("Alex Morgan"), &["s1", "s2"]);
    assert!(comparison::overridden_by_guess(&index, &p, &BTreeMap::new()).is_empty());
    // Working on a copy leaves the predictions themselves unchanged.
    let before = leading(&p[0]);
    comparison::overridden_by_guess(&index, &p, &verdicts);
    assert_eq!(leading(&p[0]), before);
}

#[test]
fn partners_of_different_periods_each_lead_their_own_years() {
    let mut photos: Vec<(String, String, Vec<&str>)> = vec![];
    // Eight photos just with "b" between 2010 and 2013.
    for (n, day) in [
        "2010-02-01",
        "2010-08-01",
        "2011-03-01",
        "2011-09-01",
        "2012-04-01",
        "2012-10-01",
        "2013-05-01",
        "2013-11-01",
    ]
    .iter()
    .enumerate()
    {
        photos.push((format!("b{n}"), day.to_string(), vec!["a", "b"]));
    }
    // Later, five photos just with "c" between 2017 and 2020.
    for (n, day) in [
        "2017-02-01",
        "2018-03-01",
        "2018-09-01",
        "2019-04-01",
        "2020-05-01",
    ]
    .iter()
    .enumerate()
    {
        photos.push((format!("c{n}"), day.to_string(), vec!["a", "c"]));
    }
    let rows: Vec<(&str, &str, &[&str])> = photos
        .iter()
        .map(|(p, d, m)| (p.as_str(), d.as_str(), m.as_slice()))
        .collect();
    let (index, mut p) = library(&rows);
    let ages = relationships::Ages {
        similar: BTreeSet::from(["b".to_string(), "c".to_string()]),
        ..Default::default()
    };
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    assert_eq!(role_of(&p, "b").0, BTreeSet::from([Predicate::PartnerOf]));
    let (role, detail) = role_of(&p, "c");
    assert_eq!(role, BTreeSet::from([Predicate::PartnerOf]), "{detail}");
    assert!(detail.contains("in those years"), "{detail}");
}

#[test]
fn a_friends_child_pictured_with_the_owner_is_not_the_owners_child() {
    // The owner's friend (similar age) and the friend's child: often together
    // with the owner over three years, and just the child with the friend
    // (their parent) on several days.
    let rows: &[(&str, &str, &[&str])] = &[
        ("v1", "2020-04-01", &["a", "f", "k"]),
        ("v2", "2020-10-01", &["a", "f", "k"]),
        ("v3", "2021-04-01", &["a", "f", "k"]),
        ("v4", "2021-10-01", &["a", "k"]),
        ("v5", "2022-04-01", &["a", "f", "k"]),
        ("k1", "2020-06-01", &["f", "k"]),
        ("k2", "2021-06-01", &["f", "k"]),
        ("k3", "2022-06-01", &["f", "k"]),
    ];
    let ages = relationships::Ages {
        apart: BTreeSet::from(["k".to_string()]),
        similar: BTreeSet::from(["f".to_string()]),
        ..Default::default()
    };
    let (index, mut p) = library(rows);
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    assert!(
        !role_of(&p, "k").0.contains(&Predicate::ParentOf),
        "{:?}",
        role_of(&p, "k")
    );
}

#[test]
fn a_partner_used_for_family_guesses_needs_the_partner_guess_conditions() {
    // Often pictured just with the owner, but with no reading of their age:
    // not named a partner, so a younger person pictured just with them is
    // not guessed the owner's child either.
    let rows: &[(&str, &str, &[&str])] = &[
        ("p1", "2020-02-01", &["a", "p"]),
        ("p2", "2020-08-01", &["a", "p"]),
        ("p3", "2021-02-01", &["a", "p"]),
        ("p4", "2021-08-01", &["a", "p"]),
        ("p5", "2022-02-01", &["a", "p"]),
        ("c1", "2020-05-01", &["p", "c"]),
        ("c2", "2021-05-01", &["p", "c"]),
        ("c3", "2022-05-01", &["p", "c"]),
        ("c4", "2021-12-25", &["a", "p", "c"]),
        ("c5", "2021-12-26", &["a", "p", "c"]),
    ];
    let ages = relationships::Ages {
        apart: BTreeSet::from(["c".to_string()]),
        ..Default::default()
    };
    let (index, mut p) = library(rows);
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    let roles = |id: &str| {
        p.iter()
            .find(|x| x.subjects.contains(&person(id)))
            .map(leading)
            .unwrap_or_default()
    };
    assert!(!roles("p").contains(&Predicate::PartnerOf));
    assert!(
        !roles("c").contains(&Predicate::ParentOf),
        "{:?}",
        roles("c")
    );
}

#[test]
fn a_partner_used_for_family_guesses_is_one_the_dossier_names_partner() {
    // The partner pattern without a shared life (no home days, no trips)
    // does not replace a pair-photo "friends" reading, so the dossier says
    // friend: that person is no partner for an in-law guess either.
    let rows: &[(&str, &str, &[&str])] = &[
        ("p1", "2020-02-01", &["a", "p"]),
        ("p2", "2020-08-01", &["a", "p"]),
        ("p3", "2021-02-01", &["a", "p"]),
        ("p4", "2021-08-01", &["a", "p"]),
        ("p5", "2022-02-01", &["a", "p"]),
        ("m1", "2020-05-01", &["p", "m"]),
        ("m2", "2021-05-01", &["p", "m"]),
        ("m3", "2022-05-01", &["p", "m"]),
        ("m4", "2021-12-24", &["a", "p", "m"]),
        ("m5", "2022-12-24", &["a", "p", "m"]),
    ];
    let older = relationships::Ages {
        apart: BTreeSet::from(["m".to_string()]),
        older: BTreeSet::from(["m".to_string()]),
        similar: BTreeSet::from(["p".to_string()]),
        ..Default::default()
    };
    let (index, mut p) = library(rows);
    relationships::guess_from_pair_scenes(
        &index,
        &mut p,
        &verdicts(&[("p", Predicate::FriendOf, false)]),
    )
    .unwrap();
    relationships::guess_from_library(&index, &mut p, &older).unwrap();
    assert_eq!(role_of(&p, "p").0, BTreeSet::from([Predicate::FriendOf]));
    let (role, detail) = role_of(&p, "m");
    assert!(!detail.contains("partner's parent"), "{role:?} {detail}");
}

/// Photos of the owner and "b" in 2019, 2020 and 2021, with "b" read as of
/// similar age.
fn three_years_together() -> (EvidenceIndex, Vec<Prediction>, relationships::Ages) {
    let (mut index, p) = guess_fixture(None, &["s1", "s2", "s3", "s4", "s5"]);
    dated(
        &mut index,
        &[
            ("s1", "2019-03-01"),
            ("s2", "2019-09-01"),
            ("s3", "2020-03-01"),
            ("s4", "2021-03-01"),
            ("s5", "2021-09-01"),
        ],
    );
    let ages = relationships::Ages {
        similar: BTreeSet::from(["b".to_string()]),
        ..Default::default()
    };
    (index, p, ages)
}

#[test]
fn only_the_owners_adult_years_count_for_a_partner_guess() {
    // Born 2002: 17 in the first year together, adult in the next two. The
    // early photo does not rule out the partner.
    let (index, mut p, ages) = three_years_together();
    born(&mut p, 2002);
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::PartnerOf]));
    // Born 2003: adult in one of the years only, too few for the pattern.
    let (index, mut p, ages) = three_years_together();
    born(&mut p, 2003);
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    assert!(!leading(&p[0]).contains(&Predicate::PartnerOf));
}

#[test]
fn a_couple_first_photographed_as_teenagers_keeps_its_adult_years() {
    // Without birth dates: read as teenagers in many photos of the first
    // year, as adults in each later year. Most readings overall are teen,
    // but each later year has enough readings of its own to count as adult.
    let teen_first = |later: &[(i32, usize)]| {
        let mut stages = vec![(2019, 2); 6];
        stages.extend_from_slice(later);
        stages
    };
    let (index, mut p, mut ages) = three_years_together();
    ages.owner_stages = teen_first(&[(2020, 3), (2020, 3), (2021, 3), (2021, 4)]);
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::PartnerOf]));
    // A year with a single reading takes the median of all the shared
    // years' readings (teen here), leaving one adult year: too few.
    let (index, mut p, mut ages) = three_years_together();
    ages.owner_stages = teen_first(&[(2020, 3), (2020, 3), (2021, 3)]);
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    assert!(!leading(&p[0]).contains(&Predicate::PartnerOf));
}

#[test]
fn no_partner_lead_survives_when_either_person_was_a_minor() {
    let pair = verdicts(&[("b", Predicate::PartnerOf, false)]);
    let partner = BTreeSet::from([Predicate::PartnerOf]);
    // A pair-photo partner reading leads until the library pass gates it.
    let gated = |p: &mut Vec<Prediction>, index: &EvidenceIndex, ages: &relationships::Ages| {
        relationships::guess_from_pair_scenes(index, p, &pair).unwrap();
        assert_eq!(leading(&p[0]), partner);
        relationships::guess_from_library(index, p, ages).unwrap();
        leading(&p[0])
    };
    // An adult owner: the reading stands.
    let (index, mut p, ages) = three_years_together();
    born(&mut p, 1990);
    assert_eq!(gated(&mut p, &index, &ages), partner);
    // The owner's birth date says under 18 in every year together, though
    // the photos read both as adults.
    let (index, mut p, ages) = three_years_together();
    born(&mut p, 2008);
    assert!(!gated(&mut p, &index, &ages).contains(&Predicate::PartnerOf));
    p[0].validate(&index.evidence).unwrap();
    // The other person's birth date says so.
    let (index, mut p, ages) = three_years_together();
    born_of(&mut p, "b", 2008);
    assert!(!gated(&mut p, &index, &ages).contains(&Predicate::PartnerOf));
    // The other person reads as a minor.
    let (index, mut p, mut ages) = three_years_together();
    ages.minors.insert("b".into());
    assert!(!gated(&mut p, &index, &ages).contains(&Predicate::PartnerOf));
    // The owner reads as a minor in the photos of those years.
    let (index, mut p, mut ages) = three_years_together();
    ages.owner_stages = vec![(2019, 2), (2020, 2), (2021, 2)];
    assert!(!gated(&mut p, &index, &ages).contains(&Predicate::PartnerOf));
    // A text comparison's partner preference is gated the same way.
    let (index, mut p, ages) = three_years_together();
    for c in &mut p[0].candidates {
        c.assessment = Assessment::Plausible;
        c.assessment_method = "hypothesis-comparison-v8".into();
        c.model_preference = Some(c.predicate == Predicate::PartnerOf);
    }
    relationships::rank(&mut p[0], &index.evidence).unwrap();
    assert_eq!(leading(&p[0]), partner);
    born(&mut p, 2008);
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    assert!(!leading(&p[0]).contains(&Predicate::PartnerOf));
    // A role typed during review is kept.
    let (mut index, mut p, ages) = three_years_together();
    named(&mut index, "b", "My Wife");
    born(&mut p, 2008);
    relationships::guess_from_pair_scenes(&index, &mut p, &BTreeMap::new()).unwrap();
    relationships::guess_from_library(&index, &mut p, &ages).unwrap();
    assert_eq!(leading(&p[0]), partner);
}
