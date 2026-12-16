mod support;
use support::FixtureStore;

use library_atlas::{model::digest, profile, scouting, store::Store};
use serde_json::json;

fn face(store: &Store, asset: &str, vector: &[f64]) {
    let body = json!({"faces":[{"box":[0.1,0.2,0.3,0.4],"detection_confidence":0.99,"embedding":vector,"thumbnail":""}]});
    store.seed("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','test','done',?,1)",rusqlite::params![digest(asset.as_bytes()),asset,body.to_string()]).unwrap();
}

#[test]
fn identity_feedback_is_reversible_and_same_names_do_not_merge() {
    let d = tempfile::tempdir().unwrap();
    let store = Store::open(d.path()).unwrap();
    face(&store, "A1", &[1.0, 0.0]);
    face(&store, "A2", &[0.99, 0.1]);
    face(&store, "A3", &[0.0, 1.0]);
    let people = scouting::people(&store).unwrap();
    assert_eq!(people.len(), 2);
    let left = people[0].id.clone();
    let right = people[1].id.clone();
    let original = profile::revision(&store).unwrap();
    scouting::feedback(&store, "name", json!({"person":left,"label":"Same"})).unwrap();
    scouting::feedback(&store, "name", json!({"person":right,"label":"Same"})).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 2);
    scouting::feedback(&store, "merge", json!({"keep":left,"remove":right})).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 1);
    assert_ne!(original, profile::revision(&store).unwrap());
    scouting::feedback(&store, "undo", json!({"seq":3})).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 2);
    let group = scouting::people(&store)
        .unwrap()
        .into_iter()
        .find(|p| p.faces.len() == 2)
        .unwrap();
    scouting::feedback(&store, "split", json!({"face":group.faces[0].id})).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 3);
}

#[test]
fn zero_vectors_do_not_establish_identity_and_parallel_writes_are_blocked() {
    assert_eq!(scouting::cosine(&[0.0, 0.0], &[1.0, 0.0]), -1.0);
    let d = tempfile::tempdir().unwrap();
    let store = Store::open(d.path()).unwrap();
    assert!(Store::open(d.path()).is_err());
    drop(store);
    assert!(Store::open(d.path()).is_ok());
}

#[test]
fn rejected_matches_follow_faces_through_names_splits_merges_and_undo() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    face(&store, "A1", &[1.0, 0.0, 0.0]);
    face(&store, "A2", &[0.99, 0.1, 0.0]);
    face(&store, "B", &[0.0, 1.0, 0.0]);
    face(&store, "C", &[0.0, 0.0, 1.0]);
    let groups = scouting::people(&store).unwrap();
    let a = groups.iter().find(|p| p.faces.len() == 2).unwrap();
    let b = groups.iter().find(|p| p.faces[0].asset == "B").unwrap();
    let c = groups.iter().find(|p| p.faces[0].asset == "C").unwrap();
    scouting::feedback(
        &store,
        "reject",
        json!({"left":a.id,"right":b.id,"left_faces":[],"right_faces":[]}),
    )
    .unwrap();
    // Caller-provided face lists cannot weaken the saved decision.
    scouting::feedback(&store, "name", json!({"person":a.id,"label":"Same"})).unwrap();
    scouting::feedback(&store, "name", json!({"person":b.id,"label":"Same"})).unwrap();
    assert!(scouting::feedback(&store, "merge", json!({"keep":a.id,"remove":b.id})).is_err());
    scouting::feedback(&store, "merge", json!({"keep":c.id,"remove":b.id})).unwrap();
    assert!(scouting::feedback(&store, "merge", json!({"keep":a.id,"remove":c.id})).is_err());
    scouting::feedback(&store, "split", json!({"face":a.faces[0].id})).unwrap();
    let groups = scouting::people(&store).unwrap();
    let split = groups
        .iter()
        .find(|p| p.faces.iter().any(|f| f.id == a.faces[0].id))
        .unwrap();
    assert!(split.different_from.contains(&c.id));
    assert!(scouting::feedback(&store, "merge", json!({"keep":c.id,"remove":split.id})).is_err());
    scouting::feedback(&store, "undo", json!({"seq":1})).unwrap();
    assert!(
        scouting::people(&store)
            .unwrap()
            .iter()
            .all(|p| p.different_from.is_empty())
    );
    scouting::feedback(&store, "merge", json!({"keep":a.id,"remove":c.id})).unwrap();
}

#[test]
fn undoing_a_split_preserves_later_rejections_and_new_faces_do_not_erase_them() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    face(&store, "A", &[1.0, 0.0]);
    face(&store, "B", &[0.99, 0.1]);
    let base = scouting::people(&store).unwrap().remove(0);
    scouting::feedback(&store, "split", json!({"face":base.faces[0].id})).unwrap();
    let groups = scouting::people(&store).unwrap();
    scouting::feedback(
        &store,
        "reject",
        json!({"left":groups[0].id,"right":groups[1].id}),
    )
    .unwrap();
    scouting::feedback(&store, "undo", json!({"seq":1})).unwrap();
    let groups = scouting::people(&store).unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].different_from, vec![groups[1].id.clone()]);
    assert_eq!(
        serde_json::to_value(&groups).unwrap(),
        serde_json::to_value(scouting::people(&store).unwrap()).unwrap()
    );
    let kept = groups[0].id.clone();
    let rejected = groups[1].id.clone();
    face(&store, "C", &[1.0, 0.0]);
    let groups = scouting::people(&store).unwrap();
    assert_eq!(
        groups.len(),
        3,
        "Ambiguous new evidence does not bridge a rejected match"
    );
    assert_eq!(groups.iter().map(|p| p.faces.len()).sum::<usize>(), 3);
    assert!(scouting::feedback(&store, "merge", json!({"keep":kept,"remove":rejected})).is_err());
    scouting::feedback(&store, "undo", json!({"seq":2})).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 1);
}

#[test]
fn cli_help_is_available_without_opening_a_workspace() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Library Atlas"));
}

#[test]
fn concurrent_first_opens_preserve_one_durable_run_identity() {
    use std::sync::{Arc, Barrier};
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("new-run");
    let barrier = Arc::new(Barrier::new(12));
    let handles: Vec<_> = (0..12)
        .map(|_| {
            let barrier = barrier.clone();
            let root = root.clone();
            std::thread::spawn(move || {
                barrier.wait();
                Store::open(&root).ok().map(|store| store.run_id.clone())
            })
        })
        .collect();
    let opened: Vec<_> = handles
        .into_iter()
        .filter_map(|h| h.join().unwrap())
        .collect();
    assert!(!opened.is_empty());
    let reopened = Store::open(&root).unwrap();
    assert!(opened.iter().all(|id| id == &reopened.run_id));
}

#[test]
fn visual_multi_merge_is_one_undoable_edit_and_preserves_frozen_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    for (id, vector) in [
        ("A", [1.0, 0.0, 0.0]),
        ("B", [0.0, 1.0, 0.0]),
        ("C", [0.0, 0.0, 1.0]),
    ] {
        face(&store, id, &vector);
    }
    let groups = scouting::people(&store).unwrap();
    let original_faces: usize = groups.iter().map(|p| p.faces.len()).sum();
    scouting::feedback(&store, "owner", json!({"person":groups[1].id})).unwrap();
    store
        .set("visual_sample", "unchanged-frozen-selection")
        .unwrap();
    scouting::feedback(
        &store,
        "merge_many",
        json!({"keep":groups[0].id,"remove":[groups[1].id,groups[2].id],"label":"Avery"}),
    )
    .unwrap();
    let merged = scouting::people(&store).unwrap();
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].id, groups[0].id);
    assert_eq!(merged[0].faces.len(), original_faces);
    assert_eq!(merged[0].label.as_deref(), Some("Avery"));
    assert!(merged[0].owner);
    assert_eq!(
        store.get("visual_sample").unwrap().as_deref(),
        Some("unchanged-frozen-selection")
    );
    let edits: i64 = store
        .snapshot()
        .unwrap()
        .query_row("SELECT count(*) FROM feedback", [], |r| r.get(0))
        .unwrap();
    assert_eq!(edits, 2);
    scouting::undo_last(&store).unwrap();
    let restored = scouting::people(&store).unwrap();
    assert_eq!(restored.len(), 3);
    assert!(restored.iter().all(|p| p.label.is_none()));
    assert_eq!(restored.iter().find(|p| p.owner).unwrap().id, groups[1].id);
    assert_eq!(scouting::faces(&store).unwrap().len(), original_faces);
}

#[test]
fn multi_merge_rejects_conflicts_between_any_selected_groups_without_partial_changes() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    for (id, vector) in [
        ("A", [1.0, 0.0, 0.0]),
        ("B", [0.0, 1.0, 0.0]),
        ("C", [0.0, 0.0, 1.0]),
    ] {
        face(&store, id, &vector);
    }
    let groups = scouting::people(&store).unwrap();
    scouting::feedback(
        &store,
        "reject",
        json!({"left":groups[1].id,"right":groups[2].id}),
    )
    .unwrap();
    let before = serde_json::to_value(scouting::people(&store).unwrap()).unwrap();
    for remove in [
        json!([groups[1].id, groups[2].id]),
        json!([groups[1].id, "missing"]),
        json!([groups[1].id, groups[1].id]),
        json!([groups[0].id]),
        json!([]),
    ] {
        assert!(
            scouting::feedback(
                &store,
                "merge_many",
                json!({"keep":groups[0].id,"remove":remove})
            )
            .is_err()
        );
        assert_eq!(
            serde_json::to_value(scouting::people(&store).unwrap()).unwrap(),
            before
        );
    }
    let edits: i64 = store
        .snapshot()
        .unwrap()
        .query_row("SELECT count(*) FROM feedback", [], |r| r.get(0))
        .unwrap();
    assert_eq!(edits, 1);
}

#[test]
fn suggested_groups_are_read_only_ranked_and_respect_rejections_and_exclusions() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    face(&store, "A", &[1.0, 0.0]);
    face(&store, "B", &[0.5, 0.8660254]);
    face(&store, "C", &[-0.5, 0.8660254]);
    let groups = scouting::people(&store).unwrap();
    let id = |asset: &str| {
        groups
            .iter()
            .find(|p| p.faces[0].asset == asset)
            .unwrap()
            .id
            .clone()
    };
    let suggestions = scouting::merge_suggestions(&store, &id("B")).unwrap();
    assert_eq!(suggestions["suggestions"].as_array().unwrap().len(), 2);
    assert!(store.get("identity_v2_history").unwrap().is_none());
    assert_eq!(scouting::people(&store).unwrap().len(), 3);
    scouting::feedback(&store, "reject", json!({"left":id("A"),"right":id("B")})).unwrap();
    let suggestions = scouting::merge_suggestions(&store, &id("B")).unwrap();
    assert_eq!(suggestions["suggestions"].as_array().unwrap().len(), 1);
    assert_eq!(suggestions["suggestions"][0]["person_id"], id("C"));
    store
        .seed("INSERT INTO exclusions VALUES('C',1,'test')", [])
        .unwrap();
    assert!(
        scouting::merge_suggestions(&store, &id("B")).unwrap()["suggestions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn hidden_people_stay_out_of_review_and_suggestions_until_undone() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    face(&store, "A", &[1.0, 0.0]);
    face(&store, "B", &[0.5, 0.8660254]);
    let people = scouting::people(&store).unwrap();
    let a = people.iter().find(|p| p.faces[0].asset == "A").unwrap();
    let b = people.iter().find(|p| p.faces[0].asset == "B").unwrap();
    let a_id = a.id.clone();
    let b_id = b.id.clone();
    scouting::feedback(&store, "name", json!({"person":a_id,"label":"Avery"})).unwrap();
    store
        .set("visual_sample", "unchanged frozen selection")
        .unwrap();
    let count: i64 = store
        .snapshot()
        .unwrap()
        .query_row("SELECT count(*) FROM observations", [], |r| r.get(0))
        .unwrap();
    scouting::feedback(
        &store,
        "hide",
        json!({"person":a_id,"faces":[b.faces[0].id]}),
    )
    .unwrap();
    assert_eq!(
        scouting::people(&store)
            .unwrap()
            .iter()
            .map(|p| p.id.clone())
            .collect::<Vec<_>>(),
        vec![b_id.clone()]
    );
    assert!(
        scouting::merge_suggestions(&store, &b_id).unwrap()["suggestions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(scouting::merge_suggestions(&store, &a_id).is_err());
    assert!(scouting::feedback(&store, "merge", json!({"keep":b_id,"remove":a_id})).is_err());
    assert!(scouting::feedback(&store, "hide", json!({"person":"missing"})).is_err());
    assert_eq!(
        store.get("visual_sample").unwrap().unwrap(),
        "unchanged frozen selection"
    );
    assert_eq!(
        store
            .snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM observations", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        count
    );
    drop(store);
    let store = Store::open(root.path()).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 1);
    scouting::undo_last(&store).unwrap();
    let restored = scouting::people(&store).unwrap();
    assert_eq!(restored.len(), 2);
    assert_eq!(
        restored
            .iter()
            .find(|p| p.id == a_id)
            .unwrap()
            .label
            .as_deref(),
        Some("Avery")
    );
    assert_eq!(
        scouting::merge_suggestions(&store, &b_id).unwrap()["suggestions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn hiding_follows_faces_when_earlier_grouping_is_undone_or_new_faces_arrive() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    face(&store, "A", &[1.0, 0.0, 0.0]);
    face(&store, "B", &[0.0, 1.0, 0.0]);
    face(&store, "C", &[0.0, 0.0, 1.0]);
    let groups = scouting::people(&store).unwrap();
    let id = |asset: &str| {
        groups
            .iter()
            .find(|p| p.faces[0].asset == asset)
            .unwrap()
            .id
            .clone()
    };
    scouting::feedback(&store, "merge", json!({"keep":id("A"),"remove":id("B")})).unwrap();
    scouting::feedback(&store, "hide", json!({"person":id("A")})).unwrap();
    scouting::feedback(&store, "undo", json!({"seq":1})).unwrap();
    face(&store, "A-new", &[1.0, 0.0, 0.0]);
    let visible = scouting::people(&store).unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, id("C"));
    scouting::feedback(&store, "undo", json!({"seq":2})).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 3);
    assert_eq!(scouting::faces(&store).unwrap().len(), 4);
}

fn tagged_inventory(store: &Store, tags: &[(&str, &[&str])]) {
    use library_atlas::model::{Asset, Coverage, Inventory, Metadata};
    let assets = tags
        .iter()
        .map(|(id, names)| {
            let mut metadata = Metadata::default();
            for name in *names {
                metadata.add("sidecar", "people_tag", *name);
            }
            Asset {
                id: (*id).into(),
                kind: "still".into(),
                copies: vec![],
                metadata,
                capture_day: None,
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "unknown".into(),
            }
        })
        .collect();
    let inventory = Inventory {
        format: library_atlas::model::FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "tagged".into(),
        complete: true,
        coverage: Coverage::default(),
        assets,
        issues: vec![],
    };
    store
        .seed(
            "INSERT INTO snapshots VALUES('tagged',?)",
            [serde_json::to_string(&inventory).unwrap()],
        )
        .unwrap();
    store.set("inventory", "tagged").unwrap();
}

#[test]
fn google_photos_tags_suggest_names_and_rank_same_name_groups_first() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    // Two dissimilar groups both tagged Alex on single-face photos, and one
    // group whose only tag is on a photo that also names someone else.
    face(&store, "A", &[1.0, 0.0, 0.0]);
    face(&store, "B", &[0.0, 1.0, 0.0]);
    face(&store, "C", &[0.0, 0.0, 1.0]);
    tagged_inventory(
        &store,
        &[("A", &["Alex"]), ("B", &["Alex"]), ("C", &["Sam", "Alex"])],
    );
    let groups = scouting::people(&store).unwrap();
    let id = |asset: &str| {
        groups
            .iter()
            .find(|p| p.faces[0].asset == asset)
            .unwrap()
            .id
            .clone()
    };
    let names = scouting::tag_suggestions(&store, &groups).unwrap();
    assert_eq!(names.get(&id("A")).map(String::as_str), Some("Alex"));
    assert_eq!(names.get(&id("B")).map(String::as_str), Some("Alex"));
    // One photo with two tags is not enough to name a group.
    assert!(!names.contains_key(&id("C")));
    let review = scouting::people_for_review(&store).unwrap();
    let row = review
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id("A"))
        .unwrap();
    assert_eq!(row["suggested_name"], "Alex");
    // The card says one more group carries this name.
    assert_eq!(row["same_name_groups"], 1);
    // Orthogonal embeddings never pass the similarity floor, but the shared
    // Google Photos name still proposes the merge, first.
    let suggestions = scouting::merge_suggestions(&store, &id("A")).unwrap();
    assert_eq!(suggestions["suggestions"][0]["person_id"], id("B"));
    assert_eq!(
        suggestions["suggestions"][0]["same_google_photos_name"],
        true
    );
    assert_eq!(suggestions["suggestions"].as_array().unwrap().len(), 1);
}

#[test]
fn one_stray_single_face_tag_does_not_outvote_the_groups_common_tag() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    for asset in ["P1", "P2", "P3", "P4"] {
        face(&store, asset, &[1.0, 0.0, 0.0]);
    }
    tagged_inventory(
        &store,
        &[
            ("P1", &["Alex", "Mum"]),
            ("P2", &["Alex", "Dev"]),
            ("P3", &["Alex", "Sam"]),
            ("P4", &["Sam"]),
        ],
    );
    let groups = scouting::people(&store).unwrap();
    assert_eq!(groups.len(), 1);
    let names = scouting::tag_suggestions(&store, &groups).unwrap();
    assert_eq!(names.get(&groups[0].id).map(String::as_str), Some("Alex"));
}
