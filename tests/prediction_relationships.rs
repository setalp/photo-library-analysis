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
        settled_holders: Default::default(),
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
        c.assessment_method = "hypothesis-comparison-v7".into();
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
    relationships::guess_from_library(&index, &mut p, &BTreeSet::new()).unwrap();
    let lead: Vec<_> = p[0].candidates.iter().filter(|c| c.leading).collect();
    assert_eq!(lead.len(), 1);
    assert_eq!(lead[0].predicate, Predicate::ParentOf);
    // The named person is the parent of the owner, not the reverse.
    assert_eq!(lead[0].subject, person("b"));
    assert_eq!(lead[0].assessment_method, relationships::LIBRARY_PRIOR);
    assert_eq!(p[0].wording, "Possible parent");
    assert!(p[0].detail.contains("rough guess"));
    p[0].validate(&index.evidence).unwrap();
}

#[test]
fn without_a_name_cue_library_counts_give_a_default_guess_and_a_model_choice_wins() {
    let (index, mut p) = guess_fixture(None, &["s1", "s2"]);
    relationships::guess_from_library(&index, &mut p, &BTreeSet::new()).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::FriendOf]));
    assert_eq!(p[0].wording, "Possible friend");
    // A role the current comparison preferred is never replaced by the rule.
    let (index, mut p) = guess_fixture(Some("Mom"), &["s1", "s2"]);
    for c in &mut p[0].candidates {
        c.assessment = Assessment::Plausible;
        c.assessment_method = "hypothesis-comparison-v7".into();
        c.model_preference = Some(c.predicate == Predicate::SiblingOf);
    }
    relationships::rank(&mut p[0], &index.evidence).unwrap();
    relationships::guess_from_library(&index, &mut p, &BTreeSet::new()).unwrap();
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
        "Nana Patel",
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
    relationships::guess_from_library(&index, &mut p, &BTreeSet::new()).unwrap();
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
    relationships::guess_from_library(&index, &mut p, &BTreeSet::new()).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::PartnerOf]));
    // The same counts for a young child: family, not partner.
    let (mut index, mut p) = guess_fixture(None, &photos);
    dated(&mut index, &days);
    let apart = BTreeSet::from(["b".to_string()]);
    relationships::guess_from_library(&index, &mut p, &apart).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::RelativeOf]));
}

#[test]
fn one_day_together_gives_no_guess_and_a_shared_family_name_suggests_family() {
    let (mut index, mut p) = guess_fixture(None, &["s1", "s2"]);
    dated(&mut index, &[("s1", "2020-05-01"), ("s2", "2020-05-01")]);
    let before = leading(&p[0]);
    relationships::guess_from_library(&index, &mut p, &BTreeSet::new()).unwrap();
    assert_eq!(leading(&p[0]), before);
    let (mut index, mut p) = guess_fixture(Some("Ravi Rao"), &["s1", "s2"]);
    named(&mut index, "a", "Asha Rao");
    relationships::guess_from_library(&index, &mut p, &BTreeSet::new()).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::RelativeOf]));
    // A kinship word typed in review still decides after one day together.
    let (mut index, mut p) = guess_fixture(Some("Mom"), &["s1", "s2"]);
    dated(&mut index, &[("s1", "2020-05-01"), ("s2", "2020-05-01")]);
    relationships::guess_from_library(&index, &mut p, &BTreeSet::new()).unwrap();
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
    relationships::guess_from_library(&index, &mut p, &BTreeSet::new()).unwrap();
    assert_eq!(leading(&p[0]), BTreeSet::from([Predicate::ColleagueOf]));
}
