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

#[test]
fn selective_undo_never_moves_the_owner_to_the_dismissed_face() {
    for reverse in [false, true] {
        let (root, s) = store();
        add(&s, "A", &[0.]);
        add(&s, "B", &[90.]);
        let (cut, kept) = if reverse { ("B", "A") } else { ("A", "B") };
        let (a, b) = (pid(&s, "A"), pid(&s, "B"));
        scouting::feedback(&s, "merge", json!({"keep":a,"remove":b})).unwrap();
        scouting::feedback(&s, "split", json!({"face":fid(&s,cut)})).unwrap();
        let target = pid(&s, kept);
        scouting::feedback(
            &s,
            "review_person",
            json!({"keep":target,"remove":[],"label":"Sam","owner":true}),
        )
        .unwrap();
        scouting::feedback(&s, "reject", json!({"left":target,"right":pid(&s,cut)})).unwrap();
        let before = serial(&s);
        let undone = scouting::feedback(&s, "undo", json!({"seq":2}));
        drop(s);
        let s = Store::open(root.path()).unwrap();
        if undone.is_err() {
            assert_eq!(serial(&s), before);
        }
        let groups = scouting::people(&s).unwrap();
        assert_eq!(groups.len(), 2);
        let owner = groups.iter().find(|p| p.owner).unwrap();
        assert_eq!(owner.label.as_deref(), Some("Sam"));
        assert_eq!(owner.faces[0].asset, kept);
        assert!(owner.different_from.contains(&pid(&s, cut)));
    }
}

#[test]
fn hiding_before_split_undo_never_hides_a_sibling_or_restores_the_wrong_face() {
    for reject in [true, false] {
        for first in ["A", "B"] {
            let (root, s) = store();
            add(&s, "A", &[0.]);
            add(&s, "B", &[90.]);
            scouting::feedback(
                &s,
                "merge",
                json!({"keep":pid(&s,"A"),"remove":pid(&s,"B")}),
            )
            .unwrap();
            scouting::feedback(&s, "split", json!({"face":fid(&s,"A")})).unwrap();
            if reject {
                scouting::feedback(
                    &s,
                    "reject",
                    json!({"left":pid(&s,"A"),"right":pid(&s,"B")}),
                )
                .unwrap();
            }
            scouting::feedback(&s, "hide", json!({"person":pid(&s,"B")})).unwrap();
            scouting::feedback(&s, "undo", json!({"seq":2})).unwrap();
            let visible = scouting::people(&s).unwrap();
            assert_eq!(visible.len(), 1);
            assert_eq!(visible[0].faces[0].asset, "A");
            scouting::feedback(&s, "hide", json!({"person":visible[0].id})).unwrap();
            drop(s);
            let s = Store::open(root.path()).unwrap();
            let snap = scouting::review_groups(&s, true).unwrap();
            let hidden = snap["groups"].as_array().unwrap();
            assert_eq!(hidden.len(), 2);
            assert_ne!(hidden[0]["id"], hidden[1]["id"]);
            let id = &hidden
                .iter()
                .find(|g| g["faces"][0]["asset"] == first)
                .unwrap()["id"];
            scouting::feedback(&s, "restore", json!({"person":id})).unwrap();
            let visible = scouting::people(&s).unwrap();
            assert_eq!(visible.len(), 1);
            assert_eq!(visible[0].faces[0].asset, first);
        }
    }
}

#[test]
fn reusing_a_rejected_face_for_another_split_keeps_all_groups_addressable() {
    let (root, s) = store();
    for (asset, angle) in [("A", 0.), ("B", 100.), ("C", 200.), ("D", 275.)] {
        add(&s, asset, &[angle]);
    }
    for other in ["A", "C", "D"] {
        let one = pid(&s, other);
        let two = pid(&s, "B");
        scouting::feedback(&s, "merge", json!({"keep":one,"remove":two})).unwrap();
        let split =
            scouting::feedback_with_receipt(&s, "split", json!({"face":fid(&s,"B")})).unwrap();
        scouting::feedback(
            &s,
            "reject",
            json!({"left":pid(&s,other),"right":pid(&s,"B")}),
        )
        .unwrap();
        scouting::feedback(&s, "undo", json!({"seq":split.sequence})).unwrap();
        let read = Store::open_read_snapshot(root.path()).unwrap();
        let people = scouting::people(&read).unwrap();
        assert_eq!(people.len(), 4);
        assert_eq!(
            people.iter().map(|p| &p.id).collect::<BTreeSet<_>>().len(),
            4
        );
    }
}

#[test]
fn later_exclusions_filter_a_reviewed_epoch_without_reassigning_the_owner() {
    let (root, s) = store();
    add(&s, "first", &[0.]);
    scouting::freeze_identity_base(&s).unwrap();
    add(&s, "second", &[5.]);
    let id = pid(&s, "first");
    assert_eq!(id, pid(&s, "second"));
    scouting::feedback(
        &s,
        "review_person",
        json!({"keep":id,"label":"Sam","owner":true}),
    )
    .unwrap();
    support::exclude(&s, "first", true);
    drop(s);
    let s = Store::open(root.path()).unwrap();
    let snap = scouting::review_snapshot(&s, true, true).unwrap();
    let visible = snap["groups"].as_array().unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0]["faces"][0]["asset"], "second");
    assert_eq!(visible[0]["owner"], true);
    assert_eq!(visible[0]["label"], "Sam");
    support::exclude(&s, "second", true);
    add(&s, "third", &[3.]);
    assert_ne!(pid(&s, "third"), id);
    support::exclude(&s, "first", false);
    support::exclude(&s, "second", false);
    assert_eq!(pid(&s, "first"), pid(&s, "second"));
}

#[test]
fn restore_after_selective_undo_cannot_erase_a_later_name_on_the_visible_sibling() {
    let (root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[100.]);
    scouting::feedback(
        &s,
        "merge",
        json!({"keep":pid(&s,"A"),"remove":pid(&s,"B")}),
    )
    .unwrap();
    scouting::feedback(&s, "split", json!({"face":fid(&s,"A")})).unwrap();
    scouting::feedback(&s, "hide", json!({"person":pid(&s,"B")})).unwrap();
    scouting::feedback(&s, "undo", json!({"seq":2})).unwrap();
    names(&s, &pid(&s, "A"));
    let snap = scouting::review_snapshot(&s, true, true).unwrap();
    let hidden = snap["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["hidden"] == true)
        .unwrap();
    scouting::feedback(&s, "restore", json!({"person":hidden["id"]})).unwrap();
    drop(s);
    let s = Store::open(root.path()).unwrap();
    let rows = scouting::people(&s).unwrap();
    assert_eq!(rows.len(), 2);
    for p in rows {
        assert_eq!(p.label.is_some(), p.faces[0].asset == "A");
    }
}

fn checked(s: &Store, action: &str, mut body: Value) -> anyhow::Result<()> {
    body["expected_revision"] = scouting::review_snapshot(s, true, true)?["revision"].clone();
    scouting::feedback(s, action, body)
}

#[test]
fn restored_hide_does_not_repeat_a_split_after_undo() {
    for owner in [false, true] {
        let (root, s) = store();
        add(&s, "A", &[0.]);
        add(&s, "B", &[5.]);
        let group = pid(&s, "A");
        if owner {
            checked(
                &s,
                "review_person",
                json!({"keep":group,"owner":true,"label":"Sam"}),
            )
            .unwrap();
        }
        let before = serial(&s);
        checked(
            &s,
            "review_person",
            json!({"keep":group,"separate":[fid(&s,"A")]}),
        )
        .unwrap();
        let child = pid(&s, "A");
        for action in ["hide", "restore"] {
            checked(&s, action, json!({"people":[child]})).unwrap();
        }
        let seq = scouting::review_snapshot(&s, true, true).unwrap()["undo_sequence"].clone();
        checked(&s, "undo", json!({"seq":seq})).unwrap();
        drop(s);
        let s = Store::open(root.path()).unwrap();
        assert_eq!(serial(&s), before);
    }
}

#[test]
fn selective_undo_cannot_quarantine_a_later_owner() {
    let (root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "D", &[180.]);
    // Two rivals sharing a photo keep the later face ambiguous.
    add(&s, "BE", &[90., 90.]);
    checked(
        &s,
        "review_person",
        json!({"keep":pid(&s,"A"),"remove":[pid(&s,"D")]}),
    )
    .unwrap();
    checked(&s, "hide", json!({"person":pid(&s,"A")})).unwrap();
    add(&s, "C", &[45.]);
    checked(
        &s,
        "review_person",
        json!({"keep":pid(&s,"C"),"owner":true,"label":"Sam"}),
    )
    .unwrap();
    let before = scouting::review_snapshot(&s, true, true).unwrap();
    assert_eq!(before["groups"][0]["owner"], true);
    assert!(checked(&s, "undo", json!({"seq":1})).is_err());
    drop(s);
    let s = Store::open(root.path()).unwrap();
    assert_eq!(scouting::review_snapshot(&s, true, true).unwrap(), before);
}

#[test]
fn reviewed_references_follow_faces_when_undo_reassigns_group_handles() {
    for undo in [false, true] {
        let (root, s) = store();
        for (asset, angle) in [("A", 0.), ("B", 90.), ("X", 180.)] {
            add(&s, asset, &[angle]);
        }
        checked(
            &s,
            "review_person",
            json!({"keep":pid(&s,"A"),"remove":[pid(&s,"B")]}),
        )
        .unwrap();
        checked(
            &s,
            "review_person",
            json!({"keep":pid(&s,"A"),"separate":[fid(&s,"A")]}),
        )
        .unwrap();
        checked(
            &s,
            "review_person",
            json!({"keep":pid(&s,"A"),"dismissed":[pid(&s,"B")]}),
        )
        .unwrap();
        checked(
            &s,
            "review_person",
            json!({"keep":pid(&s,"A"),"owner":true,"label":"Sam"}),
        )
        .unwrap();
        checked(
            &s,
            "review_person",
            json!({"keep":pid(&s,"X"),"label":"Charlie"}),
        )
        .unwrap();
        if undo {
            checked(&s, "undo", json!({"seq":2})).unwrap();
        }
        drop(s);
        let s = Store::open(root.path()).unwrap();
        add(&s, "D", &[0.]);
        let owner = scouting::people(&s)
            .unwrap()
            .into_iter()
            .find(|p| p.owner)
            .unwrap();
        assert_eq!(owner.label.as_deref(), Some("Sam"));
        assert_eq!(
            owner
                .faces
                .iter()
                .map(|f| f.asset.as_str())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["A", "D"])
        );
        assert!(owner.different_from.contains(&pid(&s, "B")));
    }
}

#[test]
fn dismissal_can_extend_an_existing_rejection_to_a_new_merge() {
    let (root, s) = store();
    for (asset, angle) in [("A", 0.), ("B", 120.), ("C", 240.)] {
        add(&s, asset, &[angle]);
    }
    let (a, b, c) = (pid(&s, "A"), pid(&s, "B"), pid(&s, "C"));
    checked(&s, "review_person", json!({"keep":b,"dismissed":[c]})).unwrap();
    checked(
        &s,
        "review_person",
        json!({"keep":a,"remove":[b],"dismissed":[c],"label":"Sam"}),
    )
    .unwrap();
    drop(s);
    let s = Store::open(root.path()).unwrap();
    assert_eq!(pid(&s, "A"), pid(&s, "B"));
    checked(&s, "split", json!({"face":fid(&s,"B")})).unwrap();
    for p in scouting::people(&s).unwrap().iter().filter(|p| p.id != c) {
        assert!(p.different_from.contains(&c));
        assert!(checked(&s, "review_person", json!({"keep":p.id,"remove":[c]})).is_err());
    }
}

#[test]
fn legacy_split_is_not_a_likely_match_after_reopening() {
    let (root, s) = store();
    for (asset, angle) in [("A", 0.), ("B", 5.), ("C", 6.)] {
        add(&s, asset, &[angle]);
    }
    scouting::freeze_identity_base(&s).unwrap();
    s.seed(
        "INSERT INTO feedback(action,body) VALUES('split',?)",
        [json!({"face":fid(&s,"A")}).to_string()],
    )
    .unwrap();
    drop(s);
    let s = Store::open(root.path()).unwrap();
    for (primary, other) in [("A", "B"), ("B", "A")] {
        let rank = scouting::merge_suggestions(&s, &pid(&s, primary)).unwrap();
        assert_eq!(rank["ranked"][0]["person_id"], pid(&s, other));
        assert_eq!(rank["ranked"][0]["strong"], false);
    }
}

#[test]
fn undo_cannot_reassign_an_inherited_identity_when_dismissal_keeps_the_split() {
    for kept in ["A", "B"] {
        let (root, s) = store();
        add(&s, "A", &[0.]);
        add(&s, "B", &[100.]);
        let cut = if kept == "A" { "B" } else { "A" };
        checked(
            &s,
            "review_person",
            json!({"keep":pid(&s,"A"),"remove":[pid(&s,"B")],"owner":true,"label":"Sam"}),
        )
        .unwrap();
        checked(
            &s,
            "review_person",
            json!({"keep":pid(&s,kept),"separate":[fid(&s,cut)]}),
        )
        .unwrap();
        checked(
            &s,
            "review_person",
            json!({"keep":pid(&s,kept),"dismissed":[pid(&s,cut)]}),
        )
        .unwrap();
        let before = scouting::review_snapshot(&s, true, true).unwrap();
        assert!(checked(&s, "undo", json!({"seq":2})).is_err());
        drop(s);
        let s = Store::open(root.path()).unwrap();
        assert_eq!(before, scouting::review_snapshot(&s, true, true).unwrap());
        let owner = scouting::people(&s)
            .unwrap()
            .into_iter()
            .find(|p| p.owner)
            .unwrap();
        assert_eq!(owner.faces[0].asset, kept);
        assert_eq!(owner.label.as_deref(), Some("Sam"));
    }
}

#[test]
fn manual_separations_in_one_save_demote_every_pair() {
    let (_root, s) = store();
    for (asset, angle) in [("A", 0.), ("B", 5.), ("C", 6.)] {
        add(&s, asset, &[angle]);
    }
    checked(
        &s,
        "review_person",
        json!({"keep":pid(&s,"C"),"separate":[fid(&s,"A"),fid(&s,"B")]}),
    )
    .unwrap();
    for a in ["A", "B", "C"] {
        let rank = scouting::merge_suggestions(&s, &pid(&s, a)).unwrap();
        let candidates = rank["ranked"].as_array().unwrap();
        assert_eq!(candidates.len(), 2);
        assert!(candidates.iter().all(|row| row["strong"] == false));
    }
}

#[test]
fn checked_owner_selection_uses_the_same_eligible_people_as_continue() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[100.]);
    checked(
        &s,
        "review_person",
        json!({"keep":pid(&s,"A"),"owner":true}),
    )
    .unwrap();
    let request = json!({"keep":pid(&s,"B"),"owner":true});
    assert!(checked(&s, "review_person", request.clone()).is_err());
    support::exclude(&s, "A", true);
    assert_eq!(
        scouting::review_snapshot(&s, true, true).unwrap()["groups"][0]["owner"],
        false
    );
    checked(&s, "review_person", request).unwrap();
    support::exclude(&s, "A", false);
    let owners: Vec<_> = scouting::people(&s)
        .unwrap()
        .into_iter()
        .filter(|p| p.owner)
        .collect();
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].faces[0].asset, "B");
    checked(&s, "undo_last", json!({})).unwrap();
    assert_eq!(scouting::people(&s).unwrap()[0].faces[0].asset, "A");
}

#[test]
fn undo_clear_preserves_a_secondary_identity_through_later_grouping() {
    for automatic in [false, true] {
        let (root, s) = store();
        add(&s, "A", &[0.]);
        add(&s, "B", &[90.]);
        let b = pid(&s, "B");
        checked(
            &s,
            "review_person",
            json!({"keep":b,"label":"Sam","owner":true}),
        )
        .unwrap();
        checked(
            &s,
            "review_person",
            json!({"keep":b,"label":"","owner":false}),
        )
        .unwrap();
        if automatic {
            add(&s, "C", &[48.]);
            checked(&s, "auto_group", json!({})).unwrap();
        } else {
            checked(
                &s,
                "review_person",
                json!({"keep":pid(&s,"A"),"remove":[b]}),
            )
            .unwrap();
        }
        checked(&s, "undo", json!({"seq":2})).unwrap();
        drop(s);
        let s = Store::open(root.path()).unwrap();
        let groups = scouting::people(&s).unwrap();
        let owner = groups.iter().find(|p| p.owner).unwrap();
        assert_eq!(owner.label.as_deref(), Some("Sam"));
        assert!(owner.faces.iter().any(|f| f.asset == "B"));
        if !automatic {
            assert_eq!(groups.len(), 1);
        }
    }
}

#[test]
fn legacy_blank_label_does_not_prevent_hiding() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    scouting::freeze_identity_base(&s).unwrap();
    let id = pid(&s, "A");
    s.seed(
        "INSERT INTO feedback(action,body) VALUES('name',?)",
        [json!({"person":id,"label":""}).to_string()],
    )
    .unwrap();
    assert!(scouting::people(&s).unwrap()[0].label.is_none());
    checked(&s, "hide", json!({"person":id})).unwrap();
}

#[test]
fn legacy_rejection_after_split_must_be_undone_before_reattaching_a_named_face() {
    let (root, s) = store();
    add(&s, "A", &[0.]);
    add(&s, "B", &[100.]);
    scouting::freeze_identity_base(&s).unwrap();
    let (a, b) = (pid(&s, "A"), pid(&s, "B"));
    for (action, body) in [
        (
            "review_person",
            json!({"keep":b,"remove":[],"label":"Sam","owner":true}),
        ),
        (
            "review_person",
            json!({"keep":a,"remove":[b],"label":"Sam","owner":true}),
        ),
        ("split", json!({"face":fid(&s,"A")})),
        (
            "reject",
            json!({"left":a,"right":"PS3","left_faces":[fid(&s,"B")],"right_faces":[fid(&s,"A")]}),
        ),
    ] {
        s.seed(
            "INSERT INTO feedback(action,body) VALUES(?,?)",
            [action, &body.to_string()],
        )
        .unwrap();
    }
    let before = serial(&s);
    assert!(checked(&s, "undo", json!({"seq":3})).is_err());
    drop(s);
    let s = Store::open(root.path()).unwrap();
    assert_eq!(serial(&s), before);
    assert_eq!(scouting::people(&s).unwrap()[0].faces[0].asset, "B");
    checked(&s, "undo_last", json!({})).unwrap();
    checked(&s, "undo_last", json!({})).unwrap();
    assert_eq!(scouting::people(&s).unwrap().len(), 1);
}

#[test]
fn selective_undo_cannot_replay_an_unnamed_only_hide_over_a_restored_owner() {
    let (_root, s) = store();
    add(&s, "A", &[0.]);
    let a = pid(&s, "A");
    checked(
        &s,
        "review_person",
        json!({"keep":a,"owner":true,"label":"Sam"}),
    )
    .unwrap();
    checked(
        &s,
        "review_person",
        json!({"keep":a,"owner":false,"label":""}),
    )
    .unwrap();
    checked(&s, "hide", json!({"person":a})).unwrap();
    let before = scouting::review_snapshot(&s, true, true).unwrap();
    assert!(checked(&s, "undo", json!({"seq":2})).is_err());
    assert_eq!(scouting::review_snapshot(&s, true, true).unwrap(), before);
    checked(&s, "restore", json!({"person":a})).unwrap();
    checked(&s, "undo", json!({"seq":2})).unwrap();
    assert!(scouting::people(&s).unwrap()[0].owner);
}
