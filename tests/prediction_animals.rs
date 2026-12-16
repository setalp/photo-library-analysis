use library_atlas::{
    animals::{
        Detection, IndividualIdentity, SceneStatus, Species, SpeciesCandidate,
        household::ObservedContext,
        identity::{self, Acceptance, Appearance, EvaluationScope, Policy, SceneEvidence},
    },
    model::{Asset, Metadata},
    prediction::{
        animal_domain::{self, IdentityState},
        index::EvidenceIndex,
        *,
    },
};
use std::collections::{BTreeMap, BTreeSet};

fn set(value: &str) -> BTreeSet<String> {
    BTreeSet::from([value.into()])
}
fn subject(id: &str, kind: SubjectKind) -> SubjectRef {
    SubjectRef {
        kind,
        id: id.into(),
        generation: if kind == SubjectKind::Animal {
            "fixture-detector"
        } else {
            "fixture-generation"
        }
        .into(),
        membership_revision: None,
    }
}
fn fixture() -> (
    EvidenceIndex,
    Vec<Detection>,
    Vec<Appearance>,
    Vec<ObservedContext>,
) {
    let mut index = EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        schema_version: "dossier-evidence-index-v1".into(),
        revision: String::new(),
        entities: BTreeMap::new(),
        evidence: BTreeMap::new(),
        sources: BTreeMap::new(),
        providers: BTreeMap::new(),
    };
    index.entities.insert(
        "person".into(),
        DossierEntity {
            subject: subject("person", SubjectKind::Person),
            entity_revision: "fixture".into(),
            display_label: "Person".into(),
            aliases: vec![],
            origin: EntityOrigin::FaceCluster,
            owner: false,
            source_subject_links: BTreeSet::new(),
            thumbnail_source: None,
            distinct_days: 2,
            coverage: BTreeMap::new(),
        },
    );
    let mut detections = Vec::new();
    let mut appearances = Vec::new();
    let mut contexts = Vec::new();
    for (id, source, day) in [
        ("ANone", "source1", "2024-01-01"),
        ("ANtwo", "source2", "2024-02-01"),
    ] {
        index.sources.insert(
            source.into(),
            Asset {
                id: source.into(),
                kind: "still".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some(day.into()),
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "fictional".into(),
            },
        );
        detections.push(Detection {
            id: id.into(),
            source_id: source.into(),
            generation: "fixture-detector".into(),
            species_candidates: vec![SpeciesCandidate {
                species: Species::Dog,
                score: 0.9,
            }],
            box_normalized: [0.1, 0.2, 0.3, 0.4],
            detection_confidence: 0.9,
            scene_status: SceneStatus::Unknown,
            individual_identity: IndividualIdentity::Unavailable,
            thumbnail: String::new(),
        });
        let row = |feature| EvidenceRecord {
            id: String::new(),
            feature,
            producer_version: "fictional-source".into(),
            sources: vec![SourceRegion {
                source_id: source.into(),
                region_id: Some(id.into()),
                bbox: Some([0.1, 0.2, 0.3, 0.4]),
                utf8_span: None,
            }],
            root_sources: set(source),
            copy_units: set(source),
            episode_units: set(&format!("episode-{day}")),
            dependencies: BTreeSet::new(),
            binding: BindingReliability::SourceBound,
            transcription: TranscriptionQuality::NotApplicable,
            observed: Period::default(),
        };
        let scene = index
            .insert(row(EvidenceFeature::LiteralField {
                field: "animal_scene_status".into(),
                literal: "physical".into(),
                normalized: Some("physical".into()),
                subject: subject(id, SubjectKind::Animal),
                document_role: "typed_visual_region".into(),
            }))
            .unwrap();
        let interaction = index
            .insert(row(EvidenceFeature::Context {
                feature: ContextFeature::AnimalInteraction,
                subjects: vec![
                    subject(id, SubjectKind::Animal),
                    subject("person", SubjectKind::Person),
                ],
                polarity: Polarity::Positive,
            }))
            .unwrap();
        appearances.push(Appearance {
            observation_id: id.into(),
            source_id: source.into(),
            species: Species::Dog,
            day: Some(day.into()),
            generation: "fixture-generation".into(),
            box_normalized: [0.1, 0.2, 0.3, 0.4],
            detection_confidence: 0.9,
            scene: SceneEvidence {
                status: SceneStatus::Physical,
                evidence_ids: set(&scene),
                root_source_ids: set(source),
                mirror_or_uncertain_reflection: false,
            },
            vector: vec![1., 0.],
        });
        contexts.push(ObservedContext {
            observation_id: id.into(),
            source_id: source.into(),
            episode_id: format!("episode-{day}"),
            episode_units: set(&format!("episode-{day}")),
            day: day.into(),
            place_id: None,
            person_ids: set("person"),
            root_source_ids: set(source),
            copy_units: set(source),
            evidence_ids: set(&interaction),
        });
    }
    (index, detections, appearances, contexts)
}
fn policy(accepted: bool) -> Policy {
    let mut policy = Policy {
        generation: "fixture-generation".into(),
        dimensions: 2,
        merge_cosine: 0.99,
        uncertain_cosine: 0.8,
        duplicate_box_iou: 0.95,
        acceptance: Acceptance {
            generation: "fixture-generation".into(),
            decision_fingerprint: String::new(),
            scope: if accepted {
                EvaluationScope::HouseholdHeldOut
            } else {
                EvaluationScope::Engineering
            },
            development_manifest: "fictional-development".into(),
            acceptance_manifest: "fictional-acceptance".into(),
            development_households: set("fictional-training"),
            acceptance_households: set("fictional-heldout"),
            independent_identities: 1,
            accepted_links: 1,
            pairwise_merge_precision: 1.,
            cross_day_attachment_recall: 1.,
            constraint_violations: 0,
            background_false_links: 0,
        },
    };
    policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
    policy
}

fn snapshot(
    index: &EvidenceIndex,
    output: &animal_domain::AnimalProjection,
) -> publication::DossierSnapshot {
    let mut snapshot = publication::DossierSnapshot {
        scope: None,
        narrative: None,
        schema_version: SCHEMA_VERSION.into(),
        input_revision: index.revision.clone(),
        basis_hash: String::new(),
        entities: index.entities.values().cloned().collect(),
        predictions: output.predictions.clone(),
        evidence: index.evidence.clone(),
        sources: index.sources.clone(),
        summary: vec![],
        providers: output.providers.clone(),
        policy_versions: BTreeMap::new(),
        identity_lineage: vec![],
        maps: vec![],
        animals: output.cards.clone(),
        geography: geographic::GeographicProjection {
            schema_version: geographic::VERSION.into(),
            revision: "fixture".into(),
            sites: vec![],
            lineage: vec![],
            lookup_deferred: 0,
        },
    };
    snapshot.basis_hash = snapshot.fingerprint().unwrap();
    snapshot
}

/// A home scene on the first sighting: the household evidence that lets "pet"
/// lead over "recurring companion" for two nearby sightings.
/// Home scenes on both sighting days.
fn at_home(index: &mut EvidenceIndex) {
    home_scene(index, "source1");
    home_scene(index, "source2");
}

fn home_scene(index: &mut EvidenceIndex, source: &str) {
    let mut home = index
        .evidence
        .values()
        .find(|r| r.root_sources.contains(source))
        .unwrap()
        .clone();
    home.feature = EvidenceFeature::Context {
        feature: ContextFeature::DomesticScene,
        subjects: vec![subject("person", SubjectKind::Person)],
        polarity: Polarity::Positive,
    };
    home.id = String::new();
    index.insert(home).unwrap();
}

#[test]
fn detector_only_animals_are_typed_cards_with_unknown_scene_and_no_owner() {
    let (mut index, detections, _, _) = fixture();
    let output =
        animal_domain::project(&detections, None, &[], &[], &BTreeMap::new(), &mut index).unwrap();
    assert_eq!(output.cards.len(), 2);
    assert!(output.predictions.is_empty());
    for card in &output.cards {
        assert_eq!(card.identity_state, IdentityState::DetectionOnly);
        assert_eq!(card.occurrences[0].scene_status, SceneStatus::Unknown);
        let entity = &index.entities[&card.subject.id];
        assert!(!entity.owner);
        assert_eq!(entity.origin, EntityOrigin::AnimalObservation);
    }
    // The animal entity and native detection may share their public ID, but
    // cannot share a dependency-graph node. Validate the actual publication graph.
    let snapshot = snapshot(&index, &output);
    snapshot.validate().unwrap();
    let bytes = serde_json::to_vec(&snapshot).unwrap();
    serde_json::from_slice::<publication::DossierSnapshot>(&bytes)
        .unwrap()
        .validate()
        .unwrap();
}

#[test]
fn provisional_groups_support_weak_household_suggestions_without_quality_claims() {
    let (mut index, detections, appearances, contexts) = fixture();
    at_home(&mut index);
    let membership = identity::group(&appearances, &policy(false), None).unwrap();
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    assert_eq!(output.cards.len(), 1);
    assert_eq!(output.cards[0].identity_state, IdentityState::Experimental);
    assert_eq!(output.predictions.len(), 1);
    let prediction = &output.predictions[0];
    assert_eq!(prediction.wording, "Possible household pet");
    assert!(
        prediction
            .candidates
            .iter()
            .all(|c| c.binding == BindingReliability::ProposedMultisignal && c.evidence_tier <= 2)
    );
    assert!(
        prediction
            .candidates
            .iter()
            .any(|c| c.predicate == Predicate::HouseholdAnimal && c.leading)
    );
    assert!(prediction.candidates.iter().any(
        |c| matches!(&c.value,CandidateValue::Association{status} if status=="pet_sitting")
            && !c.leading
    ));
    prediction.validate(&index.evidence).unwrap();
    assert!(matches!(
        output.providers["animal_identity"],
        ProviderState::Partial { .. }
    ));
    assert_eq!(
        output.cards[0].empirical_validation.state,
        CoverageState::Unavailable
    );
}

#[test]
fn accepted_physical_associations_retain_shared_roots_and_competing_ownership_alternatives() {
    let (mut index, detections, appearances, contexts) = fixture();
    at_home(&mut index);
    let membership = identity::group(&appearances, &policy(true), None).unwrap();
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    assert_eq!(output.cards[0].identity_state, IdentityState::Accepted);
    assert_eq!(output.predictions.len(), 1);
    let p = &output.predictions[0];
    p.validate(&index.evidence).unwrap();
    assert_eq!(p.candidates.iter().filter(|c| c.leading).count(), 2);
    assert!(p.candidates.iter().any(
        |c| matches!(&c.value,CandidateValue::Association{status} if status=="pet_sitting")
            && !c.leading
    ));
    assert!(p.candidates.iter().all(|c| c.net_independent_support == 2));
    assert_eq!(p.source_examples.len(), 2);
    assert_eq!(output.cards[0].associated_people, set("person"));
}

#[test]
fn predicted_scene_proof_and_misattributed_interactions_cannot_supply_household_evidence() {
    let (mut index, detections, appearances, mut contexts) = fixture();
    let membership = identity::group(&appearances, &policy(false), None).unwrap();
    contexts[0].person_ids = set("someone-else");
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    assert!(output.predictions.is_empty());
    let (mut index, detections, appearances, contexts) = fixture();
    for id in &appearances[0].scene.evidence_ids {
        index
            .evidence
            .get_mut(id)
            .unwrap()
            .dependencies
            .insert(Dependency {
                id: "inferred-home".into(),
                revision: "old".into(),
                kind: DependencyKind::Predicted,
            });
    }
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    assert!(output.predictions.is_empty());
    assert_eq!(output.cards.len(), 2);
    let physical = output
        .cards
        .iter()
        .find(|card| card.subject.id == membership.groups[0].id)
        .expect("an unsupported sighting does not remove the surviving named identity");
    assert_eq!(physical.occurrences.len(), 1);
    assert_eq!(physical.occurrences[0].scene_status, SceneStatus::Physical);
    assert_eq!(physical.occurrences[0].source_id, appearances[1].source_id);
    assert_ne!(
        physical.subject.membership_revision.as_deref(),
        Some(membership.groups[0].membership_revision.as_str()),
    );
    assert!(
        physical
            .predecessor_revisions
            .contains(&membership.groups[0].membership_revision)
    );
    assert!(
        output
            .cards
            .iter()
            .any(|c| c.occurrences[0].scene_status == SceneStatus::Unknown)
    );
}

#[test]
fn duplicate_copy_family_and_invented_context_dates_cannot_create_recurrence() {
    let (mut index, detections, appearances, contexts) = fixture();
    for evidence in index.evidence.values_mut() {
        evidence.copy_units = set("one-copy-family");
    }
    let membership = identity::group(&appearances, &policy(false), None).unwrap();
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    assert!(output.predictions.is_empty());
    assert!(
        index
            .evidence
            .values()
            .filter(|e| e.producer_version == animal_domain::VERSION)
            .all(|e| e.copy_units == set("one-copy-family"))
    );
    let (mut index, detections, appearances, mut contexts) = fixture();
    contexts[0].day = "2023-01-01".into();
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    assert!(output.predictions.is_empty());
}

#[test]
fn observed_wrapper_cannot_launder_a_predicted_scene_dependency() {
    let (mut index, detections, mut appearances, contexts) = fixture();
    let old = appearances[0].scene.evidence_ids.first().unwrap().clone();
    let mut intermediate = index.evidence[&old].clone();
    intermediate.dependencies.insert(Dependency {
        id: "inferred-home".into(),
        revision: "old".into(),
        kind: DependencyKind::Predicted,
    });
    let parent = index.insert(intermediate).unwrap();
    let mut wrapper = index.evidence[&old].clone();
    wrapper.dependencies.insert(Dependency {
        id: parent.clone(),
        revision: parent,
        kind: DependencyKind::Observed,
    });
    appearances[0].scene.evidence_ids = set(&index.insert(wrapper).unwrap());
    let membership = identity::group(&appearances, &policy(false), None).unwrap();
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    assert!(output.predictions.is_empty());
    assert!(
        output
            .cards
            .iter()
            .flat_map(|c| &c.occurrences)
            .any(|o| { o.observation_id == "ANone" && o.scene_status == SceneStatus::Unknown })
    );
}

#[test]
fn provisional_pet_suggestion_respects_explicit_negative_evidence_and_user_edits() {
    let (mut index, detections, appearances, contexts) = fixture();
    at_home(&mut index);
    let membership = identity::group(&appearances, &policy(false), None).unwrap();
    let group = &membership.groups[0];
    let animal = SubjectRef {
        kind: SubjectKind::Animal,
        id: group.id.clone(),
        generation: group.generation.clone(),
        membership_revision: Some(group.membership_revision.clone()),
    };
    let mut negative = index
        .evidence
        .values()
        .find(|r| r.root_sources.contains("source1"))
        .unwrap()
        .clone();
    let mut separate = index.sources["source1"].clone();
    separate.id = "separate-negative-source".into();
    separate.capture_day = Some("2024-01-15".into());
    index.sources.insert(separate.id.clone(), separate);
    negative.root_sources = set("separate-negative-source");
    negative.copy_units = set("separate-negative-copy");
    negative.episode_units = set("separate-negative-episode");
    negative.sources = vec![SourceRegion {
        source_id: "separate-negative-source".into(),
        region_id: None,
        bbox: None,
        utf8_span: None,
    }];
    negative.feature = EvidenceFeature::Statement {
        predicate: Predicate::HouseholdAnimal,
        subject: animal,
        object: Some(subject("person", SubjectKind::Person)),
        polarity: Polarity::Negative,
        literal: "Fictional explicit statement: this is not my pet".into(),
        speaker: None,
    };
    let negative_id = index.insert(negative).unwrap();
    let mut output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    let prediction = &mut output.predictions[0];
    let pet = prediction
        .candidates
        .iter()
        .find(|c| c.predicate == Predicate::HouseholdAnimal)
        .unwrap();
    assert!(pet.opposition.contains(&negative_id));
    assert!(!pet.leading);
    assert_eq!(prediction.wording, "Recurring animal companion");
    prediction.derivation.dependencies.insert(Dependency {
        id: "correction".into(),
        revision: "revision".into(),
        kind: DependencyKind::UserCorrection,
    });
    prediction.wording = "User supplied label".into();
    animal_domain::refresh_wording(&index, &mut output.predictions).unwrap();
    assert_eq!(output.predictions[0].wording, "User supplied label");
    index
        .sources
        .get_mut("separate-negative-source")
        .unwrap()
        .capture_day = Some("2025-01-01".into());
    index.entities.get_mut("person").unwrap().owner = true;
    let later_negative = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    assert_eq!(later_negative.predictions[0].wording, "Possibly your pet");
    let pet = later_negative.predictions[0]
        .candidates
        .iter()
        .find(|c| c.predicate == Predicate::HouseholdAnimal)
        .unwrap();
    assert!(!pet.opposition.contains(&negative_id));
}

#[test]
fn repeated_place_presence_is_visible_without_becoming_pet_ownership() {
    let (mut index, detections, appearances, mut contexts) = fixture();
    let mut place = index.entities["person"].clone();
    place.subject = subject("park", SubjectKind::Place);
    place.display_label = "Park".into();
    index.entities.insert("park".into(), place);
    for context in &mut contexts {
        let mut proof = index.evidence[context.evidence_ids.first().unwrap()].clone();
        if let EvidenceFeature::Context { subjects, .. } = &mut proof.feature {
            subjects.retain(|s| s.kind == SubjectKind::Animal);
            subjects.push(subject("park", SubjectKind::Place));
        }
        // Match the real geographic producer: the animal context cites a
        // geographic observation, which in turn cites its source asset.
        let mut geographic = proof.clone();
        geographic.feature = EvidenceFeature::Context {
            feature: ContextFeature::GeographicRecurrence,
            subjects: vec![subject("park", SubjectKind::Place)],
            polarity: Polarity::Positive,
        };
        geographic.dependencies.insert(Dependency {
            id: context.source_id.clone(),
            revision: "source-metadata-revision".into(),
            kind: DependencyKind::Observed,
        });
        let geographic_id = index.insert(geographic).unwrap();
        proof.dependencies.insert(Dependency {
            id: geographic_id.clone(),
            revision: geographic_id,
            kind: DependencyKind::Observed,
        });
        context.evidence_ids = set(&index.insert(proof).unwrap());
        context.person_ids.clear();
        context.place_id = Some("park".into());
    }
    let membership = identity::group(&appearances, &policy(false), None).unwrap();
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    assert_eq!(output.predictions.len(), 1);
    assert_eq!(output.predictions[0].wording, "Seen repeatedly at Park");
    assert!(!output.predictions[0].detail.contains("a household pet"));
    assert!(
        output.predictions[0]
            .candidates
            .iter()
            .all(|c| c.predicate != Predicate::HouseholdAnimal)
    );
    assert_eq!(output.cards[0].associated_places, set("park"));
}

#[test]
fn animal_context_source_leaves_reject_unknown_estimated_wrong_kind_and_cycles() {
    for scenario in [
        "unknown",
        "unrelated_source",
        "estimated",
        "alias",
        "mixed_edge_kinds",
        "predicted",
        "cycle",
    ] {
        let (mut index, detections, appearances, mut contexts) = fixture();
        for context in &mut contexts {
            let mut proof = index.evidence[context.evidence_ids.first().unwrap()].clone();
            proof.dependencies.insert(Dependency {
                id: match scenario {
                    "unknown" => "missing-source".into(),
                    "unrelated_source" if context.source_id == "source1" => "source2".into(),
                    "unrelated_source" => "source1".into(),
                    _ => context.source_id.clone(),
                },
                revision: "fixture".into(),
                kind: match scenario {
                    "alias" => DependencyKind::Alias,
                    "predicted" => DependencyKind::Predicted,
                    _ => DependencyKind::Observed,
                },
            });
            if scenario == "estimated" {
                proof.binding = BindingReliability::ProposedMultisignal;
            }
            if scenario == "mixed_edge_kinds" {
                proof.dependencies.insert(Dependency {
                    id: context.source_id.clone(),
                    revision: "fixture".into(),
                    kind: DependencyKind::Entity,
                });
            }
            let id = index.insert(proof).unwrap();
            if scenario == "cycle" {
                index
                    .evidence
                    .get_mut(&id)
                    .unwrap()
                    .dependencies
                    .insert(Dependency {
                        id: id.clone(),
                        revision: id.clone(),
                        kind: DependencyKind::Observed,
                    });
            }
            context.evidence_ids = set(&id);
        }
        let membership = identity::group(&appearances, &policy(false), None).unwrap();
        let output = animal_domain::project(
            &detections,
            Some(&membership),
            &appearances,
            &contexts,
            &BTreeMap::new(),
            &mut index,
        )
        .unwrap();
        assert!(output.predictions.is_empty(), "accepted {scenario}");
        assert!(
            output.cards[0].associated_people.is_empty(),
            "accepted {scenario}"
        );
    }
}

fn display_feedback(
    store: &library_atlas::store::Store,
    members: BTreeSet<String>,
    generation: Option<&str>,
    explicit: bool,
) {
    store.write(|tx| tx.set("animal-review-state-1", &serde_json::json!({
        "version":"animal-review-1","generation":generation,"observations":members,"ceiling_seconds":90,
        "ready":true,"reason":null,"embedded":0,"sequence":1,"undo":[],
        "groups":[{"id":"ARparticipant","members":members,"label":"Companion","predecessors":[],
            "identity_assertion":if explicit {Some("animal-feedback-fixture")} else {None},"label_assertion":"animal-label-fixture"}]
    }).to_string())).unwrap();
}

#[test]
fn explicit_display_merge_keeps_unknown_and_unembedded_sightings_without_new_support() {
    let directory = tempfile::tempdir().unwrap();
    let store = library_atlas::store::Store::open(directory.path()).unwrap();
    let (mut index, mut detections, mut appearances, contexts) = fixture();
    for (id, source, day) in [
        ("ANunknown", "source3", "2024-03-01"),
        ("ANunembedded", "source4", "2024-04-01"),
    ] {
        let mut asset = index.sources["source1"].clone();
        asset.id = source.into();
        asset.capture_day = Some(day.into());
        index.sources.insert(source.into(), asset);
        let mut detection = detections[0].clone();
        detection.id = id.into();
        detection.source_id = source.into();
        detections.push(detection);
    }
    let mut unknown = appearances[0].clone();
    unknown.observation_id = "ANunknown".into();
    unknown.source_id = "source3".into();
    unknown.day = Some("2024-03-01".into());
    unknown.scene = SceneEvidence {
        status: SceneStatus::Unknown,
        evidence_ids: BTreeSet::new(),
        root_source_ids: set("source3"),
        mirror_or_uncertain_reflection: false,
    };
    appearances.push(unknown);
    display_feedback(
        &store,
        detections.iter().map(|d| d.id.clone()).collect(),
        Some("fixture-generation"),
        true,
    );
    let model = identity::group(&appearances, &policy(false), None).unwrap();
    let membership = library_atlas::animals::feedback::bridge(&store, &model).unwrap();
    let member_bytes = serde_json::to_vec(&membership).unwrap();
    let names = library_atlas::animals::feedback::labels(&store, &membership).unwrap();
    let mut output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &names,
        &mut index,
    )
    .unwrap();
    assert_eq!(output.cards.len(), 3);
    // A native-region scene can be validated without a successful embedding.
    // The folding stage consumes that state; it must never infer or alter it.
    let unembedded = output
        .cards
        .iter_mut()
        .find(|c| c.subject.id == "ANunembedded")
        .unwrap();
    unembedded.occurrences[0].scene_status = SceneStatus::Physical;
    assert_eq!(unembedded.occurrences[0].embedding_available, Some(false));
    let subject = output
        .cards
        .iter()
        .find(|c| c.subject.id == membership.groups[0].id)
        .unwrap()
        .subject
        .clone();
    let before_predictions = serde_json::to_value(&output.predictions).unwrap();
    let before_evidence = serde_json::to_value(&index.evidence).unwrap();
    let original_entities: BTreeSet<_> = index.entities.keys().cloned().collect();
    animal_domain::apply_display_feedback(&store, &mut output, &mut index).unwrap();
    assert_eq!(output.cards.len(), 1);
    let card = &output.cards[0];
    assert_eq!(card.subject, subject);
    assert_eq!(card.display_label, "Companion");
    assert_eq!(card.occurrences.len(), 4);
    assert_eq!(
        card.occurrences
            .iter()
            .filter(|o| o.participant_link)
            .count(),
        2
    );
    assert_eq!(
        card.occurrences
            .iter()
            .find(|o| o.observation_id == "ANunknown")
            .unwrap()
            .scene_status,
        SceneStatus::Unknown
    );
    let unembedded = card
        .occurrences
        .iter()
        .find(|o| o.observation_id == "ANunembedded")
        .unwrap();
    assert_eq!(unembedded.scene_status, SceneStatus::Physical);
    assert_eq!(unembedded.embedding_available, Some(false));
    assert_eq!(
        serde_json::to_value(&output.predictions).unwrap(),
        before_predictions
    );
    assert_eq!(
        serde_json::to_value(&index.evidence).unwrap(),
        before_evidence
    );
    assert_eq!(serde_json::to_vec(&membership).unwrap(), member_bytes);
    assert_eq!(
        index.entities.keys().cloned().collect::<BTreeSet<_>>(),
        original_entities
    );
    let target = &index.entities[&card.subject.id];
    for id in ["ANunknown", "ANunembedded"] {
        assert!(
            target
                .source_subject_links
                .iter()
                .any(|d| d.kind == DependencyKind::Entity && d.id == id)
        );
        assert!(index.entities.contains_key(id));
    }
    assert!(
        target
            .source_subject_links
            .iter()
            .any(|d| d.kind == DependencyKind::UserCorrection && d.id == "animal-feedback-fixture")
    );
    assert_eq!(index.entities.values().filter(|e| e.owner).count(), 0);
    let before = serde_json::to_value(&output).unwrap();
    animal_domain::apply_display_feedback(&store, &mut output, &mut index).unwrap();
    assert_eq!(serde_json::to_value(&output).unwrap(), before);
    // Old publications decode without acquiring participant links or an
    // invented embedding status.
    let mut old = serde_json::to_value(&output).unwrap();
    for card in old["cards"].as_array_mut().unwrap() {
        for occurrence in card["occurrences"].as_array_mut().unwrap() {
            occurrence
                .as_object_mut()
                .unwrap()
                .remove("participant_link");
            occurrence
                .as_object_mut()
                .unwrap()
                .remove("embedding_available");
        }
    }
    let original_old_wire = old.clone();
    let old: animal_domain::AnimalProjection = serde_json::from_value(old).unwrap();
    assert!(
        old.cards[0]
            .occurrences
            .iter()
            .all(|o| !o.participant_link && o.embedding_available.is_none())
    );
    assert_eq!(serde_json::to_value(&old).unwrap(), original_old_wire);
    assert_eq!(
        fingerprint(&old).unwrap(),
        fingerprint(&original_old_wire).unwrap()
    );
    let snapshot = snapshot(&index, &output);
    snapshot.validate().unwrap();
    // Reproduce the old snapshot basis using raw old-wire cards. Deserializing
    // defaults must not add fields to its immutable publication fingerprint.
    let old_basis = fingerprint(&(
        &snapshot.input_revision,
        snapshot
            .predictions
            .iter()
            .map(|p| (&p.id, &p.revision))
            .collect::<Vec<_>>(),
        &snapshot.entities,
        &snapshot.summary,
        &snapshot.providers,
        &snapshot.policy_versions,
        &snapshot.identity_lineage,
        &snapshot.maps,
        &original_old_wire["cards"],
        &snapshot.geography,
    ))
    .unwrap();
    let mut old_snapshot = serde_json::to_value(&snapshot).unwrap();
    old_snapshot["animals"] = original_old_wire["cards"].clone();
    old_snapshot["basis_hash"] = old_basis.into();
    let decoded: publication::DossierSnapshot =
        serde_json::from_value(old_snapshot.clone()).unwrap();
    decoded.validate().unwrap();
    assert_eq!(serde_json::to_value(&decoded).unwrap(), old_snapshot);
}

#[test]
fn display_merge_cannot_override_rejected_physical_identity_or_changed_generation() {
    for rejected in ["cannot_link", "generation"] {
        let directory = tempfile::tempdir().unwrap();
        let store = library_atlas::store::Store::open(directory.path()).unwrap();
        let (mut index, mut detections, mut appearances, _) = fixture();
        // Two distinct model groups and one unavailable embedding in the
        // participant assertion. No display fold may bypass bridge rejection.
        appearances[1].vector = vec![0., 1.];
        let mut extra = detections[0].clone();
        extra.id = "ANunembedded".into();
        extra.source_id = "source3".into();
        let mut asset = index.sources["source1"].clone();
        asset.id = "source3".into();
        index.sources.insert(asset.id.clone(), asset);
        detections.push(extra);
        let mut membership = identity::group(&appearances, &policy(false), None).unwrap();
        if rejected == "cannot_link" {
            membership
                .cannot_links
                .insert(("ANone".into(), "ANtwo".into()));
        }
        display_feedback(
            &store,
            detections.iter().map(|d| d.id.clone()).collect(),
            Some(if rejected == "generation" {
                "other-generation"
            } else {
                "fixture-generation"
            }),
            true,
        );
        let bridged = library_atlas::animals::feedback::bridge(&store, &membership).unwrap();
        assert_eq!(bridged, membership);
        let mut output = animal_domain::project(
            &detections,
            Some(&bridged),
            &appearances,
            &[],
            &BTreeMap::new(),
            &mut index,
        )
        .unwrap();
        let before = serde_json::to_value(&output).unwrap();
        animal_domain::apply_display_feedback(&store, &mut output, &mut index).unwrap();
        assert_eq!(serde_json::to_value(&output).unwrap(), before, "{rejected}");
    }
}

#[test]
fn a_merged_or_named_display_group_is_one_card_and_an_untouched_one_is_not() {
    // (merged, named): naming a group of several sightings links them as one
    // animal just as merging does; a group left alone links nothing.
    for (explicit, named) in [(false, false), (false, true), (true, true)] {
        let directory = tempfile::tempdir().unwrap();
        let store = library_atlas::store::Store::open(directory.path()).unwrap();
        let (mut index, detections, _, _) = fixture();
        display_feedback(
            &store,
            detections.iter().map(|d| d.id.clone()).collect(),
            None,
            explicit,
        );
        if !named {
            let mut state: serde_json::Value =
                serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap())
                    .unwrap();
            state["groups"][0]["label"] = serde_json::Value::Null;
            state["groups"][0]["label_assertion"] = serde_json::Value::Null;
            store
                .write(|tx| tx.set("animal-review-state-1", &state.to_string()))
                .unwrap();
        }
        let mut output =
            animal_domain::project(&detections, None, &[], &[], &BTreeMap::new(), &mut index)
                .unwrap();
        let evidence = serde_json::to_value(&index.evidence).unwrap();
        animal_domain::apply_display_feedback(&store, &mut output, &mut index).unwrap();
        assert_eq!(output.cards.len(), if explicit || named { 1 } else { 2 });
        assert!(output.predictions.is_empty());
        assert!(output.cards.iter().all(|c| {
            c.subject.membership_revision.is_none()
                && c.occurrences
                    .iter()
                    .all(|o| o.scene_status == SceneStatus::Unknown)
        }));
        assert_eq!(serde_json::to_value(&index.evidence).unwrap(), evidence);
        assert!(
            detections
                .iter()
                .all(|d| index.entities.contains_key(&d.id))
        );
    }
}

#[test]
fn provisional_memberships_cannot_override_same_frame_constraints() {
    let (mut index, detections, appearances, contexts) = fixture();
    let mut membership = identity::group(&appearances, &policy(false), None).unwrap();
    membership
        .cannot_links
        .insert(("ANone".into(), "ANtwo".into()));
    assert!(
        animal_domain::project(
            &detections,
            Some(&membership),
            &appearances,
            &contexts,
            &BTreeMap::new(),
            &mut index
        )
        .is_err()
    );
}

#[test]
fn two_visits_with_a_dog_make_a_recurring_companion_not_a_pet() {
    // The fixture's two sightings are a month apart, one of them in a living
    // room: as likely a friend's or neighbour's dog as the person's own.
    let (mut index, detections, appearances, contexts) = fixture();
    home_scene(&mut index, "source1");
    let membership = identity::group(&appearances, &policy(true), None).unwrap();
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut index,
    )
    .unwrap();
    let prediction = &output.predictions[0];
    assert_eq!(prediction.wording, "Recurring animal companion");
    assert!(
        prediction
            .candidates
            .iter()
            .all(|c| !(c.predicate == Predicate::HouseholdAnimal && c.leading))
    );
    prediction.validate(&index.evidence).unwrap();
}
