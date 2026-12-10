#![cfg(unix)]
mod support;
use library_atlas::{
    analysis_assets,
    animals::{
        self, SceneStatus, cli,
        feedback::{self, Feedback},
        identity::{self, Appearance, SceneEvidence},
        provider,
    },
    inventory,
    model::digest,
    store::Store,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, io::Write, path::Path};
use support::{FixtureStore, executable};

fn fixture(root: &Path) -> Store {
    fixture_with_animals(root, 3)
}

fn fixture_with_animals(root: &Path, count: usize) -> Store {
    let archive = root.join("source.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for n in 0..count {
        zip.start_file(
            format!("animal{n}.jpg"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(format!("authored non-photo bytes {n}").as_bytes())
            .unwrap();
    }
    zip.finish().unwrap();
    let mut store = Store::open(&root.join("run")).unwrap();
    let inventory = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    store
        .set(
            "fresh_pipeline",
            &json!({"version":library_atlas::workflow::pipeline::RUN_VERSION}).to_string(),
        )
        .unwrap();
    for asset in inventory.assets {
        let body = json!({"schema_version":animals::SCHEMA,"coordinate_space":"normalized-oriented-top-left","width":100,"height":100,"detector_version":"fixture-detector","animals":[{"box":[0.1,0.1,0.3,0.3],"species_candidates":[{"species":"dog","score":0.9}],"detection_confidence":0.9,"scene_status":"unknown","individual_identity":"unavailable","thumbnail":"ZmFrZQ=="}]});
        store.seed("INSERT INTO observations(request_id,asset,stage,version,status,attempts,body) VALUES(?,?,'animals','fixture','done',1,?)",rusqlite::params![format!("animal-{}",asset.id),asset.id,body.to_string()]).unwrap();
    }
    store
}
fn configure(store: &Store, root: &Path) -> provider::Prepared {
    let package = root.join("animal.mlpackage");
    fs::create_dir(&package).unwrap();
    fs::write(package.join("weights"), b"fixture").unwrap();
    let manifest = provider::Manifest {
        version: provider::VERSION.into(),
        model_id: "fixture".into(),
        revision: "a".repeat(40),
        source_weight_sha256: digest(b"fixture"),
        license: "fixture".into(),
        crop: provider::Crop::Body,
        preprocessing: "rgb-224-scale-fill-imagenet-model-normalization-1".into(),
        dimensions: 2,
        input_name: "image".into(),
        output_name: "embedding".into(),
        package: "animal.mlpackage".into(),
        files: vec![provider::ModelFile {
            path: "animal.mlpackage/weights".into(),
            sha256: digest(b"fixture"),
            bytes: 7,
        }],
    };
    let path = root.join("manifest.json");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let prepared = provider::prepare(&path).unwrap();
    let mut policy =
        analysis_assets::provisional_policy(analysis_assets::SUPPORTED_ANIMAL_GENERATION, 2)
            .unwrap();
    policy.generation = prepared.generation.clone();
    policy.acceptance.generation = prepared.generation.clone();
    policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
    let policy_path = root.join("policy.json");
    fs::write(&policy_path, serde_json::to_vec(&policy).unwrap()).unwrap();
    cli::prepare(store, &path, Some(&policy_path), true).unwrap();
    prepared
}
fn edit(
    review: &feedback::Review,
    keep: usize,
    merging: Vec<String>,
    label: Option<&str>,
) -> Feedback {
    Feedback::Edit {
        keep: review.groups[keep].id.clone(),
        merging,
        label: label.map(str::to_owned),
        expected_revision: review.revision.clone(),
    }
}

fn frozen_subset(store: &Store, count: usize) -> feedback::Review {
    let sources: Vec<_> = store
        .inventory()
        .unwrap()
        .assets
        .into_iter()
        .map(|a| a.id)
        .collect();
    for source in sources.iter().skip(count) {
        store
            .seed(
                "UPDATE observations SET status='pending' WHERE stage='animals' AND asset=?",
                [source],
            )
            .unwrap();
    }
    feedback::prepare(store, Path::new("/unavailable-fixture-worker"), 0).unwrap();
    feedback::review(store).unwrap()
}

fn reveal_late(store: &Store) {
    store
        .seed(
            "UPDATE observations SET status='done' WHERE stage='animals'",
            [],
        )
        .unwrap();
}

fn cached_membership(store: &Store, generation: &str, same_animal: bool) -> identity::Membership {
    let mut policy =
        analysis_assets::provisional_policy(analysis_assets::SUPPORTED_ANIMAL_GENERATION, 2)
            .unwrap();
    policy.generation = generation.into();
    policy.acceptance.generation = generation.into();
    policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
    let rows: Vec<_> = animals::detections(store)
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(i, d)| Appearance {
            observation_id: d.id,
            source_id: d.source_id.clone(),
            species: animals::Species::Dog,
            day: Some(format!("2024-01-{:02}", i + 1)),
            generation: generation.into(),
            box_normalized: d.box_normalized,
            detection_confidence: d.detection_confidence,
            scene: SceneEvidence {
                status: SceneStatus::Physical,
                evidence_ids: BTreeSet::from(["authored-scene-proof".into()]),
                root_source_ids: BTreeSet::from([d.source_id]),
                mirror_or_uncertain_reflection: false,
            },
            vector: if same_animal || i == 0 {
                vec![1., 0.]
            } else if i == 1 {
                vec![0., 1.]
            } else {
                vec![-1., 0.]
            },
        })
        .collect();
    let model = identity::group(&rows, &policy, None).unwrap();
    store
        .set(
            "animal_identity_model_current",
            &serde_json::to_string(&model).unwrap(),
        )
        .unwrap();
    identity::persist(store, &model).unwrap();
    model
}

fn saved_state(store: &Store) -> Value {
    serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap()
}

fn dossier_name(
    store: &Store,
    subject: library_atlas::prediction::SubjectRef,
    label: &str,
) -> library_atlas::prediction::review::Event {
    use library_atlas::prediction::review::{self, Edit, Event, Request};
    let mut rows = review::history(store).unwrap();
    let seq = rows.len() + 1;
    let event = Event {
        seq,
        id: format!("fictional-dossier-name-{seq}"),
        request: Request {
            schema_version: review::VERSION.into(),
            publication_id: "fictional-publication".into(),
            prediction_id: None,
            basis_hash: "fictional".into(),
            edit_revision: "fictional".into(),
            edit: Edit::Rename {
                entity: subject.id.clone(),
                label: label.into(),
            },
        },
        bindings: vec![subject],
        previous_exclusion: None,
        undo_target: None,
        confirmed: None,
    };
    rows.push(event.clone());
    store
        .set(
            "dossier-review-history-v1",
            &serde_json::to_string(&rows).unwrap(),
        )
        .unwrap();
    event
}

fn display_name(store: &Store, id: &str) -> String {
    let mut index = library_atlas::prediction::index::build(store).unwrap();
    library_atlas::prediction::animal_domain::augment(store, &mut index).unwrap();
    library_atlas::prediction::review::apply_display_names(store, &mut index).unwrap();
    index.entities[id].display_label.clone()
}

#[test]
fn dossier_names_people_names_clear_undo_and_reopen_have_exact_event_precedence() {
    use library_atlas::prediction::{SubjectKind, SubjectRef, review};
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    frozen_subset(&store, 0);
    let frozen = saved_state(&store);
    reveal_late(&store);
    let initial = feedback::review(&store).unwrap();
    let id = initial.groups[0].members.first().unwrap().clone();
    let detections = animals::detections(&store).unwrap();
    let detection = detections.iter().find(|d| d.id == id).unwrap();
    let subject = SubjectRef {
        kind: SubjectKind::Animal,
        id: id.clone(),
        generation: detection.generation.clone(),
        membership_revision: None,
    };
    let default = display_name(&store, &id);
    let old = dossier_name(&store, subject.clone(), "Dossier name");
    let mut wrong_subject = subject.clone();
    wrong_subject.generation = "another-detector".into();
    let wrong = dossier_name(&store, wrong_subject, "Wrong generation");
    let from_dossier = feedback::review(&store).unwrap();
    let target = from_dossier
        .groups
        .iter()
        .position(|g| g.members.contains(&id))
        .unwrap();
    assert_eq!(
        from_dossier.groups[target].label.as_deref(),
        Some("Dossier name")
    );
    assert_eq!(saved_state(&store), frozen); // Reading a name is not an edit.
    assert!(feedback::apply(&store, &edit(&initial, 0, vec![], Some("Stale"))).is_err());
    let named = feedback::apply(
        &store,
        &edit(&from_dossier, target, vec![], Some("People name")),
    )
    .unwrap();
    assert_eq!(display_name(&store, &id), "People name");
    let superseded = feedback::superseded_dossier_names(&store).unwrap();
    assert!(superseded.contains(&old.id));
    assert!(!superseded.contains(&wrong.id));
    let other = detections.iter().find(|d| d.id != id).unwrap();
    dossier_name(
        &store,
        SubjectRef {
            kind: SubjectKind::Animal,
            id: other.id.clone(),
            generation: other.generation.clone(),
            membership_revision: None,
        },
        "Unrelated name",
    );
    assert_eq!(display_name(&store, &id), "People name");
    assert_eq!(display_name(&store, &other.id), "Unrelated name");
    let current = feedback::review(&store).unwrap();
    let revision = current.revision.clone();
    drop(store);
    let store = Store::open(&temp.path().join("run")).unwrap();
    assert_eq!(feedback::review(&store).unwrap().revision, revision);
    assert_eq!(display_name(&store, &id), "People name");
    let latest = dossier_name(&store, subject, "New dossier name");
    assert!(
        feedback::apply(
            &store,
            &edit(&current, target, vec![], Some("Concurrent stale"))
        )
        .is_err()
    );
    let current = feedback::review(&store).unwrap();
    let target = current
        .groups
        .iter()
        .position(|g| g.members.contains(&id))
        .unwrap();
    assert_eq!(
        current.groups[target].label.as_deref(),
        Some("New dossier name")
    );
    assert_eq!(display_name(&store, &id), "New dossier name");
    let cleared = feedback::apply(&store, &edit(&current, target, vec![], Some(""))).unwrap();
    assert!(
        cleared
            .groups
            .iter()
            .find(|g| g.members.contains(&id))
            .unwrap()
            .label
            .is_none()
    );
    assert_eq!(display_name(&store, &id), default);
    let undo_clear = feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: cleared.revision,
        },
    )
    .unwrap();
    assert_eq!(display_name(&store, &id), "New dossier name");
    let mut history = review::history(&store).unwrap();
    let mut undo = latest.clone();
    undo.seq = history.len() + 1;
    undo.id = "fictional-undo-latest-name".into();
    undo.request.edit = review::Edit::Undo;
    undo.bindings.clear();
    undo.undo_target = Some(latest.seq);
    history.push(undo);
    store
        .set(
            "dossier-review-history-v1",
            &serde_json::to_string(&history).unwrap(),
        )
        .unwrap();
    assert_eq!(display_name(&store, &id), "People name");
    assert!(
        feedback::apply(
            &store,
            &Feedback::Undo {
                expected_revision: undo_clear.revision
            }
        )
        .is_err()
    );
    let current = feedback::review(&store).unwrap();
    feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: current.revision,
        },
    )
    .unwrap();
    assert_eq!(display_name(&store, &id), "Dossier name");
    assert_eq!(saved_state(&store)["groups"], frozen["groups"]);
    assert!(
        feedback::superseded_dossier_names(&store)
            .unwrap()
            .is_empty()
    );
    assert!(
        named
            .groups
            .iter()
            .any(|g| g.label.as_deref() == Some("People name"))
    );
}

#[test]
fn late_model_group_names_require_the_same_semantic_animal_identity() {
    use library_atlas::prediction::{SubjectKind, SubjectRef};
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    frozen_subset(&store, 1);
    reveal_late(&store);
    let model = cached_membership(&store, "fixture-generation", true);
    let group = &model.groups[0];
    let subject = SubjectRef {
        kind: SubjectKind::Animal,
        id: group.id.clone(),
        generation: group.generation.clone(),
        membership_revision: Some(group.membership_revision.clone()),
    };
    dossier_name(&store, subject, "Cached model name");
    let view = feedback::review(&store).unwrap();
    assert!(
        view.groups
            .iter()
            .all(|g| g.label.as_deref() == Some("Cached model name"))
    );
    assert_eq!(
        view.groups.iter().map(|g| g.members.len()).sum::<usize>(),
        3
    );
    assert_eq!(saved_state(&store)["groups"].as_array().unwrap().len(), 1);
}

#[test]
fn late_cached_groups_are_read_only_and_do_not_expand_the_frozen_preview() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    let early = frozen_subset(&store, 1);
    let before = saved_state(&store);
    reveal_late(&store);
    let model = cached_membership(&store, "fixture-generation", true);
    assert_eq!(model.groups.len(), 1);
    let read_only = Store::open_read_snapshot(&temp.path().join("run")).unwrap();
    let review = feedback::review(&read_only).unwrap();
    assert_eq!(review.groups.len(), 2);
    assert_eq!(
        review
            .groups
            .iter()
            .find(|g| g.id == early.groups[0].id)
            .unwrap()
            .members,
        early.groups[0].members
    );
    assert_eq!(review.total, 1); // Explicitly frozen preview counters.
    assert_eq!(review.embedded, 0);
    assert_eq!(review.supplemental_observations, 2);
    let late = review
        .groups
        .iter()
        .find(|g| g.id != early.groups[0].id)
        .unwrap();
    assert_eq!(late.members.len(), 2);
    assert_eq!(late.grouping_basis.as_deref(), Some("appearance_candidate"));
    assert!(late.members.is_disjoint(&early.groups[0].members));
    assert_ne!(review.revision, early.revision);
    drop(read_only);
    assert!(feedback::apply(&store, &edit(&early, 0, vec![], Some("Stale"))).is_err());
    feedback::prepare(&store, Path::new("/still-no-worker"), 9000).unwrap();
    assert_eq!(saved_state(&store), before);
    assert_eq!(feedback::review(&store).unwrap().revision, review.revision);
    assert_eq!(library_atlas::visual::elapsed_seconds(&store).unwrap(), 0.);
    assert!(
        library_atlas::prediction::jobs::ledger(&store)
            .unwrap()
            .is_none()
    );
    assert!(store.get("animal_appearances_current").unwrap().is_none());
}

#[test]
fn late_groups_can_be_named_merged_with_old_groups_undone_and_reopened() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    let early = frozen_subset(&store, 1);
    let original = saved_state(&store);
    reveal_late(&store);
    let model = cached_membership(&store, "fixture-generation", true);
    let review = feedback::review(&store).unwrap();
    let late = review
        .groups
        .iter()
        .position(|g| g.id != early.groups[0].id)
        .unwrap();
    let named = feedback::apply(&store, &edit(&review, late, vec![], Some("Milo"))).unwrap();
    assert_eq!(
        named
            .groups
            .iter()
            .filter(|g| g.label.as_deref() == Some("Milo"))
            .count(),
        1
    );
    assert_eq!(saved_state(&store)["groups"].as_array().unwrap().len(), 2);
    let late_id = named
        .groups
        .iter()
        .find(|g| g.label.is_some())
        .unwrap()
        .id
        .clone();
    let keep = named
        .groups
        .iter()
        .position(|g| g.id == early.groups[0].id)
        .unwrap();
    let merged = feedback::apply(&store, &edit(&named, keep, vec![late_id], Some("Milo"))).unwrap();
    assert_eq!(merged.groups.len(), 1);
    assert_eq!(merged.groups[0].members.len(), 3);
    let bridged = feedback::bridge(&store, &model).unwrap();
    assert_eq!(
        feedback::labels(&store, &bridged).unwrap()[&bridged.groups[0].id],
        "Milo"
    );
    for key in [
        "observations",
        "generation",
        "ceiling_seconds",
        "grouping",
        "appearance_neighbors",
        "embedded",
    ] {
        assert_eq!(
            saved_state(&store)[key],
            original[key],
            "changed frozen {key}"
        );
    }
    let revision = merged.revision;
    drop(store);
    let store = Store::open(&temp.path().join("run")).unwrap();
    assert_eq!(feedback::review(&store).unwrap().revision, revision);
    let undo_merge = feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: revision,
        },
    )
    .unwrap();
    assert_eq!(undo_merge.groups.len(), 2);
    assert!(
        undo_merge
            .groups
            .iter()
            .any(|g| g.label.as_deref() == Some("Milo"))
    );
    let undo_name = feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: undo_merge.revision,
        },
    )
    .unwrap();
    assert_eq!(
        undo_name
            .groups
            .iter()
            .map(|g| (&g.id, &g.members, &g.label))
            .collect::<Vec<_>>(),
        review
            .groups
            .iter()
            .map(|g| (&g.id, &g.members, &g.label))
            .collect::<Vec<_>>()
    );
    assert_eq!(saved_state(&store)["groups"], original["groups"]);
}

#[test]
fn only_selected_late_groups_materialize_and_invalid_or_changed_models_are_guarded() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    frozen_subset(&store, 0);
    reveal_late(&store);
    let review = feedback::review(&store).unwrap();
    assert_eq!(review.groups.len(), 3);
    let request = edit(&review, 0, vec![], Some("Milo"));
    store
        .set("animal_identity_model_current", "not valid JSON")
        .unwrap();
    assert!(feedback::apply(&store, &request).is_err());
    let invalid = feedback::review(&store).unwrap();
    assert_eq!(invalid.groups.len(), 3);
    assert_eq!(invalid.groups[0].id, review.groups[0].id);
    let named = feedback::apply(&store, &edit(&invalid, 0, vec![], Some("Milo"))).unwrap();
    assert_eq!(named.groups.len(), 3);
    assert_eq!(saved_state(&store)["groups"].as_array().unwrap().len(), 1);
    let fixed_id = named
        .groups
        .iter()
        .find(|g| g.label.is_some())
        .unwrap()
        .id
        .clone();
    cached_membership(&store, "fixture-generation", true);
    assert!(feedback::apply(&store, &edit(&named, 0, vec![], Some("Stale"))).is_err());
    let regrouped = feedback::review(&store).unwrap();
    assert_eq!(regrouped.groups.len(), 2);
    assert_eq!(
        regrouped
            .groups
            .iter()
            .find(|g| g.id == fixed_id)
            .unwrap()
            .members
            .len(),
        1
    );
    let undone = feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: regrouped.revision,
        },
    )
    .unwrap();
    assert_eq!(undone.groups.len(), 1); // Model may organize unedited late rows only.
    assert!(saved_state(&store)["groups"].as_array().unwrap().is_empty());
}

#[test]
fn mismatched_generation_falls_back_and_cross_source_cannot_links_reject_edits() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    frozen_subset(&store, 1);
    let mut state = saved_state(&store);
    state["generation"] = json!("frozen-generation");
    store
        .set("animal-review-state-1", &state.to_string())
        .unwrap();
    reveal_late(&store);
    cached_membership(&store, "other-generation", true);
    let mismatch = feedback::review(&store).unwrap();
    assert_eq!(mismatch.groups.len(), 3);
    let mut model = cached_membership(&store, "frozen-generation", false);
    let ids: Vec<_> = animals::detections(&store)
        .unwrap()
        .into_iter()
        .map(|d| d.id)
        .collect();
    model.cannot_links.insert((ids[0].clone(), ids[1].clone()));
    store
        .set(
            "animal_identity_model_current",
            &serde_json::to_string(&model).unwrap(),
        )
        .unwrap();
    identity::persist(&store, &model).unwrap();
    let current = feedback::review(&store).unwrap();
    let keep = current
        .groups
        .iter()
        .position(|g| g.members.contains(&ids[0]))
        .unwrap();
    let other = current
        .groups
        .iter()
        .find(|g| g.members.contains(&ids[1]))
        .unwrap();
    let before = saved_state(&store);
    assert!(feedback::apply(&store, &edit(&current, keep, vec![other.id.clone()], None)).is_err());
    assert_eq!(saved_state(&store), before);
}

#[test]
fn mixed_late_merge_preserves_temporarily_excluded_existing_members() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    let early = frozen_subset(&store, 2);
    let edited = feedback::apply(
        &store,
        &edit(&early, 0, vec![early.groups[1].id.clone()], Some("Milo")),
    )
    .unwrap();
    let old_members = edited.groups[0].members.clone();
    let hidden = animals::detections(&store)
        .unwrap()
        .into_iter()
        .find(|d| old_members.contains(&d.id))
        .unwrap();
    library_atlas::evidence::exclude(&store, &hidden.source_id, true, "fictional exclusion")
        .unwrap();
    reveal_late(&store);
    let current = feedback::review(&store).unwrap();
    let keep = current
        .groups
        .iter()
        .position(|g| g.id == edited.groups[0].id)
        .unwrap();
    let other = current
        .groups
        .iter()
        .find(|g| g.id != edited.groups[0].id)
        .unwrap();
    assert_eq!(current.groups[keep].members.len(), 1);
    let merged = feedback::apply(
        &store,
        &edit(&current, keep, vec![other.id.clone()], Some("Milo")),
    )
    .unwrap();
    assert_eq!(merged.groups[0].members.len(), 2);
    let persisted: BTreeSet<String> =
        serde_json::from_value(saved_state(&store)["groups"][0]["members"].clone()).unwrap();
    assert!(old_members.is_subset(&persisted));
    assert_eq!(persisted.len(), 3);
    library_atlas::evidence::exclude(&store, &hidden.source_id, false, "restore fictional source")
        .unwrap();
    assert_eq!(feedback::review(&store).unwrap().groups[0].members.len(), 3);
}

#[test]
fn late_same_frame_and_species_guards_reject_without_materializing_groups() {
    for scenario in ["same_frame", "species"] {
        let temp = tempfile::tempdir().unwrap();
        let store = fixture(temp.path());
        frozen_subset(&store, 1);
        let early_detection = animals::detections(&store).unwrap().remove(0);
        let mut body = library_atlas::scouting::records(&store, "animals").unwrap()
            [&early_detection.source_id]
            .clone();
        let source = if scenario == "same_frame" {
            let mut other = body["animals"][0].clone();
            other["box"] = json!([0.6, 0.6, 0.3, 0.3]);
            body["animals"].as_array_mut().unwrap().push(other);
            early_detection.source_id
        } else {
            body["animals"][0]["species_candidates"][0]["species"] = json!("cat");
            store
                .inventory()
                .unwrap()
                .assets
                .into_iter()
                .find(|a| a.id != early_detection.source_id)
                .unwrap()
                .id
        };
        store
            .seed(
                "UPDATE observations SET body=?,status='done' WHERE stage='animals' AND asset=?",
                rusqlite::params![body.to_string(), source],
            )
            .unwrap();
        let current = feedback::review(&store).unwrap();
        assert_eq!(current.groups.len(), 2);
        assert_eq!(current.supplemental_observations, 1);
        let before = saved_state(&store);
        assert!(
            feedback::apply(
                &store,
                &edit(&current, 0, vec![current.groups[1].id.clone()], None)
            )
            .is_err(),
            "{scenario}"
        );
        assert_eq!(saved_state(&store), before);
    }
}

#[test]
fn divergent_valid_model_constraints_do_not_form_an_uneditable_supplemental_group() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    frozen_subset(&store, 0);
    reveal_late(&store);
    let base = cached_membership(&store, "fixture-generation", true);
    let mut current = cached_membership(&store, "fixture-generation", false);
    let ids: Vec<_> = animals::detections(&store)
        .unwrap()
        .into_iter()
        .map(|d| d.id)
        .collect();
    current
        .cannot_links
        .insert((ids[0].clone(), ids[1].clone()));
    identity::persist(&store, &current).unwrap();
    store
        .set(
            "animal_identity_model_current",
            &serde_json::to_string(&base).unwrap(),
        )
        .unwrap();
    let review = feedback::review(&store).unwrap();
    assert_eq!(review.groups.len(), 3);
    assert!(review.groups.iter().all(|g| g.members.len() == 1));
    feedback::apply(
        &store,
        &edit(&review, 0, vec![], Some("Name is still allowed")),
    )
    .unwrap();
}

#[test]
fn detection_review_names_merges_revision_guards_and_undo_are_durable() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    assert!(!feedback::review(&store).unwrap().ready);
    let result = feedback::prepare(&store, &temp.path().join("missing-native"), 90).unwrap();
    assert_eq!(result["ready"], true);
    let original = feedback::review(&store).unwrap();
    assert_eq!(original.groups.len(), 3);
    let request = edit(
        &original,
        0,
        vec![original.groups[1].id.clone()],
        Some("Milo"),
    );
    let edited = feedback::apply(&store, &request).unwrap();
    assert_eq!(edited.groups.len(), 2);
    assert_eq!(edited.groups[0].label.as_deref(), Some("Milo"));
    assert_eq!(edited.groups[0].members.len(), 2);
    assert!(edited.can_undo);
    assert!(feedback::apply(&store, &request).is_err());
    let undone = feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: edited.revision,
        },
    )
    .unwrap();
    assert_eq!(undone.groups.len(), 3);
    assert!(undone.groups.iter().all(|g| g.label.is_none()));
    assert!(!undone.can_undo);
    assert_ne!(undone.revision, original.revision);
    drop(store);
    let reopened = Store::open(&temp.path().join("run")).unwrap();
    assert_eq!(
        feedback::review(&reopened).unwrap().revision,
        undone.revision
    );
}

#[test]
fn distinct_regions_in_one_source_cannot_be_merged_even_before_scene_inference() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    let asset = store.inventory().unwrap().assets[0].id.clone();
    let mut body = library_atlas::scouting::records(&store, "animals").unwrap()[&asset].clone();
    let mut other = body["animals"][0].clone();
    other["box"] = json!([0.6, 0.6, 0.3, 0.3]);
    body["animals"].as_array_mut().unwrap().push(other);
    store
        .seed(
            "UPDATE observations SET body=? WHERE asset=?",
            rusqlite::params![body.to_string(), asset],
        )
        .unwrap();
    feedback::prepare(&store, &temp.path().join("missing"), 90).unwrap();
    let review = feedback::review(&store).unwrap();
    let ids: BTreeSet<_> = animals::detections(&store)
        .unwrap()
        .iter()
        .filter(|d| d.source_id == asset)
        .map(|d| d.id.clone())
        .collect();
    let groups: Vec<_> = review
        .groups
        .iter()
        .enumerate()
        .filter(|(_, g)| !g.members.is_disjoint(&ids))
        .collect();
    assert!(
        feedback::apply(
            &store,
            &edit(&review, groups[0].0, vec![groups[1].1.id.clone()], None)
        )
        .is_err()
    );
    assert_eq!(feedback::review(&store).unwrap().revision, review.revision);
}

#[test]
fn cached_preview_embeddings_recover_without_inference_or_budget_refill() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    configure(&store, temp.path());
    let worker = temp.path().join("worker.py");
    executable(
        &worker,
        r#"#!/usr/bin/python3
import json,sys
from pathlib import Path
print(json.dumps({'ready':'atlas-native-v4'}),flush=True)
for line in sys.stdin:
 r=json.loads(line);assert r['operation']=='animal-embed'
 with open(__file__+'.calls','a') as f:f.write(r['source_hash']+'\n')
 print(json.dumps({'status':'complete','schema_version':'animal-embedding-coreml-1','generation':r['animal_generation'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','embeddings':[dict(r['regions'][0],vector=[1,0])]}),flush=True)
"#,
    );
    feedback::prepare(&store, &worker, 90).unwrap();
    let review = feedback::review(&store).unwrap();
    assert_eq!(review.groups.len(), 1);
    assert_eq!(review.embedded, 3);
    assert!(identity::current(&store).unwrap().is_none());
    assert!(store.get("animal_appearances_current").unwrap().is_none());
    assert!(store.get("visual_config").unwrap().is_none());
    assert!(
        library_atlas::prediction::jobs::ledger(&store)
            .unwrap()
            .is_none()
    );
    let rows: Vec<Appearance> =
        serde_json::from_str(&store.get("animal_review_appearances_v1").unwrap().unwrap()).unwrap();
    assert!(
        rows.iter()
            .all(|r| r.scene.status == SceneStatus::Unknown && r.scene.evidence_ids.is_empty())
    );
    let before = library_atlas::visual::elapsed_seconds(&store).unwrap();
    let mut state: Value =
        serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap();
    let ceiling = state["ceiling_seconds"].clone();
    state["ready"] = json!(false);
    store
        .set("animal-review-state-1", &state.to_string())
        .unwrap();
    fs::remove_file(&worker).unwrap();
    feedback::prepare(&store, &worker, 9000).unwrap();
    assert_eq!(feedback::review(&store).unwrap().revision, review.revision);
    assert_eq!(
        library_atlas::visual::elapsed_seconds(&store).unwrap(),
        before
    );
    let after: Value =
        serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap();
    assert_eq!(after["ceiling_seconds"], ceiling);
    assert_eq!(
        fs::read_to_string(worker.with_extension("py.calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}

#[test]
fn explicit_identity_bridge_requires_physical_members_and_preserves_cannot_links() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    feedback::prepare(&store, &temp.path().join("missing"), 90).unwrap();
    let review = feedback::review(&store).unwrap();
    let edited = feedback::apply(
        &store,
        &edit(&review, 0, vec![review.groups[1].id.clone()], Some("Milo")),
    )
    .unwrap();
    let members = &edited.groups[0].members;
    let detections = animals::detections(&store).unwrap();
    let mut policy =
        analysis_assets::provisional_policy(analysis_assets::SUPPORTED_ANIMAL_GENERATION, 2)
            .unwrap();
    policy.generation = "fixture-physical-generation".into();
    let rows: Vec<_> = detections
        .iter()
        .filter(|d| members.contains(&d.id))
        .enumerate()
        .map(|(n, d)| Appearance {
            observation_id: d.id.clone(),
            source_id: d.source_id.clone(),
            species: animals::Species::Dog,
            day: Some(format!("2024-01-0{}", n + 1)),
            generation: policy.generation.clone(),
            box_normalized: d.box_normalized,
            detection_confidence: 0.9,
            scene: SceneEvidence {
                status: SceneStatus::Unknown,
                evidence_ids: BTreeSet::new(),
                root_source_ids: BTreeSet::from([d.source_id.clone()]),
                mirror_or_uncertain_reflection: false,
            },
            vector: if n == 0 { vec![1., 0.] } else { vec![0., 1.] },
        })
        .collect();
    let unknown = identity::group(&rows, &policy, None).unwrap();
    assert!(
        feedback::bridge(&store, &unknown)
            .unwrap()
            .groups
            .is_empty()
    );
    let physical: Vec<_> = rows
        .into_iter()
        .map(|mut r| {
            r.scene.status = SceneStatus::Physical;
            r.scene.evidence_ids = BTreeSet::from(["explicit-fixture-physical-proof".into()]);
            r
        })
        .collect();
    let mut base = identity::group(&physical, &policy, None).unwrap();
    assert_eq!(base.groups.len(), 2);
    let combined = feedback::bridge(&store, &base).unwrap();
    assert_eq!(combined.groups.len(), 1);
    assert_eq!(combined.groups[0].members, *members);
    assert_eq!(
        feedback::labels(&store, &combined).unwrap()[&combined.groups[0].id],
        "Milo"
    );
    assert_eq!(combined.groups[0].predecessors.len(), 2);
    base.cannot_links.insert((
        physical[0].observation_id.clone(),
        physical[1].observation_id.clone(),
    ));
    assert_eq!(feedback::bridge(&store, &base).unwrap().groups.len(), 2);
    feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: edited.revision,
        },
    )
    .unwrap();
    assert_eq!(feedback::bridge(&store, &base).unwrap().groups.len(), 2);
    assert!(feedback::labels(&store, &base).unwrap().is_empty());
}

#[test]
fn model_regrouping_cannot_collapse_two_reviewed_animals() {
    for explicit_merge in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let store = fixture_with_animals(temp.path(), 5);
        feedback::prepare(&store, Path::new("/unavailable-fixture-worker"), 0).unwrap();
        let mut review = feedback::review(&store).unwrap();
        let initial = review.groups.clone();
        let mut expected = Vec::new();
        for (offset, label) in [(0, "Milo"), (2, "Biscuit")] {
            let group = &initial[offset];
            let keep = review.groups.iter().position(|g| g.id == group.id).unwrap();
            let mut members: BTreeSet<_> = group.members.iter().cloned().collect();
            let mut merging = Vec::new();
            if explicit_merge {
                let other = &initial[offset + 1];
                members.extend(other.members.iter().cloned());
                merging.push(other.id.clone());
            }
            review = feedback::apply(&store, &edit(&review, keep, merging, Some(label))).unwrap();
            expected.push((label, members));
        }

        let base = cached_membership(&store, "fixture-generation", true);
        assert_eq!(base.groups.len(), 1, "the model combined every appearance");
        let projected = feedback::bridge(&store, &base).unwrap();
        assert_eq!(projected.groups.len(), 3);
        let labels = feedback::labels(&store, &projected).unwrap();
        assert_eq!(labels.len(), 2);
        for (label, members) in expected {
            let group = projected
                .groups
                .iter()
                .find(|g| g.members == members)
                .unwrap();
            assert_eq!(labels[&group.id], label);
            assert_eq!(group.id.starts_with("AU"), explicit_merge);
        }
        assert_eq!(feedback::bridge(&store, &base).unwrap(), projected);
        assert_eq!(identity::current(&store).unwrap().unwrap(), base);

        feedback::apply(
            &store,
            &Feedback::Undo {
                expected_revision: feedback::review(&store).unwrap().revision,
            },
        )
        .unwrap();
        let after_undo = feedback::bridge(&store, &base).unwrap();
        assert_eq!(after_undo.groups.len(), 1);
        assert_eq!(after_undo.groups[0].members, base.groups[0].members);
        assert_eq!(feedback::labels(&store, &after_undo).unwrap().len(), 1);
    }
}

#[test]
fn empty_preview_is_ready_and_names_change_presentation_without_physical_claims() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    feedback::prepare(&store, &temp.path().join("missing"), 0).unwrap();
    let original = feedback::review(&store).unwrap();
    assert!(feedback::apply(&store, &edit(&original, 0, vec![], None)).is_err());
    let mut before = library_atlas::prediction::index::build(&store).unwrap();
    let initial = library_atlas::prediction::animal_domain::augment(&store, &mut before).unwrap();
    assert_eq!(initial.cards.len(), 3);
    feedback::apply(&store, &edit(&original, 0, vec![], Some("Milo"))).unwrap();
    let mut after = library_atlas::prediction::index::build(&store).unwrap();
    let renamed = library_atlas::prediction::animal_domain::augment(&store, &mut after).unwrap();
    let named: Vec<_> = renamed
        .cards
        .iter()
        .filter(|c| c.display_label == "Milo")
        .collect();
    assert_eq!(named.len(), 1);
    assert_eq!(
        named[0].identity_state,
        library_atlas::prediction::animal_domain::IdentityState::DetectionOnly
    );
    assert_eq!(named[0].occurrences[0].scene_status, SceneStatus::Unknown);
    assert!(renamed.predictions.is_empty());
    assert_eq!(after.entities[&named[0].subject.id].display_label, "Milo");
    assert_eq!(
        before.analytical_revision().unwrap(),
        after.analytical_revision().unwrap()
    );
    assert_eq!(after.revision, after.analytical_revision().unwrap());

    let empty = tempfile::tempdir().unwrap();
    let empty_store = fixture(empty.path());
    empty_store
        .seed("DELETE FROM observations WHERE stage='animals'", [])
        .unwrap();
    let result = feedback::prepare(&empty_store, &empty.path().join("missing"), 0).unwrap();
    assert_eq!(result["ready"], true);
    assert_eq!(result["groups"], json!([]));
    assert_eq!(result["total"], 0);
    assert!(
        library_atlas::prediction::jobs::ledger(&empty_store)
            .unwrap()
            .is_none()
    );
}

#[test]
fn feedback_history_limit_still_allows_undo_of_the_last_edit() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    feedback::prepare(&store, &temp.path().join("missing"), 0).unwrap();
    let mut saved: Value =
        serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap();
    saved["sequence"] = json!(511);
    store
        .set("animal-review-state-1", &saved.to_string())
        .unwrap();
    let before = feedback::review(&store).unwrap();
    let edited = feedback::apply(&store, &edit(&before, 0, vec![], Some("Milo"))).unwrap();
    assert!(edited.can_undo);
    assert!(feedback::apply(&store, &edit(&edited, 0, vec![], Some("Other"))).is_err());
    let undone = feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: edited.revision,
        },
    )
    .unwrap();
    assert!(undone.groups.iter().all(|g| g.label.is_none()));
    assert!(!undone.can_undo);
    assert!(feedback::apply(&store, &edit(&undone, 0, vec![], Some("Another"))).is_err());
}

#[test]
fn native_integer_boundary_coordinates_reach_preview_and_preserve_original_crop() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    configure(&store, temp.path());
    for asset in store.inventory().unwrap().assets {
        let mut body =
            library_atlas::scouting::records(&store, "animals").unwrap()[&asset.id].clone();
        body["animals"][0]["box"] = json!([0.0, 0.0, 0.5, 1.0]);
        store
            .seed(
                "UPDATE observations SET body=? WHERE asset=?",
                rusqlite::params![body.to_string(), asset.id],
            )
            .unwrap();
    }
    let worker = temp.path().join("worker.py");
    executable(
        &worker,
        r#"#!/usr/bin/python3
import json,sys
print(json.dumps({'ready':'atlas-native-v4'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 assert r['operation']=='animal-embed'
 region=r['regions'][0]
 print(json.dumps({'status':'complete','schema_version':'animal-embedding-coreml-1','generation':r['animal_generation'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','embeddings':[dict(region,box=[0,0,0.5,1],vector=[1,0])]}),flush=True)
"#,
    );
    let result = feedback::prepare(&store, &worker, 90).unwrap();
    assert_eq!(result["embedded"], 3);
    let appearances: Vec<Appearance> =
        serde_json::from_str(&store.get("animal_review_appearances_v1").unwrap().unwrap()).unwrap();
    assert!(
        appearances
            .iter()
            .all(|a| a.box_normalized == [0.0, 0.0, 0.5, 1.0])
    );
}

#[test]
fn frozen_candidate_policy_and_legacy_ready_reviews_preserve_edits_on_resume() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path());
    configure(&store, temp.path());
    let worker = temp.path().join("worker.py");
    executable(
        &worker,
        r#"#!/usr/bin/python3
import json,sys
print(json.dumps({'ready':'atlas-native-v4'}),flush=True)
vectors=[[1,0],[.8,.6],[-1,0]]
for line in sys.stdin:
 r=json.loads(line);region=r['regions'][0];vector=vectors.pop(0)
 print(json.dumps({'status':'complete','schema_version':'animal-embedding-coreml-1','generation':r['animal_generation'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','embeddings':[dict(region,vector=vector)]}),flush=True)
"#,
    );
    feedback::prepare(&store, &worker, 90).unwrap();
    let initial = feedback::review(&store).unwrap();
    assert_eq!(initial.groups.len(), 2);
    assert_eq!(
        initial.groups[0].grouping_basis.as_deref(),
        Some("appearance_candidate")
    );
    assert!(identity::current(&store).unwrap().is_none());
    let mut saved: Value =
        serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap();
    assert_eq!(saved["grouping"]["version"], "animal-preview-candidates-2");
    saved["ready"] = json!(false);
    store
        .set("animal-review-state-1", &saved.to_string())
        .unwrap();
    let mut config: Value = serde_json::from_str(
        &store
            .get("animal_prepared_configuration_v1")
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    config["policy"]["uncertain_cosine"] = json!(0.85);
    store
        .set("animal_prepared_configuration_v1", &config.to_string())
        .unwrap();
    fs::remove_file(&worker).unwrap();
    feedback::prepare(&store, &worker, 9000).unwrap();
    assert_eq!(
        feedback::review(&store).unwrap().revision,
        initial.revision,
        "An interrupted preview changed its frozen candidate policy"
    );
    let edited = feedback::apply(
        &store,
        &edit(
            &initial,
            0,
            vec![initial.groups[1].id.clone()],
            Some("Milo"),
        ),
    )
    .unwrap();
    assert_eq!(
        edited.groups[0].grouping_basis.as_deref(),
        Some("participant_assertion")
    );
    feedback::prepare(&store, &worker, 9000).unwrap();
    assert_eq!(feedback::review(&store).unwrap().revision, edited.revision);
    // Existing v1 snapshots keep their JSON shape, groups, labels and revisions.
    let mut legacy: Value =
        serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("grouping");
    legacy
        .as_object_mut()
        .unwrap()
        .remove("appearance_neighbors");
    let original = legacy.to_string();
    store.set("animal-review-state-1", &original).unwrap();
    let before = feedback::review(&store).unwrap();
    assert!(
        before
            .groups
            .iter()
            .all(|g| g.grouping_basis.is_none() && g.suggested_groups.is_empty())
    );
    feedback::prepare(&store, &worker, 9000).unwrap();
    assert_eq!(
        store.get("animal-review-state-1").unwrap().unwrap(),
        original
    );
    assert_eq!(feedback::review(&store).unwrap().revision, before.revision);
    assert_eq!(before.groups[0].label.as_deref(), Some("Milo"));
}

#[test]
fn large_review_keeps_all_groups_and_fetches_omitted_thumbnails_on_demand() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture_with_animals(temp.path(), 210);
    let thumbnail = "J".repeat(32 * 1024);
    store.seed(
        "UPDATE observations SET body=json_set(body,'$.animals[0].thumbnail',?) WHERE stage='animals'",
        [&thumbnail],
    ).unwrap();
    feedback::prepare(&store, Path::new("/unavailable-fixture-worker"), 0).unwrap();
    let view = cli::dispatch(&store, cli::AnimalCommand::AnimalReview).unwrap();
    let groups = view["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 210);
    let inline_bytes: usize = groups
        .iter()
        .flat_map(|g| g["thumbnails"].as_array().unwrap())
        .map(|v| v.as_str().unwrap().len())
        .sum();
    assert!(inline_bytes > 0 && inline_bytes <= 6 * 1024 * 1024);
    let lazy = groups
        .iter()
        .find(|g| g["thumbnail_sources"].is_array())
        .unwrap();
    assert!(lazy["thumbnails"].as_array().unwrap().is_empty());
    let images = cli::dispatch(
        &store,
        cli::AnimalCommand::AnimalReviewThumbnails {
            json: lazy["thumbnail_sources"].to_string(),
        },
    )
    .unwrap();
    assert_eq!(images["thumbnails"][0], thumbnail);
}
