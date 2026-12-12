use library_atlas::{
    model::{Asset, FORMAT, Inventory, Metadata},
    prediction::{
        publication,
        review::{self, Edit, Request},
        *,
    },
    store::Store,
};
use serde_json::json;

fn seed(store: &Store, count: usize) {
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: format!("fixture-{count}"),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: (0..count)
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
    store.write(|tx|{
        tx.execute("INSERT OR IGNORE INTO snapshots(id,body) VALUES(?,?)",rusqlite::params![inv.snapshot,serde_json::to_string(&inv)?])?;
        tx.set("inventory",&inv.snapshot)?;
        tx.set("scout_version","fixture")?;
        for asset in &inv.assets {
            let faces=json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.0,0.0],"thumbnail":""},{"box":[0.5,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[0.0,1.0],"thumbnail":""}]});
            tx.execute("INSERT OR IGNORE INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','fixture','done',?,1)",rusqlite::params![format!("faces-{}",asset.id),asset.id,faces.to_string()])?;
                let observed=json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"people","detail":"Two people standing together","face_id":null}],"documentary":[],"uncertainties":[]},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fictional engineering fixture","native_fields":[]});
                tx.execute("INSERT OR IGNORE INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,'{}',?)",rusqlite::params![format!("observe-{}",asset.id),asset.id,observed.to_string()])?;
        }
        Ok(())
    }).unwrap();
    library_atlas::scouting::freeze_identity_base(store).unwrap();
    // Review tests operate on an owner dossier with one explicitly named
    // connection. Preserve this feedback when seed adds later evidence.
    let people = library_atlas::scouting::people(store).unwrap();
    let owner = people
        .iter()
        .find(|p| {
            p.faces
                .iter()
                .any(|f| f.asset == "source-0" && f.index == 0)
        })
        .unwrap();
    if !owner.owner {
        library_atlas::scouting::feedback(store, "owner", json!({"person":owner.id})).unwrap();
    }
    let connection = people
        .iter()
        .find(|p| {
            p.faces
                .iter()
                .any(|f| f.asset == "source-0" && f.index == 1)
        })
        .unwrap();
    if connection.label.is_none() {
        library_atlas::scouting::feedback(
            store,
            "name",
            json!({"person":connection.id,"label":"Fictional connection"}),
        )
        .unwrap();
    }
}
fn request(store: &Store, publication: &str, prediction: Option<&str>, edit: Edit) -> Request {
    let context = review::context(store, publication, prediction).unwrap();
    Request {
        schema_version: review::VERSION.into(),
        publication_id: publication.into(),
        prediction_id: prediction.map(str::to_owned),
        basis_hash: context["basis_hash"].as_str().unwrap().into(),
        edit_revision: context["edit_revision"].as_str().unwrap().into(),
        edit,
    }
}
#[test]
fn optional_edits_clear_automatic_model_metadata() {
    for edit in [
        Edit::Reject {
            reason: "Incorrect role".into(),
        },
        Edit::Correct {
            text: "My correction".into(),
        },
        Edit::Confirm,
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        seed(&store, 2);
        publication::export(&store).unwrap();
        let saved = publication::load(&store, None).unwrap();
        let mut p = saved.dossier.predictions[0].clone();
        review::save(
            &store,
            request(
                &store,
                &saved.manifest.publication_id,
                Some(&p.id),
                edit.clone(),
            ),
        )
        .unwrap();
        for c in &mut p.candidates {
            if c.support.is_empty() {
                continue;
            }
            c.assessment_method = policy::COMPARISON.into();
            c.model_preference = Some(true);
        }
        p.revision = p.analytical_revision().unwrap();
        let mut index = index::build(&store).unwrap();
        review::apply(&store, &mut index, std::slice::from_mut(&mut p)).unwrap();
        assert!(
            p.candidates
                .iter()
                .filter(|c| c.assessment_method.starts_with("participant_"))
                .all(|c| c.model_preference.is_none())
        );
        p.validate(&index.evidence).unwrap();
    }
}

#[test]
fn reject_survives_new_evidence_and_undo_never_rewrites_old_publication() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    seed(&store, 2);
    publication::export(&store).unwrap();
    let original = publication::load(&store, None).unwrap();
    let p = &original.dossier.predictions[0];
    let id = original.manifest.publication_id.clone();
    review::save(
        &store,
        request(
            &store,
            &id,
            Some(&p.id),
            Edit::Reject {
                reason: "Not this relationship".into(),
            },
        ),
    )
    .unwrap();
    publication::export(&store).unwrap();
    assert_eq!(
        publication::load(&store, None)
            .unwrap()
            .dossier
            .predictions
            .iter()
            .find(|q| q.id == p.id)
            .unwrap()
            .wording,
        "Rejected by you"
    );
    seed(&store, 3);
    publication::export(&store).unwrap();
    let updated = publication::load(&store, None).unwrap();
    assert_eq!(
        updated
            .dossier
            .predictions
            .iter()
            .find(|q| q.id == p.id)
            .unwrap()
            .wording,
        "Rejected by you"
    );
    assert_eq!(
        publication::load(&store, Some(&id)).unwrap().reader,
        original.reader
    );
    review::save(
        &store,
        request(&store, &updated.manifest.publication_id, None, Edit::Undo),
    )
    .unwrap();
    publication::export(&store).unwrap();
    assert_ne!(
        publication::load(&store, None)
            .unwrap()
            .dossier
            .predictions
            .iter()
            .find(|q| q.id == p.id)
            .unwrap()
            .wording,
        "Rejected by you"
    );
    assert_eq!(review::history(&store).unwrap().len(), 2);
}
#[test]
fn stale_edit_conflicts_names_do_not_change_analysis_and_directed_roles_have_user_provenance() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    seed(&store, 2);
    publication::export(&store).unwrap();
    let original = publication::load(&store, None).unwrap();
    let p = &original.dossier.predictions[0];
    let publication = &original.manifest.publication_id;
    let connection = original
        .dossier
        .entities
        .iter()
        .find(|entity| {
            !entity.owner
                && p.subjects
                    .iter()
                    .any(|subject| subject.id == entity.subject.id)
        })
        .unwrap();
    let stale = request(
        &store,
        publication,
        Some(&p.id),
        Edit::Reject {
            reason: String::new(),
        },
    );
    review::save(
        &store,
        request(
            &store,
            publication,
            None,
            Edit::Rename {
                entity: connection.subject.id.clone(),
                label: "Example Person".into(),
            },
        ),
    )
    .unwrap();
    assert!(
        review::save(&store, stale)
            .unwrap_err()
            .to_string()
            .contains("conflict")
    );
    let named = publication::derive(&store).unwrap().1;
    assert_eq!(named.input_revision, original.dossier.input_revision);
    assert_ne!(named.basis_hash, original.dossier.basis_hash);
    review::save(
        &store,
        request(
            &store,
            publication,
            Some(&p.id),
            Edit::Relationship {
                role: Predicate::ParentOf,
                subject: p.subjects[1].id.clone(),
                object: p.subjects[0].id.clone(),
                period: Period::default(),
            },
        ),
    )
    .unwrap();
    publication::export(&store).unwrap();
    let current = publication::load(&store, None).unwrap();
    let edited = current
        .dossier
        .predictions
        .iter()
        .find(|q| q.id == p.id)
        .unwrap();
    let leading = edited.candidates.iter().find(|c| c.leading).unwrap();
    assert_eq!(leading.predicate, Predicate::ParentOf);
    assert_eq!(leading.subject.id, p.subjects[1].id);
    assert!(matches!(
        current.dossier.evidence[leading.support.first().unwrap()].feature,
        EvidenceFeature::UserAssertion { .. }
    ));
    assert!(
        edited
            .derivation
            .dependencies
            .iter()
            .any(|d| d.kind == DependencyKind::UserCorrection)
    );
}
#[test]
fn source_exclusion_undo_restores_active_inputs_and_keeps_historical_evidence() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    seed(&store, 2);
    publication::export(&store).unwrap();
    let original = publication::load(&store, None).unwrap();
    let id = &original.manifest.publication_id;
    review::save(
        &store,
        request(
            &store,
            id,
            None,
            Edit::Exclude {
                source: "source-0".into(),
                restore: false,
            },
        ),
    )
    .unwrap();
    publication::export(&store).unwrap();
    assert!(
        !publication::load(&store, None)
            .unwrap()
            .dossier
            .sources
            .contains_key("source-0")
    );
    assert!(
        publication::load(&store, Some(id))
            .unwrap()
            .dossier
            .sources
            .contains_key("source-0")
    );
    review::save(&store, request(&store, id, None, Edit::Undo)).unwrap();
    assert!(
        publication::derive(&store)
            .unwrap()
            .1
            .sources
            .contains_key("source-0")
    );
}

#[test]
fn confirmation_replays_exact_saved_candidates_instead_of_the_next_rule_leader() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    seed(&store, 2);
    publication::export(&store).unwrap();
    let saved = publication::load(&store, None).unwrap();
    let finding = &saved.dossier.predictions[0];
    let event = review::save(
        &store,
        request(
            &store,
            &saved.manifest.publication_id,
            Some(&finding.id),
            Edit::Confirm,
        ),
    )
    .unwrap();
    let receipt = event.confirmed.as_ref().unwrap();
    let expected: Vec<_> = receipt
        .candidates
        .iter()
        .map(|c| {
            (
                c.predicate,
                c.subject.id.clone(),
                c.object.as_ref().map(|s| s.id.clone()),
                c.value.clone(),
            )
        })
        .collect();
    let mut index = index::build(&store).unwrap();
    let mut changed = finding.clone();
    // Simulates a changed automatic ranking, including a differently directed role.
    for c in &mut changed.candidates {
        c.leading = false;
    }
    let mut different = changed.candidates[0].clone();
    different.id = "different-rule-leader".into();
    different.predicate = Predicate::ParentOf;
    different.leading = true;
    changed.candidates.push(different);
    changed.wording = "A different automatic conclusion".into();
    review::apply(&store, &mut index, std::slice::from_mut(&mut changed)).unwrap();
    let actual: Vec<_> = changed
        .candidates
        .iter()
        .filter(|c| c.leading)
        .map(|c| {
            (
                c.predicate,
                c.subject.id.clone(),
                c.object.as_ref().map(|s| s.id.clone()),
                c.value.clone(),
            )
        })
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(
        changed.wording,
        format!("Confirmed by you: {}", receipt.wording)
    );
    assert!(
        changed
            .candidates
            .iter()
            .filter(|c| c.leading)
            .all(|c| c.support.iter().any(|id| matches!(
                index.evidence[id].feature,
                EvidenceFeature::UserAssertion { .. }
            )))
    );
    publication::export(&store).unwrap();
    assert_eq!(
        publication::load(&store, Some(&saved.manifest.publication_id))
            .unwrap()
            .dossier
            .basis_hash,
        saved.dossier.basis_hash
    );
}

#[test]
fn documentary_assignment_resolves_hidden_endpoints_and_reassigns_exclusively() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    seed(&store, 2);
    let people = library_atlas::scouting::people(&store).unwrap();
    let owner = &people.iter().find(|person| person.owner).unwrap().id;
    let other = &people.iter().find(|person| !person.owner).unwrap().id;
    library_atlas::scouting::feedback(&store, "name", json!({"person":other,"label":""})).unwrap();

    let document_name = "Unassigned Example";
    let identifier = "X000TEST";
    let ocr = json!({"ocr":[
        {"text":format!("Name: {document_name}"),"confidence":0.99},
        {"text":format!("Passport number: {identifier}"),"confidence":0.99}
    ]});
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES('document','source-1','ocr','fixture','done',?,1)",
                [ocr.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    publication::export(&store).unwrap();
    let original = publication::load(&store, None).unwrap();
    let publication_id = &original.manifest.publication_id;

    let context = review::context(&store, publication_id, None).unwrap();
    let entities: Vec<DossierEntity> = serde_json::from_value(context["entities"].clone()).unwrap();
    let document = &entities
        .iter()
        .find(|entity| {
            entity.origin == EntityOrigin::Documentary && entity.display_label == document_name
        })
        .unwrap()
        .subject
        .id;
    assert!(entities.iter().any(|entity| entity.subject.id == *other));
    assert!(
        original
            .dossier
            .entities
            .iter()
            .all(|entity| entity.subject.id != *other && entity.subject.id != *document)
    );

    let assigned_holders = |dossier: &publication::DossierSnapshot| {
        dossier
            .evidence
            .values()
            .filter_map(|row| match &row.feature {
                EvidenceFeature::LiteralField {
                    literal, subject, ..
                } if row.producer_version == "participant-document-binding-v1"
                    && literal == identifier =>
                {
                    Some(subject.id.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let shows_identifier = |dossier: &publication::DossierSnapshot| {
        dossier.predictions.iter().any(|prediction| {
            prediction.candidates.iter().any(|candidate| {
                candidate.subject.id == *owner
                    && matches!(&candidate.value, CandidateValue::Literal { value, .. } if value == identifier)
            })
        })
    };

    for target in [owner, other] {
        review::save(
            &store,
            request(
                &store,
                publication_id,
                None,
                Edit::LinkSubject {
                    document: document.clone(),
                    person: target.clone(),
                },
            ),
        )
        .unwrap();
        publication::export(&store).unwrap();
        let saved = publication::load(&store, None).unwrap();
        assert_eq!(
            assigned_holders(&saved.dossier).as_slice(),
            std::slice::from_ref(target)
        );
        assert_eq!(shows_identifier(&saved.dossier), target == owner);
    }
    let reassigned = publication::load(&store, None).unwrap();
    assert_eq!(reassigned.dossier.edits[0].state, "superseded");
    assert_eq!(reassigned.dossier.edits[1].state, "active");

    review::save(
        &store,
        request(
            &store,
            &reassigned.manifest.publication_id,
            None,
            Edit::Undo,
        ),
    )
    .unwrap();
    let restored = publication::derive(&store).unwrap().1;
    assert_eq!(
        assigned_holders(&restored).as_slice(),
        std::slice::from_ref(owner)
    );
    assert!(shows_identifier(&restored));

    let historical = publication::load(&store, Some(publication_id)).unwrap();
    assert_eq!(historical.reader, original.reader);
    assert!(assigned_holders(&historical.dossier).is_empty());
}

#[test]
fn saved_narrative_is_published_only_while_it_matches_the_findings() {
    use library_atlas::prediction::narrative;
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    seed(&store, 2);
    let (_, dossier) = publication::derive(&store).unwrap();
    assert!(dossier.narrative.is_none());
    let lines = narrative::findings(&dossier);
    assert!(!lines.is_empty());
    narrative::save(
        &store,
        &lines,
        vec!["You probably know this person well.".into()],
    )
    .unwrap();
    let (_, with) = publication::derive(&store).unwrap();
    assert_eq!(
        with.narrative.as_ref().unwrap().paragraphs,
        vec!["You probably know this person well."]
    );
    assert_ne!(with.basis_hash, dossier.basis_hash);
    assert_eq!(with.summary.len(), dossier.summary.len());
    publication::export(&store).unwrap();
    assert!(
        publication::load(&store, None)
            .unwrap()
            .dossier
            .narrative
            .is_some()
    );
    // Text written from other findings is stale and is not shown.
    narrative::save(
        &store,
        &["[places] something else".to_string()],
        vec!["Old.".into()],
    )
    .unwrap();
    assert!(publication::derive(&store).unwrap().1.narrative.is_none());
}
