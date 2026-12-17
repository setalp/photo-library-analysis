mod support;
use library_atlas::{
    model::{Asset, FORMAT, Inventory, Metadata},
    prediction::{enrichment, index, jobs, policy::EffortPolicy, publication, scope},
    scouting,
    store::Store,
};
use serde_json::json;
use std::collections::BTreeSet;

fn fixture() -> (tempfile::TempDir, Store, Vec<String>) {
    fixture_with_policy(false)
}

fn fixture_with_policy(completion_first: bool) -> (tempfile::TempDir, Store, Vec<String>) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    if completion_first {
        library_atlas::execution::initialize(&store, None).unwrap();
    }
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "scope-fixture".into(),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: (0..2)
            .map(|n| {
                let mut metadata = Metadata::default();
                metadata.add("description", "fixture", json!("Fictional source text"));
                Asset {
                    id: format!("source-{n}"),
                    kind: "still".into(),
                    copies: vec![],
                    metadata,
                    capture_day: Some(format!("2024-0{}-01", n + 1)),
                    capture_utc: None,
                    date_conflict: false,
                    gps: Some([10. + n as f64, 20.]),
                    gps_conflict: false,
                    origin: "camera".into(),
                }
            })
            .collect(),
    };
    store.write(|tx| {
        tx.execute("INSERT INTO snapshots(id,body) VALUES(?,?)", rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?])?;
        tx.set("inventory", &inventory.snapshot)?;
        tx.set("scout_version", "scope-fixture")?;
        for (n, asset) in inventory.assets.iter().enumerate() {
            let vectors = if n == 0 { vec![vec![1.,0.,0.],vec![0.,1.,0.],vec![0.,0.,1.]] } else { vec![vec![0.,1.,0.],vec![0.,0.,1.]] };
            let faces: Vec<_> = vectors.into_iter().enumerate().map(|(i, embedding)| json!({"box":[0.1+i as f64*0.25,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":embedding,"thumbnail":""})).collect();
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','scope-fixture','done',?,1)", rusqlite::params![format!("faces-{n}"),asset.id,json!({"faces":faces}).to_string()])?;
            let observed=json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"people","detail":"People standing together","face_id":null}],"documentary":[],"uncertainties":[]},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fictional engineering fixture","native_fields":[]});
            tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','scope-fixture','done',1,'{}',?)",rusqlite::params![format!("observe-{n}"),asset.id,observed.to_string()])?;
        }
        jobs::freeze(tx, EffortPolicy::freeze(10, BTreeSet::from(["source-0".into(), "source-1".into()])))?;
        Ok(())
    }).unwrap();
    scouting::freeze_identity_base(&store).unwrap();
    let people = scouting::people(&store).unwrap();
    let ids = (0..3)
        .map(|i| {
            people
                .iter()
                .find(|p| {
                    p.faces
                        .iter()
                        .any(|f| f.asset == "source-0" && f.index == i)
                })
                .unwrap()
                .id
                .clone()
        })
        .collect();
    (root, store, ids)
}
fn owner(store: &Store, id: &str) {
    scouting::feedback(store, "owner", json!({"person":id})).unwrap();
}
fn name(store: &Store, id: &str, label: &str) {
    scouting::feedback(store, "name", json!({"person":id,"label":label})).unwrap();
}

#[test]
fn unlocated_readings_stay_searchable_without_asserting_an_uncorroborated_id() {
    use library_atlas::prediction::{EvidenceFeature, TranscriptionQuality, domains};
    let (_root, store, _) = fixture_with_policy(true);
    let body = scouting::checked_native(
        &store,
        json!({"ocr":[
            {"text":"Name: Alex Morgan","box":[0.1,0.1,0.4,0.1],"confidence":1.0},
            {"text":"Passport number: X1234567","box":[0.08,0.23,0.73,0.85],"confidence":1.0},
            {"text":"Date of birth: 1990-04-12","box":[0.42,0.9424,0.08,0.0736],"confidence":0.5},
            {"text":"Job title: Fictional Position","box":null,"confidence":0.6}
        ]}),
        "ocr",
    )
    .unwrap();
    store.write(|tx| {
        tx.execute("INSERT INTO observations VALUES('ocr','source-0','ocr','scope-fixture','done',?,NULL,1)",[body.to_string()])?;
        Ok(())
    }).unwrap();
    let mut idx = index::build(&store).unwrap();
    let mut raw = 0;
    for row in idx.evidence.values() {
        if matches!(&row.feature,EvidenceFeature::SourceText{source_kind,..} if source_kind=="ocr_text_only")
        {
            assert!(row.sources[0].bbox.is_none());
            let quality = match row.sources[0].region_id.as_deref() {
                Some("T2") => TranscriptionQuality::SupportedOcr,
                Some("T3" | "T4") => TranscriptionQuality::UncertainOcr,
                _ => panic!("unexpected region"),
            };
            assert_eq!(row.transcription, quality);
            raw += 1;
        }
    }
    assert_eq!(raw, 3);
    assert!(idx.evidence.values().any(|r| {
        matches!(&r.feature, EvidenceFeature::LiteralField {literal,..} if literal=="Fictional Position")
            && r.transcription == TranscriptionQuality::UncertainOcr
    }));
    let predictions = domains::derive(&mut idx, &[], "fixture").unwrap();
    for slot in ["date_of_birth", "identifier_value"] {
        let question = predictions
            .iter()
            .find(|p| p.semantic_slot.starts_with(slot))
            .unwrap();
        assert!(question.candidates.iter().all(|c| !c.leading));
        assert!(
            question.candidates[0]
                .support
                .iter()
                .all(|id| idx.evidence[id].transcription == TranscriptionQuality::UncertainOcr)
        );
    }
}

fn save_document(store: &Store, lines: serde_json::Value) {
    let body = scouting::checked_native(store, json!({"ocr":lines}), "ocr").unwrap();
    store.write(|tx| {
        tx.execute("INSERT INTO observations VALUES('ocr','source-0','ocr','scope-fixture','done',?,NULL,1)",[body.to_string()])?;
        Ok(())
    }).unwrap();
}

fn printed(text: &str) -> serde_json::Value {
    json!({"text":text,"confidence":1.0,"box":[0.1,0.1,0.4,0.1]})
}

#[test]
fn both_passport_name_components_must_support_owner_attribution() {
    for position in [None, Some(0), Some(1)] {
        for confidence in [0.23, 1.0] {
            let (_root, store, ids) = fixture_with_policy(true);
            owner(&store, &ids[0]);
            name(&store, &ids[0], "Alex Morgan");
            let mut lines = json!([
                printed("Given names: Alex"),
                printed("Surname: Morgan"),
                printed("Date of birth: 1980-05-12"),
                printed("Passport number: X1234567")
            ]);
            if let Some(i) = position {
                lines[i]["box"] = json!(null);
                lines[i]["confidence"] = json!(confidence);
            }
            save_document(&store, lines);
            let (idx, doc) = publication::derive(&store).unwrap();
            for slot in ["date_of_birth", "identifier_value"] {
                let leading = doc
                    .predictions
                    .iter()
                    .filter(|p| p.semantic_slot.starts_with(slot))
                    .any(|p| p.candidates.iter().any(|c| c.leading));
                assert_eq!(
                    leading,
                    position.is_none(),
                    "{slot}, missing {position:?}, {confidence}"
                );
                if let Some(i) = position {
                    let records:Vec<_>=idx.evidence.values().filter(|row| matches!(&row.feature,
                        library_atlas::prediction::EvidenceFeature::LiteralField{field,..} if field==slot)).collect();
                    assert!(!records.is_empty());
                    for r in records {
                        assert_eq!(
                            r.transcription,
                            library_atlas::prediction::TranscriptionQuality::UncertainOcr
                        );
                        assert!(
                            r.sources
                                .iter()
                                .any(|s| s.region_id == Some(format!("T{}", i + 1)))
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn independent_clear_passport_corroborates_an_unlocated_name_component() {
    let (_root, store, ids) = fixture_with_policy(true);
    owner(&store, &ids[0]);
    name(&store, &ids[0], "Alex Morgan");
    let mut lines = json!([
        printed("Given names: Alex"),
        printed("Surname: Morgan"),
        printed("Date of birth: 1980-05-12"),
        printed("Passport number: X1234567")
    ]);
    let clear = scouting::checked_native(&store, json!({"ocr":lines}), "ocr").unwrap();
    lines[0]["box"] = json!(null);
    save_document(&store, lines);
    store.write(|tx| {
        tx.execute("INSERT INTO observations VALUES('ocr2','source-1','ocr','scope-fixture','done',?,NULL,1)",[clear.to_string()])?;
        Ok(())
    }).unwrap();
    let (_, doc) = publication::derive(&store).unwrap();
    for slot in ["date_of_birth", "identifier_value"] {
        assert!(
            doc.predictions.iter().any(
                |p| p.semantic_slot.starts_with(slot) && p.candidates.iter().any(|c| c.leading)
            ),
            "{slot}"
        );
    }
}

#[test]
fn mixed_holder_labels_cannot_assign_a_shared_date_to_the_owner() {
    for second in [
        "Full name: Riley Park",
        "Name - Riley Park",
        "姓名：Riley Park",
        "नामः Riley Park",
    ] {
        let (_root, store, ids) = fixture_with_policy(true);
        owner(&store, &ids[0]);
        name(&store, &ids[0], "Alex Morgan");
        save_document(
            &store,
            json!([
                printed("Name: Alex Morgan"),
                printed(second),
                printed("Date of birth: 1980-05-12")
            ]),
        );
        let (_, doc) = publication::derive(&store).unwrap();
        assert!(
            !doc.predictions
                .iter()
                .any(|p| p.semantic_slot == "date_of_birth"),
            "{second}"
        );
    }
}

#[test]
fn weak_conflicting_date_is_reviewable_without_hiding_reliable_owner_fields() {
    let (_root, store, ids) = fixture_with_policy(true);
    owner(&store, &ids[0]);
    name(&store, &ids[0], "Alex Morgan");
    save_document(
        &store,
        json!([
            printed("Name: Alex Morgan"),printed("Date of birth: 1980-05-12"),
            printed("Passport number: X1234567"),
            {"text":"Date of birth: 1988-05-12","confidence":0.15},
            {"text":"Unrelated text","confidence":1.0}
        ]),
    );
    publication::export(&store).unwrap();
    let saved = publication::load(&store, None).unwrap();
    let predictions = &saved.dossier.predictions;
    let dob = predictions
        .iter()
        .find(|p| p.semantic_slot == "date_of_birth")
        .unwrap();
    assert!(dob.wording.contains("1980-05-12"));
    assert_eq!(dob.candidates.len(), 2);
    assert_eq!(dob.candidates.iter().filter(|c| c.leading).count(), 1);
    let id = predictions
        .iter()
        .find(|p| p.semantic_slot.starts_with("identifier_value"))
        .unwrap();
    assert!(id.candidates.iter().any(|c| c.leading));
    for (p, expected) in [(dob, vec!["Date of birth: 1988-05-12"]), (id, vec![])] {
        let response =
            publication::evidence(&store, &saved.manifest.publication_id, &p.id).unwrap();
        let unlocated: Vec<_> = response["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["feature"]["source_kind"] == "ocr_text_only")
            .map(|r| r["feature"]["literal"].as_str().unwrap())
            .collect();
        assert_eq!(unlocated, expected);
    }
}

#[test]
fn unicode_name_retrieval_selects_source_text_without_asserting_presence_or_identity() {
    use library_atlas::prediction::EvidenceFeature;
    for (label, literal, expected) in [
        ("李明", "李明的母亲是王芳。", true),
        ("李明", "李萌的母亲是王芳。", false),
        ("山田太郎", "山田太郎さんへの手紙です。", true),
        ("김민수", "김민수의 편지입니다.", true),
        ("Ann", "Joanne’s receipt", false),
        ("Ann", "Annex opening", false),
        ("Ann", "Note (ANN): a fictional meeting.", true),
        ("राधा", "राधा की चिट्ठी", true),
        ("राधा", "अनुराधा की चिट्ठी", false),
        ("Zoë", "For ‘Zoë’, a fictional note.", true),
    ] {
        let (_root, store, ids) = fixture();
        owner(&store, &ids[0]);
        name(&store, &ids[0], label);
        let mut index = index::build(&store).unwrap();
        index.evidence.retain(|_, row| {
            !(row.root_sources.contains("source-1")
                && matches!(row.feature, EvidenceFeature::SourceText { .. }))
        });
        index
            .insert(scoped_row(
                "source-1",
                EvidenceFeature::SourceText {
                    literal: literal.into(),
                    source_kind: "caption".into(),
                },
            ))
            .unwrap();
        let original_entities: BTreeSet<_> = index.entities.keys().cloned().collect();
        let before = store.revision_token().unwrap();
        scope::configure(&store, &mut index, &[]).unwrap();
        assert_eq!(
            scope::allows_source(&index, "source-1"),
            expected,
            "{label}: {literal}"
        );
        assert!(
            !scope::owner_source(&index, "source-1"),
            "A textual name is not physical presence"
        );
        assert_eq!(
            index.entities.keys().cloned().collect::<BTreeSet<_>>(),
            original_entities,
            "Retrieval cannot invent or merge identities"
        );
        assert_eq!(
            enrichment::packets(&index)
                .iter()
                .any(|p| p.source_id == "source-1"),
            expected
        );
        assert_eq!(
            store.revision_token().unwrap(),
            before,
            "Source retrieval is read-only"
        );
    }
}

#[test]
fn unnamed_owner_and_only_named_connections_form_one_dossier() {
    let (_root, store, ids) = fixture();
    owner(&store, &ids[0]);
    name(&store, &ids[1], "Ada Fixture");
    let (_, saved) = publication::derive(&store).unwrap();
    assert_eq!(
        saved.scope.as_ref().unwrap().owner.as_ref().unwrap().id,
        ids[0]
    );
    assert_eq!(
        saved
            .entities
            .iter()
            .find(|e| e.owner)
            .unwrap()
            .display_label,
        "You"
    );
    let relationships: Vec<_> = saved
        .predictions
        .iter()
        .filter(|p| p.domain == "relationships")
        .collect();
    assert_eq!(relationships.len(), 1);
    assert_eq!(
        relationships[0]
            .subjects
            .iter()
            .map(|s| s.id.clone())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([ids[0].clone(), ids[1].clone()])
    );
    assert!(
        saved
            .predictions
            .iter()
            .all(|p| p.subjects.iter().any(|s| s.id == ids[0]))
    );
    assert!(!saved.entities.iter().any(|e| e.subject.id == ids[2]));
    assert!(
        saved
            .geography
            .sites
            .iter()
            .all(|s| s.source_ids.contains("source-0"))
    );
    publication::export(&store).unwrap();
    let published = publication::load(&store, None).unwrap();
    assert!(published.reader.starts_with("# Dossier for You"));
    assert!(!published.reader.contains(&format!("## {}", ids[1])));
}

#[test]
fn no_owner_has_no_dossier_questions_maps_or_model_packets() {
    let (_root, store, ids) = fixture();
    name(&store, &ids[1], "Ada Fixture");
    let (index, saved) = publication::derive(&store).unwrap();
    assert_eq!(saved.scope.as_ref().unwrap().status, "owner_required");
    assert!(saved.predictions.is_empty() && saved.maps.is_empty() && saved.animals.is_empty());
    assert!(enrichment::packets(&index).is_empty());
    let before = serde_json::to_value(jobs::ledger(&store).unwrap()).unwrap();
    let status = enrichment::run(
        &store,
        std::path::Path::new("/absent-worker"),
        std::path::Path::new("/absent-model"),
        |_| {},
    )
    .unwrap();
    assert_eq!(status.completed, 0);
    assert_eq!(
        before,
        serde_json::to_value(jobs::ledger(&store).unwrap()).unwrap()
    );
}

#[test]
fn naming_eligibility_changes_revision_but_label_spelling_does_not() {
    let (_root, store, ids) = fixture();
    owner(&store, &ids[0]);
    let first = publication::derive(&store).unwrap().0;
    name(&store, &ids[1], "Ada Fixture");
    let named = publication::derive(&store).unwrap().0;
    assert_ne!(
        scope::identity_revision(&first).unwrap(),
        scope::identity_revision(&named).unwrap()
    );
    name(&store, &ids[1], "Ada Renamed");
    let renamed = publication::derive(&store).unwrap().0;
    assert_eq!(
        scope::identity_revision(&named).unwrap(),
        scope::identity_revision(&renamed).unwrap()
    );
    name(&store, &ids[1], "");
    let cleared = publication::derive(&store).unwrap().0;
    assert_eq!(
        scope::identity_revision(&first).unwrap(),
        scope::identity_revision(&cleared).unwrap()
    );
    owner(&store, &ids[1]);
    assert_ne!(
        scope::identity_revision(&cleared).unwrap(),
        scope::identity_revision(&publication::derive(&store).unwrap().0).unwrap()
    );
}

#[test]
fn changing_scope_publishes_new_output_and_replaces_the_old_report() {
    let (root, store, ids) = fixture();
    owner(&store, &ids[0]);
    name(&store, &ids[1], "Ada Fixture");
    publication::export(&store).unwrap();
    let old = publication::load(&store, None).unwrap();
    let path = root.path().join(&old.manifest.snapshot_file);
    let bytes = std::fs::read(&path).unwrap();
    name(&store, &ids[1], "");
    publication::export(&store).unwrap();
    let new = publication::load(&store, None).unwrap();
    assert_ne!(old.manifest.publication_id, new.manifest.publication_id);
    // Only the latest report is kept: the replaced one and its file are gone.
    assert!(!bytes.is_empty() && !path.exists());
    assert!(publication::load(&store, Some(&old.manifest.publication_id)).is_err());
    assert!(
        new.dossier
            .predictions
            .iter()
            .all(|p| !p.subjects.iter().any(|s| s.id == ids[1]))
    );
}

#[test]
fn legacy_index_absence_of_scope_keeps_historical_fingerprint_and_serialization() {
    let (_root, store, _) = fixture();
    let index = index::build(&store).unwrap();
    assert!(index.scope.is_none());
    let body = serde_json::to_value(&index).unwrap();
    assert!(body.get("scope").is_none());
    let decoded: index::EvidenceIndex = serde_json::from_value(body).unwrap();
    assert_eq!(
        index.analytical_revision().unwrap(),
        decoded.analytical_revision().unwrap()
    );
}

fn scoped_row(
    source: &str,
    feature: library_atlas::prediction::EvidenceFeature,
) -> library_atlas::prediction::EvidenceRecord {
    use library_atlas::prediction::*;
    EvidenceRecord {
        id: String::new(),
        feature,
        producer_version: "fictional-scope-proof".into(),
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
        transcription: TranscriptionQuality::NotApplicable,
        observed: Period::default(),
    }
}

#[test]
fn documentary_owner_address_does_not_claim_capture_gps_or_someone_elses_address() {
    use library_atlas::prediction::*;
    let (_root, store, ids) = fixture();
    owner(&store, &ids[0]);
    let mut index = index::build(&store).unwrap();
    // Raw face membership remains; remove physical-scene proof only.
    index.evidence.retain(|_, row| {
        !matches!(
            &row.feature,
            EvidenceFeature::Context {
                feature: ContextFeature::ScenePresence,
                ..
            }
        )
    });
    let owner_ref = index.entities[&ids[0]].subject.clone();
    for (subject, address) in [
        (
            index.entities[&ids[1]].subject.clone(),
            "Other person's address",
        ),
        (
            index.entities[&ids[1]].subject.clone(),
            "Owner documentary address",
        ),
        (owner_ref.clone(), "Owner documentary address"),
    ] {
        index
            .insert(scoped_row(
                "source-0",
                EvidenceFeature::LiteralField {
                    field: "documentary_address".into(),
                    literal: address.into(),
                    normalized: None,
                    subject,
                    document_role: "address".into(),
                },
            ))
            .unwrap();
    }
    index
        .insert(scoped_row(
            "source-1",
            EvidenceFeature::Statement {
                subject: owner_ref,
                predicate: Predicate::LivesAt,
                object: None,
                polarity: Polarity::Positive,
                literal: "Owner address declaration".into(),
                speaker: None,
            },
        ))
        .unwrap();
    scope::configure(&store, &mut index, &[]).unwrap();
    let scope = index.scope.as_ref().unwrap();
    assert!(
        scope.owner_source_ids.is_empty(),
        "Document and raw face membership are not physical presence"
    );
    assert_eq!(
        scope.owner_document_source_ids,
        BTreeSet::from(["source-0".into()])
    );
    assert!(scope.relevant_source_ids.contains("source-0"));
    let geography = geographic::augment(&store, &mut index).unwrap();
    assert_eq!(geography.sites.len(), 1);
    assert!(geography.sites[0].observations.is_empty());
    assert_eq!(
        geography.sites[0].source_name.as_deref(),
        Some("Owner documentary address")
    );
}

#[test]
fn owner_membership_growth_is_not_a_change_of_dossier_eligibility() {
    let (_root, store, ids) = fixture();
    owner(&store, &ids[0]);
    let mut index = index::build(&store).unwrap();
    scope::configure(&store, &mut index, &[]).unwrap();
    let before = scope::identity_revision(&index).unwrap();
    index
        .scope
        .as_mut()
        .unwrap()
        .owner
        .as_mut()
        .unwrap()
        .membership_revision = Some("new-observed-face-membership".into());
    assert_eq!(before, scope::identity_revision(&index).unwrap());
    index
        .scope
        .as_mut()
        .unwrap()
        .owner
        .as_mut()
        .unwrap()
        .generation = "different-person-generation".into();
    assert_ne!(before, scope::identity_revision(&index).unwrap());
}

fn animal_detections(store: &Store) -> Vec<library_atlas::animals::Detection> {
    use library_atlas::animals;
    store
        .write(|tx| {
            tx.set(
                "fresh_pipeline",
                // A run waiting at the review, where pets can be named and merged.
                &json!({"version":library_atlas::workflow::pipeline::RUN_VERSION,"archives":[],"percent":2.0,"native_digest":"","inference_digest":"","model_digest":"","requested_max_seconds":null,"visual_max_seconds":null,"forecast":{},"stage":"face_review","state":"awaiting_face_review","started_ms":0,"updated_ms":0,"completed":[],"outcomes":{},"error":null,"recoveries":[]}).to_string(),
            )
        })
        .unwrap();
    store.write(|tx| {
        for n in 0..2 {
            let mut animals = vec![json!({"box":[0.1,0.2,0.3,0.4],"species_candidates":[{"species":"dog","score":0.9}],"detection_confidence":0.9,"scene_status":"unknown","individual_identity":"unavailable","thumbnail":""})];
            if n == 0 { animals.push(json!({"box":[0.6,0.2,0.3,0.4],"species_candidates":[{"species":"cat","score":0.9}],"detection_confidence":0.9,"scene_status":"unknown","individual_identity":"unavailable","thumbnail":""})); }
            let body = json!({"schema_version":animals::SCHEMA,"coordinate_space":"normalized-oriented-top-left","width":100,"height":100,"detector_version":"fixture-detector","animals":animals});
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'animals','scope-fixture','done',?,1)",rusqlite::params![format!("animals-{n}"), format!("source-{n}"),body.to_string()])?;
        }
        Ok(())
    }).unwrap();
    animals::detections(store).unwrap()
}
#[test]
fn animal_name_is_stable_before_projection_and_permits_observed_owner_association() {
    use library_atlas::{
        analysis_assets,
        animals::{
            self,
            household::ObservedContext,
            identity::{self, Appearance, SceneEvidence},
        },
        prediction::*,
    };
    use std::collections::BTreeMap;
    let (_root, store, ids) = fixture();
    owner(&store, &ids[0]);
    let detections = animal_detections(&store);
    let mut index = index::build(&store).unwrap();
    let owner_ref = index.entities[&ids[0]].subject.clone();
    let mut appearances = Vec::new();
    let mut contexts = Vec::new();
    for detection in detections
        .iter()
        .filter(|d| d.species_candidates[0].species == animals::Species::Dog)
    {
        let subject = SubjectRef {
            kind: SubjectKind::Animal,
            id: detection.id.clone(),
            generation: detection.generation.clone(),
            membership_revision: None,
        };
        let source = &detection.source_id;
        let scene = index
            .insert(scoped_row(
                source,
                EvidenceFeature::LiteralField {
                    field: "animal_scene_status".into(),
                    literal: "physical".into(),
                    normalized: Some("physical".into()),
                    subject: subject.clone(),
                    document_role: "typed_visual_region".into(),
                },
            ))
            .unwrap();
        let interaction = index
            .insert(scoped_row(
                source,
                EvidenceFeature::Context {
                    feature: ContextFeature::AnimalInteraction,
                    subjects: vec![subject, owner_ref.clone()],
                    polarity: Polarity::Positive,
                },
            ))
            .unwrap();
        let day = index.sources[source].capture_day.clone().unwrap();
        appearances.push(Appearance {
            observation_id: detection.id.clone(),
            source_id: source.clone(),
            species: animals::Species::Dog,
            day: Some(day.clone()),
            generation: "fictional-embedding".into(),
            box_normalized: detection.box_normalized,
            detection_confidence: detection.detection_confidence,
            scene: SceneEvidence {
                status: animals::SceneStatus::Physical,
                evidence_ids: BTreeSet::from([scene]),
                root_source_ids: BTreeSet::from([source.clone()]),
                mirror_or_uncertain_reflection: false,
            },
            vector: vec![1., 0.],
        });
        contexts.push(ObservedContext {
            observation_id: detection.id.clone(),
            source_id: source.clone(),
            episode_id: format!("episode-{source}"),
            episode_units: BTreeSet::from([format!("episode-{source}")]),
            day,
            place_id: None,
            person_ids: BTreeSet::from([ids[0].clone()]),
            root_source_ids: BTreeSet::from([source.clone()]),
            copy_units: BTreeSet::from([source.clone()]),
            evidence_ids: BTreeSet::from([interaction]),
        });
    }
    let mut policy =
        analysis_assets::provisional_policy(analysis_assets::SUPPORTED_ANIMAL_GENERATION, 2)
            .unwrap();
    policy.generation = "fictional-embedding".into();
    policy.acceptance.generation = policy.generation.clone();
    policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
    let membership = identity::group(&appearances, &policy, None).unwrap();
    assert_eq!(membership.groups.len(), 1);
    identity::persist(&store, &membership).unwrap();
    let group = &membership.groups[0];
    let animal_ref = SubjectRef {
        kind: SubjectKind::Animal,
        id: group.id.clone(),
        generation: group.generation.clone(),
        membership_revision: Some(group.membership_revision.clone()),
    };
    // Production early selection precedes animal proof projection. Preserve the
    // later physical proofs while configuring against the base evidence only.
    let animal_proofs: Vec<_> = index
        .evidence
        .values()
        .filter(|row| match &row.feature {
            EvidenceFeature::Context {
                feature: ContextFeature::AnimalInteraction,
                ..
            } => true,
            EvidenceFeature::LiteralField { field, .. } => field == "animal_scene_status",
            _ => false,
        })
        .cloned()
        .collect();
    for row in &animal_proofs {
        index.evidence.remove(&row.id);
    }
    scope::configure(&store, &mut index, &[]).unwrap();
    assert!(
        scope::named_animal_observation_ids(&store, &index)
            .unwrap()
            .is_empty()
    );
    assert!(!scope::allows_source(&index, "source-1"));
    identity::set_name(&store, &group.id, "Fictional pet").unwrap();
    scope::configure(&store, &mut index, &[]).unwrap();
    let early = index.scope.clone();
    let early_revision = scope::identity_revision(&index).unwrap();
    assert!(scope::eligible(&index, &animal_ref));
    assert_eq!(
        scope::named_animal_observation_ids(&store, &index).unwrap(),
        group.members
    );
    assert!(scope::allows_source(&index, "source-1"));
    for row in animal_proofs {
        index.evidence.insert(row.id.clone(), row);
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
    assert_eq!(
        output.predictions.len(),
        1,
        "Naming enables scope only; two physical interactions supply the association"
    );
    assert!(output.predictions[0].subjects.contains(&owner_ref));
    scope::configure(&store, &mut index, &output.cards).unwrap();
    assert_eq!(early_revision, scope::identity_revision(&index).unwrap());
    assert_eq!(early, index.scope);
    assert_eq!(
        scope::named_animal_observation_ids(&store, &index).unwrap(),
        group.members
    );
    assert!(
        index
            .scope
            .as_ref()
            .unwrap()
            .relevant_source_ids
            .is_superset(&BTreeSet::from(["source-0".into(), "source-1".into()]))
    );

    animals::feedback::prepare(
        &store,
        std::path::Path::new("/unavailable-fixture-worker"),
        0,
    )
    .unwrap();
    support::exclude(&store, "source-1", true);
    let mut filtered = index::build(&store).unwrap();
    scope::configure(&store, &mut filtered, &[]).unwrap();
    assert!(scope::eligible(&filtered, &animal_ref));
    assert!(!scope::allows_source(&filtered, "source-1"));
    let remaining = appearances
        .iter()
        .find(|a| a.source_id == "source-0")
        .unwrap();
    assert_eq!(
        scope::named_animal_observation_ids(&store, &filtered).unwrap(),
        BTreeSet::from([remaining.observation_id.clone()])
    );
    for row in index.evidence.values().filter(|row| {
        row.root_sources
            .iter()
            .all(|source| filtered.sources.contains_key(source))
    }) {
        filtered.evidence.insert(row.id.clone(), row.clone());
    }
    let output = animal_domain::project(
        &detections,
        Some(&membership),
        &appearances,
        &contexts,
        &BTreeMap::new(),
        &mut filtered,
    )
    .unwrap();
    let animal = output
        .cards
        .iter()
        .find(|card| card.subject.id == group.id)
        .unwrap();
    assert_eq!(animal.occurrences.len(), 1);
    assert_eq!(animal.occurrences[0].source_id, "source-0");
    assert!(
        output.predictions.is_empty(),
        "one surviving sighting is not recurrence"
    );
    assert_eq!(identity::current(&store).unwrap().unwrap(), membership);
}

#[test]
fn animal_merge_name_clear_and_undo_keep_early_selection_consistent_without_ownership() {
    use library_atlas::{
        animals::{
            self,
            feedback::{self, Feedback},
        },
        prediction::*,
    };
    let (_root, store, ids) = fixture();
    owner(&store, &ids[0]);
    let detections = animal_detections(&store);
    feedback::prepare(
        &store,
        std::path::Path::new("/unavailable-fictional-worker"),
        0,
    )
    .unwrap();
    let review = feedback::review(&store).unwrap();
    let dogs: Vec<_> = review
        .groups
        .iter()
        .filter(|g| g.species == "dog")
        .collect();
    assert_eq!(dogs.len(), 2);
    let keep = dogs[0].id.clone();
    feedback::apply(
        &store,
        &Feedback::Edit {
            keep: keep.clone(),
            merging: vec![dogs[1].id.clone()],
            label: Some("Fictional pet".into()),
            expected_revision: review.revision,
        },
    )
    .unwrap();
    let expected: BTreeSet<_> = detections
        .iter()
        .filter(|d| d.species_candidates[0].species == animals::Species::Dog)
        .map(|d| d.id.clone())
        .collect();
    let mut index = index::build(&store).unwrap();
    scope::configure(&store, &mut index, &[]).unwrap();
    let early = index.scope.clone();
    assert_eq!(
        scope::named_animal_observation_ids(&store, &index).unwrap(),
        expected
    );
    let projected = animal_domain::augment(&store, &mut index).unwrap();
    assert!(
        projected.predictions.is_empty(),
        "Names and merges cannot establish physical presence or ownership"
    );
    scope::configure(&store, &mut index, &projected.cards).unwrap();
    assert_eq!(early, index.scope);
    let card = projected
        .cards
        .iter()
        .find(|c| c.display_label == "Fictional pet")
        .unwrap();
    assert!(scope::eligible(&index, &card.subject));
    let review = feedback::review(&store).unwrap();
    let cleared = feedback::apply(
        &store,
        &Feedback::Edit {
            keep,
            merging: vec![],
            label: Some(String::new()),
            expected_revision: review.revision,
        },
    )
    .unwrap();
    scope::configure(&store, &mut index, &[]).unwrap();
    assert!(
        scope::named_animal_observation_ids(&store, &index)
            .unwrap()
            .is_empty(),
        "An explicit clear removes the name"
    );
    feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: cleared.revision,
        },
    )
    .unwrap();
    scope::configure(&store, &mut index, &[]).unwrap();
    assert_eq!(
        scope::named_animal_observation_ids(&store, &index).unwrap(),
        expected
    );
    index.entities.get_mut(&ids[0]).unwrap().owner = false;
    scope::configure(&store, &mut index, &[]).unwrap();
    assert!(
        scope::named_animal_observation_ids(&store, &index)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn alias_proof_entities_remain_in_dependency_closure_without_becoming_dossier_subjects() {
    use library_atlas::prediction::*;
    let (_root, store, ids) = fixture();
    owner(&store, &ids[0]);
    let (mut index, mut saved) = publication::derive(&store).unwrap();
    let alias = |name: &str| Alias {
        literal: name.into(),
        normalized: name.into(),
        evidence_ids: BTreeSet::new(),
        dependencies: BTreeSet::new(),
    };
    let mut first = alias("proof-one");
    let second = alias("proof-two");
    let second_id = second.id(&index.entities[&ids[2]].subject).unwrap();
    first.dependencies.insert(Dependency {
        id: second_id,
        revision: fingerprint(&second).unwrap(),
        kind: DependencyKind::Alias,
    });
    let first_id = first.id(&index.entities[&ids[1]].subject).unwrap();
    index
        .entities
        .get_mut(&ids[1])
        .unwrap()
        .aliases
        .push(first.clone());
    index
        .entities
        .get_mut(&ids[2])
        .unwrap()
        .aliases
        .push(second);
    let mut proof = scoped_row(
        "source-0",
        EvidenceFeature::SourceText {
            literal: "Fictional evidence with alias dependency".into(),
            source_kind: "caption".into(),
        },
    );
    proof.dependencies.insert(Dependency {
        id: first_id,
        revision: fingerprint(&first).unwrap(),
        kind: DependencyKind::Alias,
    });
    index.insert(proof).unwrap();
    saved.entities = scope::published_entities(&index, &saved.predictions, &saved.animals);
    assert!(
        ids.iter()
            .all(|id| saved.entities.iter().any(|e| e.subject.id == *id))
    );
    assert!(saved.scope.as_ref().unwrap().named_subject_ids.is_empty());
    saved.evidence = index.evidence;
    saved.basis_hash = saved.fingerprint().unwrap();
    saved.validate().unwrap();
}

#[test]
fn named_preview_merge_keeps_later_members_of_the_same_validated_physical_identity() {
    use library_atlas::{
        analysis_assets,
        animals::{
            self,
            feedback::{self, Feedback},
            identity::{self, Appearance, SceneEvidence},
        },
    };
    let (_root, store, ids) = fixture();
    owner(&store, &ids[0]);
    animal_detections(&store);
    feedback::prepare(
        &store,
        std::path::Path::new("/unavailable-fictional-worker"),
        0,
    )
    .unwrap();
    let review = feedback::review(&store).unwrap();
    let dogs: Vec<_> = review
        .groups
        .iter()
        .filter(|g| g.species == "dog")
        .collect();
    feedback::apply(
        &store,
        &Feedback::Edit {
            keep: dogs[0].id.clone(),
            merging: vec![dogs[1].id.clone()],
            label: Some("Fictional pet".into()),
            expected_revision: review.revision,
        },
    )
    .unwrap();
    let body: String = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT body FROM observations WHERE stage='animals' AND asset='source-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    store.write(|tx| {tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES('animals-late','source-late','animals','scope-fixture','done',?,1)",[body])?; Ok(())}).unwrap();
    let mut index = index::build(&store).unwrap();
    let mut late = index.sources["source-1"].clone();
    late.id = "source-late".into();
    late.capture_day = Some("2024-03-01".into());
    index.sources.insert(late.id.clone(), late);
    let appearances: Vec<_> = animals::detections(&store)
        .unwrap()
        .into_iter()
        .filter(|d| d.species_candidates[0].species == animals::Species::Dog)
        .map(|d| Appearance {
            observation_id: d.id,
            source_id: d.source_id.clone(),
            species: animals::Species::Dog,
            day: index.sources[&d.source_id].capture_day.clone(),
            generation: "fictional-embedding".into(),
            box_normalized: d.box_normalized,
            detection_confidence: d.detection_confidence,
            scene: SceneEvidence {
                status: animals::SceneStatus::Physical,
                evidence_ids: BTreeSet::from([format!("authored-scene-{}", d.source_id)]),
                root_source_ids: BTreeSet::from([d.source_id]),
                mirror_or_uncertain_reflection: false,
            },
            vector: vec![1., 0.],
        })
        .collect();
    let mut policy =
        analysis_assets::provisional_policy(analysis_assets::SUPPORTED_ANIMAL_GENERATION, 2)
            .unwrap();
    policy.generation = "fictional-embedding".into();
    policy.acceptance.generation = policy.generation.clone();
    policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
    let membership = identity::group(&appearances, &policy, None).unwrap();
    assert_eq!(membership.groups.len(), 1);
    assert_eq!(membership.groups[0].members.len(), 3);
    identity::persist(&store, &membership).unwrap();
    let before = store.get("animal_identity_current").unwrap();
    scope::configure(&store, &mut index, &[]).unwrap();
    assert_eq!(
        scope::named_animal_observation_ids(&store, &index).unwrap(),
        membership.groups[0].members
    );
    assert!(scope::allows_source(&index, "source-late"));
    assert_eq!(before, store.get("animal_identity_current").unwrap());
}

#[test]
fn colocated_non_owner_sources_cannot_shape_owner_sites_or_travel_maps() {
    use library_atlas::{evidence_units, prediction::*};
    let (_root, store, ids) = fixture();
    owner(&store, &ids[0]);
    let mut index = index::build(&store).unwrap();
    // All three dated captures are within the same 250m place radius. Only the
    // first has physical owner presence; the other faces remain unnamed.
    index.sources.get_mut("source-1").unwrap().gps = Some([10.001, 20.]);
    index.sources.get_mut("source-1").unwrap().capture_day = Some("2024-01-01".into());
    let mut document = index.sources["source-1"].clone();
    document.id = "document-gps".into();
    document.gps = Some([10.002, 20.]);
    index.sources.insert(document.id.clone(), document);
    let mut undated = index.sources["source-1"].clone();
    undated.id = "undated-other-gps".into();
    undated.capture_day = None;
    index.sources.insert(undated.id.clone(), undated);
    let owner_ref = index.entities[&ids[0]].subject.clone();
    index
        .insert(scoped_row(
            "document-gps",
            EvidenceFeature::LiteralField {
                field: "documentary_address".into(),
                literal: "Owner address elsewhere".into(),
                normalized: None,
                subject: owner_ref.clone(),
                document_role: "address".into(),
            },
        ))
        .unwrap();
    let mut legacy_index = index.clone();
    let legacy = geographic::augment(&store, &mut legacy_index).unwrap();
    let old_site = legacy
        .sites
        .iter()
        .find(|s| s.source_ids.contains("source-0"))
        .unwrap();
    assert_eq!(
        old_site.source_ids,
        BTreeSet::from(["source-0".into(), "source-1".into(), "document-gps".into()])
    );
    assert!(old_site.extent.capture_spread_m.unwrap() > 100.);
    assert!(
        legacy
            .sites
            .iter()
            .any(|s| s.source_ids.contains("undated-other-gps"))
    );
    let old_body = serde_json::to_string(&legacy).unwrap();
    let old_key = format!("geographic_projection_revision:{}", legacy.revision);
    store
        .write(|tx| {
            tx.set("geographic_projection_current", &old_body)?;
            tx.set(&old_key, &old_body)
        })
        .unwrap();
    scope::configure(&store, &mut index, &[]).unwrap();
    assert_eq!(
        index.scope.as_ref().unwrap().owner_source_ids,
        BTreeSet::from(["source-0".into()])
    );
    let scoped = geographic::augment(&store, &mut index).unwrap();
    let sites: Vec<_> = scoped
        .sites
        .iter()
        .filter(|s| !s.observations.is_empty())
        .collect();
    assert_eq!(sites.len(), 1);
    let site = sites[0];
    assert_eq!(
        site.subject, old_site.subject,
        "Retain stable historical site identity through owner source overlap"
    );
    assert_eq!(site.source_ids, BTreeSet::from(["source-0".into()]));
    assert_eq!(site.observations.len(), 1);
    assert_eq!(site.extent.coordinate.unwrap().latitude_deg, 10.);
    assert_eq!(site.extent.capture_spread_m, Some(0.));
    assert!(
        site.predecessor_mappings
            .contains(&old_site.mapping_revision)
    );
    assert_eq!(
        index.entities[&site.subject.id].coverage["places"].examined_sources,
        1
    );
    for id in &site.source_evidence_ids {
        assert_eq!(
            index.evidence[id].root_sources,
            BTreeSet::from(["source-0".into()])
        );
    }
    assert!(
        scoped
            .sites
            .iter()
            .all(|s| !s.source_ids.contains("source-1")
                && !s.source_ids.contains("undated-other-gps"))
    );
    let address = scoped
        .sites
        .iter()
        .find(|s| s.source_ids.contains("document-gps"))
        .unwrap();
    assert!(address.observations.is_empty() && address.extent.coordinate.is_none());
    // Episode identity stays tied to the global source timeline, but only the
    // owner's physically observed points may shape its dossier overview map.
    let mut inventory = store.inventory().unwrap();
    inventory.assets = index.sources.values().cloned().collect();
    let units = evidence_units::build(&inventory);
    let episode = units
        .episodes
        .iter()
        .find(|e| e.source_ids.contains(&"source-0".into()))
        .unwrap();
    assert!(episode.source_ids.contains(&"document-gps".into()));
    let mut prediction = publication::derive(&store)
        .unwrap()
        .1
        .predictions
        .into_iter()
        .next()
        .unwrap();
    prediction.id = "fictional-owner-trip".into();
    prediction.domain = "travel".into();
    prediction.semantic_slot = "episode".into();
    prediction.subjects = vec![
        owner_ref,
        SubjectRef {
            kind: SubjectKind::Episode,
            id: episode.id.clone(),
            generation: "fictional".into(),
            membership_revision: None,
        },
    ];
    let targets =
        geographic::map_targets(&index, std::slice::from_ref(&prediction), &scoped).unwrap();
    let overview = targets
        .iter()
        .find(|t| t.id.ends_with("/overview"))
        .unwrap();
    assert_eq!(overview.extent.geometry.len(), 1);
    assert_eq!(overview.extent.geometry[0].latitude_deg, 10.);
    assert!(!overview.extent.framing_only);
    let old_targets = geographic::map_targets(&legacy_index, &[prediction], &legacy).unwrap();
    let travel = old_targets
        .iter()
        .find(|t| t.id.ends_with("/overview"))
        .unwrap();
    assert_eq!(travel.extent.geometry.len(), 3);
    assert!(
        travel.extent.framing_only,
        "Sightings fit the view without drawing a perimeter"
    );
    assert!(
        library_atlas::maps::Viewport::fit(&travel.extent)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .get("geographic_projection_current")
            .unwrap()
            .as_deref(),
        Some(old_body.as_str())
    );
    assert_eq!(
        store.get(&old_key).unwrap().as_deref(),
        Some(old_body.as_str())
    );
}
