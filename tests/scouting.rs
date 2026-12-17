mod support;
use support::FixtureStore;

use library_atlas::{model::digest, profile, scouting, store::Store};
use serde_json::{Value, json};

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

#[test]
fn shared_names_cannot_crowd_out_a_strong_visual_match() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    // Two faces cluster together. The third resembles only one of them.
    for (id, angle) in [("A1", 0.0_f64), ("A2", 45.0), ("B", 98.0)] {
        let mut vector = [0.0; 14];
        (vector[0], vector[1]) = (angle.to_radians().cos(), angle.to_radians().sin());
        face(&store, id, &vector);
    }
    let others: Vec<_> = (2..14).map(|i| format!("other-{i}")).collect();
    for (i, id) in others.iter().enumerate() {
        let mut vector = [0.0; 14];
        vector[i + 2] = 1.0;
        face(&store, id, &vector);
    }
    let tags: Vec<_> = ["A1", "A2"]
        .into_iter()
        .chain(others.iter().map(String::as_str))
        .map(|id| (id, &["Alex"][..]))
        .collect();
    tagged_inventory(&store, &tags);
    let groups = scouting::people(&store).unwrap();
    let primary = groups.iter().find(|p| p.faces.len() == 2).unwrap();
    let similar = groups.iter().find(|p| p.faces[0].asset == "B").unwrap();
    let response = scouting::merge_suggestions(&store, &primary.id).unwrap();
    let suggestions = response["suggestions"].as_array().unwrap();
    assert_eq!(suggestions.len(), 13);
    assert_eq!(suggestions[0]["person_id"], similar.id);
    assert_eq!(suggestions[0]["strong"], true);
    assert!(
        suggestions[1..]
            .iter()
            .all(|row| row["same_google_photos_name"] == true)
    );
}

#[test]
fn likely_matches_respect_shared_photos_and_explicit_separation() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let f = json!({"box":[0.1,0.2,0.3,0.4],"detection_confidence":0.99,"embedding":[1.0,0.0],"thumbnail":""});
    let mut g = f.clone();
    g["box"] = json!([0.6, 0.2, 0.3, 0.4]);
    let body = json!({"faces":[f,g]});
    store.seed("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','test','done',?,1)",rusqlite::params![digest(b"pair"),"pair",body.to_string()]).unwrap();
    face(&store, "another", &[1.0, 0.0]);
    let groups = scouting::people(&store).unwrap();
    let group = groups.iter().find(|p| p.faces.len() == 2).unwrap();
    let suggestions =
        || scouting::merge_suggestions(&store, &group.id).unwrap()["suggestions"].clone();
    assert_eq!(suggestions().as_array().unwrap().len(), 1);
    assert_ne!(suggestions()[0]["strong"], true);
    let another = group.faces.iter().find(|f| f.asset == "another").unwrap();
    scouting::feedback(&store, "split", json!({"face":another.id})).unwrap();
    let candidates = suggestions();
    assert_eq!(candidates.as_array().unwrap().len(), 2);
    assert!(
        candidates
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["strong"] != true)
    );
}

#[test]
fn separated_faces_stay_out_of_likely_matches_through_merges_and_undo() {
    for keep_split in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        face(&store, "a", &[1., 0.]);
        face(&store, "b", &[1., 0.]);
        face(&store, "c", &[0., 1.]);
        let groups = scouting::people(&store).unwrap();
        let original = groups.iter().find(|p| p.faces.len() == 2).unwrap();
        let other = groups.iter().find(|p| p.faces.len() == 1).unwrap();
        let candidates =
            || scouting::merge_suggestions(&store, &original.id).unwrap()["suggestions"].clone();
        scouting::feedback(&store, "split", json!({"face":original.faces[1].id})).unwrap();
        let split = candidates()[0]["person_id"].as_str().unwrap().to_owned();
        let (keep, remove) = if keep_split {
            (&split, &other.id)
        } else {
            (&other.id, &split)
        };
        scouting::feedback(
            &store,
            "review_person",
            json!({"keep":keep,"remove":[remove],"label":"Joe"}),
        )
        .unwrap();
        let pair = &candidates()[0];
        assert_eq!(pair["person_id"], *keep);
        assert_ne!(pair["strong"], true);
        assert_ne!(
            scouting::merge_suggestions(&store, keep).unwrap()["suggestions"][0]["strong"],
            true
        );
        scouting::undo_last(&store).unwrap();
        assert_ne!(candidates()[0]["strong"], true);
        scouting::undo_last(&store).unwrap();
        assert!(candidates().as_array().unwrap().is_empty());
    }
}

#[test]
fn low_quality_faces_cannot_make_a_match_likely() {
    for quality in [json!({"pixels":22.}), json!({"sharpness":5.})] {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        face(&store, "a", &[1., 0.]);
        face(&store, "b", &[0., 1.]);
        let mut f = json!({"box":[0.1,0.2,0.3,0.4],"detection_confidence":0.99,"embedding":[1.,1.],"thumbnail":""});
        f.as_object_mut()
            .unwrap()
            .extend(quality.as_object().unwrap().clone());
        store.seed("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','test','done',?,1)",rusqlite::params![digest(b"poor"),"poor",json!({"faces":[f]}).to_string()]).unwrap();
        let groups = scouting::people(&store).unwrap();
        assert_eq!(groups.len(), 2);
        for group in groups {
            let response = scouting::merge_suggestions(&store, &group.id).unwrap();
            assert_eq!(response["suggestions"].as_array().unwrap().len(), 1);
            assert_ne!(response["suggestions"][0]["strong"], true);
        }
    }
}

#[test]
fn stale_undo_reports_a_changed_review_even_if_another_client_emptied_the_history() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    face(&store, "a", &[1., 0.]);
    let person = scouting::people(&store).unwrap()[0].id.clone();
    scouting::feedback(&store, "owner", json!({"person":person})).unwrap();
    let revision = scouting::review_groups(&store, true).unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    scouting::undo_last(&store).unwrap();
    let error = scouting::undo_last_checked(&store, Some(revision)).unwrap_err();
    assert!(error.to_string().contains("People changed."), "{error}");
    assert!(!scouting::people(&store).unwrap()[0].owner);
}

#[test]
fn one_review_separates_names_merges_rejects_and_undoes_after_reopening() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).unwrap();
    for asset in ["a", "b", "c"] {
        face(&store, asset, &[1., 0., 0.]);
    }
    face(&store, "y", &[0., 1., 0.]);
    face(&store, "z", &[0., 0., 1.]);
    let initial = scouting::people(&store).unwrap();
    let main = &initial[0];
    let before = scouting::review_groups(&store, true).unwrap();
    let cut = [&main.faces[0].id, &main.faces[1].id];
    let merging = &initial[1].id;
    let dismissed = &initial[2].id;
    for invalid in [
        json!(["unknown"]),
        json!([cut[0], cut[0]]),
        json!([cut[0], cut[1], main.faces[2].id]),
        json!([initial[1].faces[0].id]),
    ] {
        assert!(scouting::feedback(&store,"review_person",json!({"keep":main.id,"remove":[],"label":"Invalid","separate":invalid,"expected_revision":before["revision"]})).is_err());
        assert_eq!(scouting::review_groups(&store, true).unwrap(), before);
    }
    let edit = json!({"keep":main.id,"remove":[merging],"label":"Alex","owner":true,
        "separate":cut,"dismissed":[dismissed],"expected_revision":before["revision"]});
    scouting::feedback(&store, "review_person", edit.clone()).unwrap();
    assert!(scouting::feedback(&store, "review_person", edit).is_err());
    drop(store);
    let store = Store::open(temp.path()).unwrap();
    let after = scouting::people(&store).unwrap();
    let owner = after.iter().find(|p| p.owner).unwrap();
    assert_eq!(owner.label.as_deref(), Some("Alex"));
    assert_eq!(owner.faces.len(), 2);
    assert_eq!(owner.different_from, vec![dismissed.clone()]);
    for id in cut {
        let p = after.iter().find(|p| p.faces[0].id == *id).unwrap();
        assert!(!p.owner && p.label.is_none() && p.different_from.is_empty());
        assert_eq!(p.faces.len(), 1);
    }
    let ranking = scouting::merge_suggestions(&store, &main.id).unwrap();
    assert_eq!(
        ranking["revision"],
        scouting::review_groups(&store, true).unwrap()["revision"]
    );
    assert!(
        ranking["ranked"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["strong"] != true && r["person_id"] != *dismissed)
    );
    scouting::undo_last(&store).unwrap();
    assert_eq!(
        scouting::review_groups(&store, true).unwrap()["groups"],
        before["groups"]
    );
}

#[test]
fn hiding_a_face_does_not_turn_a_shared_photo_into_single_face_evidence() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let faces = json!({"faces":[{"box":[0.1,0.1,0.2,0.2],"embedding":[1.,0.]},{"box":[0.5,0.5,0.2,0.2],"embedding":[0.,1.]}]});
    store.seed("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES('pair','pair','faces','test','done',?,1)",rusqlite::params![faces.to_string()]).unwrap();
    face(&store, "other", &[-1., 0.]);
    tagged_inventory(&store, &[("pair", &["Alex"]), ("other", &["Alex"])]);
    let people = scouting::people(&store).unwrap();
    let pair: Vec<_> = people
        .iter()
        .filter(|p| p.faces[0].asset == "pair")
        .collect();
    scouting::feedback(&store, "hide", json!({"person":pair[0].id})).unwrap();
    let visible = scouting::people(&store).unwrap();
    assert!(
        !scouting::tag_suggestions(&store, &visible)
            .unwrap()
            .contains_key(&pair[1].id)
    );
    assert!(
        scouting::merge_suggestions(&store, &pair[1].id).unwrap()["suggestions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let other = visible
        .iter()
        .find(|p| p.faces[0].asset == "other")
        .unwrap();
    scouting::feedback(
        &store,
        "review_person",
        json!({"keep":pair[1].id,"remove":[],"dismissed":[other.id]}),
    )
    .unwrap();
    assert_eq!(scouting::people(&store).unwrap()[0].different_from.len(), 1);
}

#[test]
fn compact_gallery_fetches_only_requested_faces_and_ranks_the_draft_revision() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).unwrap();
    for (key, angle) in [("a", 0_f64), ("b", 45.), ("c", 98.)] {
        let theta = angle.to_radians();
        face(&store, key, &[theta.cos(), theta.sin()]);
    }
    let full = scouting::review_groups(&store, true).unwrap();
    let compact = scouting::review_snapshot(&store, true, true).unwrap();
    assert_eq!(compact["revision"], full["revision"]);
    assert_eq!(compact["compact"], true);
    let groups = scouting::people(&store).unwrap();
    let primary = groups.iter().find(|p| p.faces.len() == 2).unwrap();
    let b = primary.faces.iter().find(|f| f.asset == "b").unwrap();
    let crops = scouting::review_thumbnails(
        &store,
        std::collections::BTreeMap::from([
            (b.id.clone(), b.asset.clone()),
            ("wrong".into(), b.asset.clone()),
        ]),
    )
    .unwrap();
    assert_eq!(crops.len(), 1);
    assert!(crops.contains_key(&b.id));
    let expected = compact["revision"].as_str();
    let matches =
        |cuts: &[String]| scouting::suggestions_for_review(&store, &primary.id, expected, cuts);
    assert_eq!(matches(&[]).unwrap()["ranked"][0]["strong"], true);
    let pending = matches(std::slice::from_ref(&b.id)).unwrap();
    assert_ne!(pending["ranked"][0]["strong"], true);
    assert_ne!(pending["ranked"][0]["reference_face"], b.id);
    assert_eq!(scouting::review_groups(&store, true).unwrap(), full);
    scouting::feedback(&store, "split", json!({"face":b.id})).unwrap();
    assert!(matches(&[]).is_err());
}

#[test]
fn draft_separation_rebuilds_conflicts_before_ranking_and_saving() {
    for remove_rejected_face in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(temp.path()).unwrap();
        face(&store, "a", &[1., 0., 0.]);
        face(&store, "b", &[0., 1., 0.]);
        face(&store, "c", &[0., 0., 1.]);
        let original = scouting::people(&store).unwrap();
        let [a, b, c] = [0, 1, 2].map(|i| &original[i]);
        scouting::feedback(
            &store,
            "review_person",
            json!({"keep":a.id,"remove":[],"dismissed":[c.id]}),
        )
        .unwrap();
        scouting::feedback(
            &store,
            "review_person",
            json!({"keep":a.id,"remove":[b.id]}),
        )
        .unwrap();
        let snap = scouting::review_groups(&store, true).unwrap();
        let cut = if remove_rejected_face {
            &a.faces[0].id
        } else {
            &b.faces[0].id
        };
        let preview = scouting::suggestions_for_review(
            &store,
            &a.id,
            snap["revision"].as_str(),
            std::slice::from_ref(cut),
        )
        .unwrap();
        assert_eq!(
            preview["ranked"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["person_id"] == c.id),
            remove_rejected_face
        );
        let save = scouting::feedback(
            &store,
            "review_person",
            json!({"keep":a.id,"remove":[c.id],"separate":[cut],"expected_revision":snap["revision"]}),
        );
        assert_eq!(save.is_ok(), remove_rejected_face);
        if remove_rejected_face {
            let after = scouting::people(&store).unwrap();
            let joined = after.iter().find(|p| p.id == a.id).unwrap();
            assert_eq!(joined.faces.len(), 2);
            assert!(!joined.faces.iter().any(|f| &f.id == cut));
            assert_eq!(joined.different_from.len(), 1);
            scouting::undo_last(&store).unwrap();
        }
        assert_eq!(
            scouting::review_groups(&store, true).unwrap()["groups"],
            snap["groups"]
        );
    }
}

#[test]
fn saved_choices_on_conflict_groups_survive_replay_and_undo() {
    // Selectively undoing a split leaves its later dismissal in force. Every
    // group we display afterwards must be addressable by every subsequent edit.
    for combined in [false, true] {
        for keep_child in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let open = || Store::open(root.path()).unwrap();
            let store = open();
            face(&store, "A", &[1., 0., 0.]);
            face(&store, "B", &[0., 1., 0.]);
            face(&store, "C", &[0., 0., 1.]);
            let original = scouting::people(&store).unwrap();
            let [a, b, c] = [0, 1, 2].map(|i| &original[i]);
            drop(store);
            let change = |action: &str, body: serde_json::Value| {
                let store = open();
                let receipt = scouting::feedback_with_receipt(&store, action, body).unwrap();
                let before = scouting::review_groups(&store, true).unwrap();
                assert_eq!(before["sequence"], receipt.sequence);
                // Take an independently opened snapshot after every command.
                drop(store);
                assert_eq!(scouting::review_groups(&open(), true).unwrap(), before);
                receipt.sequence
            };
            change("review_person", json!({"keep":a.id,"remove":[b.id]}));
            let split = if combined {
                change(
                    "review_person",
                    json!({"keep":a.id,"remove":[],"separate":[a.faces[0].id]}),
                )
            } else {
                change("split", json!({"face":a.faces[0].id}))
            };
            let part = scouting::people(&open())
                .unwrap()
                .into_iter()
                .find(|p| p.id.starts_with("PS"))
                .unwrap();
            if combined {
                change(
                    "review_person",
                    json!({"keep":a.id,"remove":[],"dismissed":[part.id]}),
                );
            } else {
                change("reject", json!({"left":a.id,"right":part.id}));
            }
            change("undo", json!({"seq":split}));
            let child = scouting::people(&open())
                .unwrap()
                .into_iter()
                .find(|p| p.id.starts_with("PR"))
                .unwrap();
            let before = scouting::review_groups(&open(), true).unwrap()["groups"].clone();
            change(
                "review_person",
                json!({"keep":child.id,"remove":[],"label":"Sam","owner":true}),
            );
            let named = scouting::review_groups(&open(), true).unwrap()["groups"].clone();
            let groups = scouting::people(&open()).unwrap();
            assert!(
                groups
                    .iter()
                    .any(|p| p.id == child.id && p.owner && p.label.as_deref() == Some("Sam"))
            );
            let (keep, remove) = if keep_child {
                (&child.id, &c.id)
            } else {
                (&c.id, &child.id)
            };
            change(
                "review_person",
                json!({"keep":keep,"remove":[remove],"label":"Sam","owner":true}),
            );
            let groups = scouting::people(&open()).unwrap();
            let joined = groups.iter().find(|p| p.id == *keep).unwrap();
            assert!(
                joined.owner && joined.faces.len() == 2 && joined.different_from.contains(&a.id)
            );
            assert_eq!(groups.len(), 2);
            for expected in [named, before] {
                scouting::undo_last(&open()).unwrap();
                assert_eq!(
                    scouting::review_groups(&open(), true).unwrap()["groups"],
                    expected
                );
            }
        }
    }
}

#[test]
fn draft_name_suggestion_uses_only_retained_faces() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    for asset in ["A", "B", "C", "D"] {
        face(&store, asset, &[1., 0., 0.]);
    }
    tagged_inventory(
        &store,
        &[
            ("A", &["Alex"]),
            ("B", &["Alex"]),
            ("C", &["Casey"]),
            ("D", &[]),
        ],
    );
    let group = scouting::people(&store).unwrap().remove(0);
    let mut cuts = Vec::new();
    for (asset, expected) in [
        ("", json!("Alex")),
        ("A", Value::Null),
        ("B", json!("Casey")),
        ("C", Value::Null),
    ] {
        if !asset.is_empty() {
            cuts.push(
                group
                    .faces
                    .iter()
                    .find(|f| f.asset == asset)
                    .unwrap()
                    .id
                    .clone(),
            );
        }
        let ranking = scouting::suggestions_for_review(&store, &group.id, None, &cuts).unwrap();
        assert_eq!(ranking["suggested_name"], expected);
    }
}

#[test]
fn excluded_photos_do_not_dilute_name_suggestions_during_ranking() {
    let root = tempfile::tempdir().unwrap();
    let s = Store::open(root.path()).unwrap();
    for id in ["A", "B", "C", "D", "E"] {
        face(&s, id, &[1., 0.]);
    }
    tagged_inventory(
        &s,
        &[
            ("A", &["Sam", "Lee"]),
            ("B", &["Sam", "Jo"]),
            ("C", &[]),
            ("D", &[]),
            ("E", &[]),
        ],
    );
    scouting::freeze_identity_base(&s).unwrap();
    for id in ["C", "D", "E"] {
        support::exclude(&s, id, true);
    }
    let snapshot = scouting::review_snapshot(&s, true, true).unwrap();
    let primary = &snapshot["groups"][0];
    assert_eq!(primary["suggested_name"], "Sam");
    let ranked = scouting::merge_suggestions(&s, primary["id"].as_str().unwrap()).unwrap();
    assert_eq!(ranked["suggested_name"], "Sam");
}
