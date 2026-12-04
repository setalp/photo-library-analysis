mod support;
use support::FixtureStore;

use library_atlas::{model::digest, scouting, store::Store};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn store() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().unwrap();
    let s = Store::open(root.path()).unwrap();
    (root, s)
}
fn add(s: &Store, asset: &str, angles: &[f64]) {
    let faces: Vec<_> = angles
        .iter()
        .map(|a| {
            let mut v = vec![0.; 128];
            v[0] = a.to_radians().cos();
            v[1] = a.to_radians().sin();
            json!({"embedding":v,"box":[0.1,0.1,0.2,0.2],"thumbnail":"","detection_confidence":1.})
        })
        .collect();
    s.seed(
        "INSERT INTO observations VALUES(?,?,'faces','fixture','done',?,NULL,1)",
        rusqlite::params![
            digest(asset.as_bytes()),
            asset,
            json!({"faces":faces}).to_string()
        ],
    )
    .unwrap();
}
fn pid(s: &Store, asset: &str) -> String {
    scouting::people(s)
        .unwrap()
        .into_iter()
        .find(|p| p.faces.iter().any(|f| f.asset == asset))
        .unwrap()
        .id
}
fn fid(s: &Store, asset: &str) -> String {
    scouting::faces(s)
        .unwrap()
        .into_iter()
        .find(|f| f.asset == asset)
        .unwrap()
        .id
}
fn history(s: &Store) -> Value {
    serde_json::from_str(&s.get("identity_v2_history").unwrap().unwrap()).unwrap()
}
fn names(s: &Store, id: &str) {
    scouting::feedback(s, "name", json!({"person":id,"label":"Reviewed person"})).unwrap();
}
fn serial(s: &Store) -> Value {
    serde_json::to_value(scouting::people(s).unwrap()).unwrap()
}

#[test]
fn fresh_reviewed_merge_resolves_old_group_ambiguity_and_records_append_only_epochs() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[100.]);
    scouting::freeze_identity_base(&s).unwrap();
    let a = pid(&s, "A");
    let b = pid(&s, "B");
    scouting::feedback(
        &s,
        "merge",
        json!({"keep":a,"remove":b,"label":"Merge label"}),
    )
    .unwrap();
    assert_eq!(serial(&s)[0]["label"], "Merge label");
    names(&s, &a);
    let before = s.get("identity_v2_history").unwrap();
    add(&s, "C", &[50.]);
    let preview = serial(&s);
    assert_eq!(pid(&s, "C"), a);
    assert_eq!(
        before,
        s.get("identity_v2_history").unwrap(),
        "Snapshot reads cannot commit assignments"
    );
    scouting::freeze_identity_base(&s).unwrap();
    let h = history(&s);
    assert_eq!(h["epochs"].as_array().unwrap().len(), 1);
    assert_eq!(h["epochs"][0]["decisions"][0]["outcome"], "attached");
    assert_eq!(
        h["epochs"][0]["decisions"][0]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(preview, serial(&s));
    let committed = s.get("identity_v2_history").unwrap();
    scouting::freeze_identity_base(&s).unwrap();
    assert_eq!(committed, s.get("identity_v2_history").unwrap());
    add(&s, "D", &[60.]);
    scouting::freeze_identity_base(&s).unwrap();
    assert_eq!(history(&s)["epochs"][0], h["epochs"][0]);
    assert_eq!(history(&s)["epochs"].as_array().unwrap().len(), 2);
    assert_eq!(pid(&s, "D"), a);
    assert_eq!(
        s.snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM feedback", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn appended_faces_do_not_invalidate_automatic_grouping_and_undo_remains_effective() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[90.]);
    scouting::freeze_identity_base(&s).unwrap();
    add(&s, "C", &[45.]);
    scouting::feedback(&s, "auto_group", json!({})).unwrap();
    let before = scouting::people(&s).unwrap();
    let merged = before.iter().find(|p| p.faces.len() == 2).unwrap();
    let anchor = merged
        .faces
        .iter()
        .find(|f| f.asset != "C")
        .unwrap()
        .asset
        .clone();
    let keep = merged.id.clone();
    names(&s, &keep);
    add(&s, "D", &[if anchor == "A" { -35. } else { 125. }]);
    assert_eq!(pid(&s, "D"), keep);
    assert_eq!(pid(&s, "C"), pid(&s, &anchor));
    assert_eq!(scouting::people(&s).unwrap().len(), 2);
    scouting::freeze_identity_base(&s).unwrap();
    let h = history(&s);
    scouting::feedback(&s, "undo", json!({"seq":1})).unwrap();
    assert_ne!(pid(&s, "C"), pid(&s, &anchor));
    assert_eq!(
        history(&s),
        h,
        "Undo changes interpretation, not recorded evidence epochs"
    );
    assert_eq!(serial(&s), serial(&s));
}

#[test]
fn split_rejection_and_hidden_identity_are_applied_before_incremental_attachment() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[40.]);
    scouting::freeze_identity_base(&s).unwrap();
    let a = pid(&s, "A");
    scouting::feedback(&s, "split", json!({"face":fid(&s,"B")})).unwrap();
    names(&s, &a);
    let b = pid(&s, "B");
    scouting::feedback(&s, "reject", json!({"left":a,"right":b})).unwrap();
    scouting::feedback(&s, "hide", json!({"person":b})).unwrap();
    add(&s, "C", &[40.]);
    let people = scouting::people(&s).unwrap();
    assert!(
        !people
            .iter()
            .any(|p| p.faces.iter().any(|f| f.asset == "C" || f.asset == "B"))
    );
    assert!(
        people
            .iter()
            .find(|p| p.id == a)
            .unwrap()
            .faces
            .iter()
            .all(|f| f.asset == "A")
    );
    scouting::freeze_identity_base(&s).unwrap();
    let h = history(&s);
    assert_eq!(
        h["epochs"][0]["decisions"][0]["outcome"],
        "hidden_ambiguity"
    );
    scouting::feedback(&s, "undo", json!({"seq":4})).unwrap();
    assert_ne!(pid(&s, "C"), a);
    assert_ne!(
        pid(&s, "C"),
        b,
        "A match to two explicitly separated identities remains ambiguous"
    );
    assert_eq!(history(&s), h);
    let groups = scouting::people(&s).unwrap();
    assert!(
        groups
            .iter()
            .find(|p| p.id == a)
            .unwrap()
            .different_from
            .contains(&b)
    );
}

#[test]
fn unique_match_to_hidden_identity_stays_hidden_and_undo_restores_it() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[40.]);
    scouting::freeze_identity_base(&s).unwrap();
    scouting::feedback(&s, "split", json!({"face":fid(&s,"B")})).unwrap();
    let b = pid(&s, "B");
    scouting::feedback(&s, "hide", json!({"person":b})).unwrap();
    add(&s, "C", &[70.]);
    scouting::freeze_identity_base(&s).unwrap();
    let h = history(&s);
    assert_eq!(h["epochs"][0]["decisions"][0]["outcome"], "attached");
    assert_eq!(
        h["epochs"][0]["decisions"][0]["candidates"][0]["hidden"],
        true
    );
    assert!(
        !scouting::people(&s)
            .unwrap()
            .iter()
            .any(|p| p.faces.iter().any(|f| f.asset == "C"))
    );
    scouting::feedback(&s, "undo", json!({"seq":2})).unwrap();
    assert_eq!(pid(&s, "C"), b);
    assert_eq!(history(&s), h);
}

#[test]
fn excluded_sources_cannot_supply_incremental_identity_anchors() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    scouting::freeze_identity_base(&s).unwrap();
    let a = pid(&s, "A");
    names(&s, &a);
    s.seed("INSERT INTO exclusions VALUES('A',1,'fixture')", [])
        .unwrap();
    add(&s, "C", &[10.]);
    scouting::freeze_identity_base(&s).unwrap();
    assert_ne!(pid(&s, "C"), a);
    let p = scouting::people(&s)
        .unwrap()
        .into_iter()
        .find(|p| p.faces.iter().any(|f| f.asset == "C"))
        .unwrap();
    assert!(p.label.is_none());
    assert!(
        history(&s)["epochs"][0]["decisions"][0]["candidates"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn anonymous_identity_append_is_deterministic_and_same_image_faces_do_not_merge() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    scouting::freeze_identity_base(&s).unwrap();
    add(&s, "new-photo", &[5., 8.]);
    scouting::freeze_identity_base(&s).unwrap();
    let groups = scouting::people(&s).unwrap();
    assert_eq!(groups.len(), 2);
    assert!(groups.iter().all(|p| p.label.is_none() && !p.owner));
    assert!(groups.iter().all(|p| {
        p.faces
            .iter()
            .map(|f| &f.asset)
            .collect::<BTreeSet<_>>()
            .len()
            == p.faces.len()
    }));
    let read = serial(&s);
    let recorded = s.get("identity_v2_history").unwrap();
    let root = s.root.clone();
    drop(s);
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let root = root.clone();
            std::thread::spawn(move || {
                let reopened = Store::open_live(&root).unwrap();
                serial(&reopened)
            })
        })
        .collect();
    for h in handles {
        assert_eq!(h.join().unwrap(), read);
    }
    let s = Store::open(&root).unwrap();
    scouting::freeze_identity_base(&s).unwrap();
    assert_eq!(recorded, s.get("identity_v2_history").unwrap());
}

#[test]
fn recorded_face_geometry_and_embeddings_cannot_change_under_a_saved_ordinal() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    scouting::freeze_identity_base(&s).unwrap();
    let before = s.get("identity_v2_history").unwrap();
    s.seed(
        "UPDATE observations SET body=json_set(body,'$.faces[0].box[0]',0.9) WHERE asset='A'",
        [],
    )
    .unwrap();
    assert!(scouting::people(&s).is_err());
    assert_eq!(before, s.get("identity_v2_history").unwrap());
}

#[test]
fn later_rejection_preserves_the_historical_group_needed_by_a_split_and_name() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[90.]);
    scouting::freeze_identity_base(&s).unwrap();
    add(&s, "C", &[45.]);
    scouting::feedback(&s, "auto_group", json!({})).unwrap();
    let original = pid(&s, "C");
    scouting::feedback(&s, "split", json!({"face":fid(&s,"C")})).unwrap();
    let split = pid(&s, "C");
    assert_ne!(original, split);
    names(&s, &split);
    scouting::feedback(&s, "reject", json!({"left":original,"right":split})).unwrap();
    assert_eq!(pid(&s, "C"), split);
    assert!(
        scouting::people(&s)
            .unwrap()
            .iter()
            .find(|p| p.id == split)
            .unwrap()
            .label
            .is_some()
    );
    add(&s, "D", &[45.]);
    scouting::freeze_identity_base(&s).unwrap();
    assert_eq!(pid(&s, "C"), split);
    assert!(
        scouting::people(&s)
            .unwrap()
            .iter()
            .find(|p| p.id == split)
            .unwrap()
            .different_from
            .contains(&original)
    );
}

#[test]
fn undoing_a_split_does_not_erase_later_rejection_and_append_does_not_bridge_it() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[30.]);
    scouting::freeze_identity_base(&s).unwrap();
    scouting::feedback(&s, "split", json!({"face":fid(&s,"B")})).unwrap();
    let a = pid(&s, "A");
    let b = pid(&s, "B");
    scouting::feedback(&s, "reject", json!({"left":a,"right":b})).unwrap();
    scouting::feedback(&s, "undo", json!({"seq":1})).unwrap();
    assert_ne!(pid(&s, "A"), pid(&s, "B"));
    add(&s, "C", &[30.]);
    scouting::freeze_identity_base(&s).unwrap();
    let ids: BTreeSet<_> = scouting::people(&s)
        .unwrap()
        .iter()
        .map(|p| p.id.clone())
        .collect();
    assert_eq!(
        ids.len(),
        3,
        "The new face cannot bridge explicitly rejected identities"
    );
    assert_ne!(pid(&s, "A"), pid(&s, "B"));
    assert_eq!(serial(&s), serial(&s));
}

#[test]
fn invalid_feedback_rolls_back_pending_assignment_commit() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    scouting::freeze_identity_base(&s).unwrap();
    let before = s.get("identity_v2_history").unwrap();
    add(&s, "C", &[10.]);
    assert!(scouting::feedback(&s, "name", json!({"person":"missing","label":"invalid"})).is_err());
    assert_eq!(before, s.get("identity_v2_history").unwrap());
    assert_eq!(
        s.snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM feedback", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    scouting::freeze_identity_base(&s).unwrap();
    assert_eq!(history(&s)["epochs"].as_array().unwrap().len(), 1);
}

#[test]
fn incomplete_identity_history_fails_explicitly_without_losing_source_evidence() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    scouting::freeze_identity_base(&s).unwrap();
    names(&s, &pid(&s, "A"));
    let mut h = history(&s);
    h["base"] = json!([]);
    s.set("identity_v2_history", &h.to_string()).unwrap();
    assert!(scouting::people(&s).is_err());
    assert_eq!(scouting::faces(&s).unwrap().len(), 1);
    assert_eq!(history(&s), h);
    s.seed("DELETE FROM state WHERE key='identity_v2_history'", [])
        .unwrap();
    assert!(
        scouting::people(&s)
            .unwrap_err()
            .to_string()
            .contains("Reviewed identity history is missing")
    );
    assert_eq!(scouting::faces(&s).unwrap().len(), 1);
}

#[test]
fn two_reviewed_views_recover_a_match_in_a_mixed_pose_group() {
    let (_root, s) = store();
    for (asset, angle) in [("A", 0.), ("B", 10.), ("C", 110.), ("D", 115.)] {
        add(&s, asset, &[angle]);
    }
    scouting::freeze_identity_base(&s).unwrap();
    let a = pid(&s, "A");
    let c = pid(&s, "C");
    scouting::feedback(
        &s,
        "merge_many",
        json!({"keep":a,"remove":[c],"label":"Reviewed person"}),
    )
    .unwrap();
    add(&s, "E", &[0.]);
    scouting::freeze_identity_base(&s).unwrap();
    assert_eq!(pid(&s, "E"), a);
    let saved = history(&s);
    assert_eq!(saved["epochs"][0]["matching_policy"], "reviewed_references");
    scouting::feedback(&s, "undo", json!({"seq":1})).unwrap();
    assert_ne!(pid(&s, "E"), pid(&s, "C"));
    assert_eq!(history(&s), saved);
}

#[test]
fn similar_reviewed_groups_leave_the_face_unresolved() {
    let (_root, s) = store();
    for asset in ["A", "B"] {
        add(&s, asset, &[0., 34.]);
    }
    scouting::freeze_identity_base(&s).unwrap();
    let groups = scouting::people(&s).unwrap();
    assert_eq!(groups.len(), 2);
    for group in &groups {
        names(&s, &group.id);
    }
    add(&s, "C", &[17.]);
    assert!(!groups.iter().any(|p| p.id == pid(&s, "C")));
    scouting::freeze_identity_base(&s).unwrap();
    assert_eq!(
        history(&s)["epochs"][0]["decisions"][0]["outcome"],
        "ambiguous"
    );
}

#[test]
fn an_automatic_match_does_not_become_a_reference_for_the_next_batch() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[1.]);
    scouting::freeze_identity_base(&s).unwrap();
    let a = pid(&s, "A");
    names(&s, &a);
    add(&s, "C", &[35.]);
    scouting::freeze_identity_base(&s).unwrap();
    assert_eq!(pid(&s, "C"), a);

    add(&s, "D", &[70.]);
    scouting::freeze_identity_base(&s).unwrap();
    assert_ne!(pid(&s, "D"), a);
    let persons = scouting::people(&s).unwrap();
    assert!(
        persons
            .iter()
            .find(|p| p.id == pid(&s, "D"))
            .unwrap()
            .label
            .is_none()
    );
}
