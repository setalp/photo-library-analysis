mod support;
use support::FixtureStore;

use library_atlas::{
    face_clustering,
    model::digest,
    scouting::{self, Face, Person},
    store::Store,
};
use serde_json::json;
fn face(id: &str, angle: f64) -> Face {
    let a = angle.to_radians();
    Face {
        id: id.into(),
        asset: id.into(),
        index: 0,
        box_normalized: vec![0.0, 0.0, 0.1, 0.1],
        detection_confidence: 0.99,
        embedding: vec![a.cos(), a.sin()],
        thumbnail: String::new(),
        pixels: None,
        sharpness: None,
    }
}
fn person(id: &str, angle: f64) -> Person {
    Person {
        id: id.into(),
        label: None,
        owner: false,
        faces: vec![face(id, angle)],
        distinct_assets: 1,
        basis: "legacy".into(),
        different_from: vec![],
    }
}
#[test]
fn average_link_accepts_weak_views_but_stops_a_similarity_chain() {
    assert_eq!(
        face_clustering::initial(vec![face("A", 0.0), face("B", 30.0), face("C", 70.0)]).len(),
        1
    );
    assert_eq!(
        face_clustering::initial(vec![face("A", 0.0), face("B", 50.0), face("C", 100.0)]).len(),
        2
    );
    let mut duplicate = face("B", 5.0);
    duplicate.asset = "A".into();
    assert_eq!(
        face_clustering::initial(vec![face("A", 0.0), duplicate]).len(),
        2
    );
}
#[test]
fn refinement_protects_reviewed_anchors_rejections_and_separations() {
    let mut a = person("A", 0.0);
    a.label = Some("Avery".into());
    let b = person("B", 30.0);
    let mut c = person("C", 50.0);
    c.label = Some("Blair".into());
    let plan = face_clustering::plan(&[a.clone(), b.clone(), c.clone()]);
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].keep, "C");
    assert!(!plan[0].members.iter().any(|m| m.person == "A"));
    a.different_from.push("B".into());
    assert!(face_clustering::plan(&[a.clone(), b.clone()]).is_empty());
    a.different_from.clear();
    let mut separated = b.clone();
    separated.basis = "participant-split".into();
    assert!(face_clustering::plan(&[a.clone(), separated]).is_empty());
    let mut reviewed = b;
    reviewed.basis = "participant-merge".into();
    assert!(face_clustering::plan(&[a, reviewed]).is_empty());
}
fn separated_groups(store: &Store) {
    for (id, angle) in [("A", 0.0), ("B", 30.0), ("C", 70.0), ("D", 150.0)] {
        let f = face(id, angle);
        let body = json!({"faces":[{"embedding":f.embedding,"box":f.box_normalized,"thumbnail":"","detection_confidence":0.99}]});
        store.seed("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','fixture','done',?,1)",rusqlite::params![digest(id.as_bytes()),id,body.to_string()]).unwrap();
    }
    let faces = scouting::faces(store).unwrap();
    let base: Vec<_> = faces.iter().map(|f| vec![&f.id]).collect();
    let signatures = faces.iter().map(|f| (
        &f.id,
        digest(&serde_json::to_vec(&json!({"asset":f.asset,"index":f.index,"box":f.box_normalized,"embedding":f.embedding})).unwrap()),
    )).collect::<std::collections::BTreeMap<_,_>>();
    let history = json!({"version":"atlas-reviewed-identity-2","average":face_clustering::AVERAGE,"strongest":face_clustering::STRONG,"base":base,"faces":signatures,"epochs":[]});
    store
        .set("identity_v2_history", &history.to_string())
        .unwrap();
}
#[test]
fn refinement_is_one_undoable_edit_and_cannot_resurrect_hidden_faces() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    separated_groups(&store);
    store.set("visual_sample", "frozen fixture").unwrap();
    let history = || {
        serde_json::from_str::<serde_json::Value>(
            &store.get("identity_v2_history").unwrap().unwrap(),
        )
        .unwrap()
    };
    let base = history();
    scouting::feedback(
        &store,
        "auto_group",
        json!({"merges":"untrusted caller data"}),
    )
    .unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 2);
    assert_eq!(history(), base);
    assert_eq!(
        store.get("visual_sample").unwrap().as_deref(),
        Some("frozen fixture")
    );
    let merged = scouting::people(&store)
        .unwrap()
        .into_iter()
        .find(|p| p.faces.len() == 3)
        .unwrap();
    scouting::feedback(&store, "hide", json!({"person":merged.id})).unwrap();
    scouting::feedback(&store, "undo", json!({"seq":1})).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 1);
    scouting::undo_last(&store).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 4);
}
#[test]
fn undoing_an_earlier_merge_invalidates_dependent_automatic_membership() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    separated_groups(&store);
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
    scouting::feedback(&store, "auto_group", json!({})).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 2);
    scouting::feedback(&store, "undo", json!({"seq":1})).unwrap();
    assert_eq!(scouting::people(&store).unwrap().len(), 4);
}

#[test]
fn face_review_ranks_other_groups_below_the_suggestion_threshold() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    separated_groups(&store);
    let groups = scouting::people(&store).unwrap();
    let group = |asset: &str| groups.iter().find(|p| p.faces[0].asset == asset).unwrap();

    let a = &group("A").id;
    let ids = |rows: &serde_json::Value| {
        rows.as_array()
            .unwrap()
            .iter()
            .map(|row| row["person_id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let ranked = scouting::merge_suggestions(&store, a).unwrap();
    assert_eq!(ids(&ranked["suggestions"]), vec![group("B").id.clone()]);
    assert_eq!(
        ids(&ranked["ranked"]),
        ["B", "C", "D"].map(|asset| group(asset).id.clone())
    );

    scouting::feedback(&store, "reject", json!({"left":a,"right":group("C").id})).unwrap();
    scouting::feedback(&store, "hide", json!({"person":group("B").id})).unwrap();
    let filtered = scouting::merge_suggestions(&store, a).unwrap();
    assert_eq!(ids(&filtered["ranked"]), vec![group("D").id.clone()]);
}

#[test]
fn person_review_saves_name_merge_and_owner_as_one_undoable_edit() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    separated_groups(&store);
    let initial = scouting::people(&store).unwrap();
    let group = |asset: &str| initial.iter().find(|p| p.faces[0].asset == asset).unwrap();
    let a = &group("A").id;
    let b = &group("B").id;
    let c = &group("C").id;
    scouting::feedback(&store, "owner", json!({"person":c})).unwrap();
    scouting::feedback(
        &store,
        "review_person",
        json!({"keep":a,"remove":[b],"label":"  River  ","owner":true}),
    )
    .unwrap();
    let combined = scouting::people(&store).unwrap();
    assert_eq!(combined.len(), 3);
    let river = combined.iter().find(|p| &p.id == a).unwrap();
    assert!(river.owner);
    assert_eq!(river.label.as_deref(), Some("River"));
    assert_eq!(river.faces.len(), 2);
    assert_eq!(combined.iter().filter(|p| p.owner).count(), 1);

    scouting::undo_last(&store).unwrap();
    let restored = scouting::people(&store).unwrap();
    assert_eq!(restored.len(), 4);
    assert!(restored.iter().any(|p| &p.id == c && p.owner));
    assert!(restored.iter().any(|p| &p.id == a && p.label.is_none()));

    scouting::feedback(&store, "reject", json!({"left":a,"right":b})).unwrap();
    assert!(
        scouting::feedback(
            &store,
            "review_person",
            json!({"keep":a,"remove":[b],"label":"River","owner":true})
        )
        .is_err()
    );
    let unchanged = scouting::people(&store).unwrap();
    assert!(unchanged.iter().any(|p| &p.id == c && p.owner));
    assert!(unchanged.iter().any(|p| &p.id == a && p.label.is_none()));
}

#[test]
fn blurred_or_tiny_faces_join_one_clear_group_but_never_bridge_two() {
    // Clear A (0 deg) and D (70 deg) are different people. A poor face at 35 deg
    // sits between them; average linkage would otherwise chain all three.
    let mut bridge = face("B", 35.0);
    bridge.sharpness = Some(5.0);
    let groups = face_clustering::initial(vec![face("A", 0.0), bridge.clone(), face("D", 70.0)]);
    assert_eq!(
        groups.len(),
        2,
        "an unreliable face must not merge clear groups"
    );
    let group_of = |id: &str| groups.iter().position(|g| g.iter().any(|f| f.id == id));
    assert_ne!(group_of("A"), group_of("D"));
    // Without the quality flag the same three faces chain into one group.
    let chained = face_clustering::initial(vec![face("A", 0.0), face("B", 35.0), face("D", 70.0)]);
    assert_eq!(chained.len(), 1);
    // The same poor face next to a clear match joins exactly that group.
    bridge.embedding = face("X", 10.0).embedding;
    let groups = face_clustering::initial(vec![face("A", 0.0), bridge, face("D", 150.0)]);
    assert_eq!(groups.len(), 2);
    assert!(
        groups
            .iter()
            .any(|g| g.len() == 2 && g.iter().any(|f| f.id == "A"))
    );
    // Tiny faces are treated the same way.
    let mut tiny = face("T", 200.0);
    tiny.pixels = Some(18.0);
    assert!(tiny.low_quality() && !face("A", 0.0).low_quality());
}

#[test]
fn poor_faces_do_not_bridge_groups_on_regrouping_and_several_can_join_one_group() {
    let poor = |id: &str, angle: f64| {
        let mut f = face(id, angle);
        f.sharpness = Some(5.0);
        f
    };
    // Two poor faces of the same person both join the clear group.
    let groups = face_clustering::initial(vec![
        face("A", 0.0),
        poor("B", 8.0),
        poor("C", 12.0),
        face("D", 150.0),
    ]);
    assert_eq!(groups.len(), 2);
    assert!(groups.iter().any(|g| g.len() == 3));
    // A group that took in a poor face is compared by its clear faces only, so
    // the automatic regroup cannot merge it with a different clear person.
    let mut joined = person("A", 0.0);
    joined.faces.push(poor("B", 35.0));
    assert!(face_clustering::plan(&[joined.clone(), person("D", 70.0)]).is_empty());
    assert!(!face_clustering::accepts(&joined.faces, &[face("D", 70.0)]));
    // Clear faces still merge as before.
    assert_eq!(face_clustering::plan(&[joined, person("E", 20.0)]).len(), 1);
}

#[test]
fn merging_a_named_group_into_an_unnamed_one_keeps_the_name() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    separated_groups(&store);
    let initial = scouting::people(&store).unwrap();
    let group = |asset: &str| {
        initial
            .iter()
            .find(|p| p.faces[0].asset == asset)
            .unwrap()
            .id
            .clone()
    };
    let (a, b, c, d) = (group("A"), group("B"), group("C"), group("D"));
    scouting::feedback(&store, "name", json!({"person":b,"label":"Alex Morgan"})).unwrap();
    // The name field is left blank while merging the named group in.
    scouting::feedback(
        &store,
        "review_person",
        json!({"keep":a,"remove":[b],"label":"","owner":false}),
    )
    .unwrap();
    let merged = scouting::people(&store).unwrap();
    assert_eq!(
        merged.iter().find(|p| p.id == a).unwrap().label.as_deref(),
        Some("Alex Morgan")
    );
    // Two different names merged with a blank field stay unnamed: no guess.
    scouting::feedback(&store, "name", json!({"person":c,"label":"Sam Morgan"})).unwrap();
    scouting::feedback(&store, "name", json!({"person":d,"label":"Jamie Morgan"})).unwrap();
    scouting::feedback(&store, "name", json!({"person":a,"label":""})).unwrap();
    scouting::feedback(
        &store,
        "review_person",
        json!({"keep":a,"remove":[c,d],"label":"","owner":false}),
    )
    .unwrap();
    let label = scouting::people(&store)
        .unwrap()
        .into_iter()
        .find(|p| p.id == a)
        .unwrap()
        .label;
    assert!(label.as_deref().is_none_or(str::is_empty), "{label:?}");
}

#[test]
fn hidden_gallery_restores_one_person_without_undoing_later_reviews() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    separated_groups(&store);
    let rows = scouting::people(&store).unwrap();
    let a = &rows[0].id;
    let b = &rows[1].id;
    let c = &rows[2].id;
    let d = &rows[3].id;
    scouting::feedback(&store, "hide", json!({"people":[a,b],"only_unnamed":true})).unwrap();
    scouting::feedback(
        &store,
        "review_person",
        json!({"keep":c,"remove":[],"label":"Lee Park","owner":true,"dismissed":[d]}),
    )
    .unwrap();
    assert!(scouting::feedback(&store, "hide", json!({"people":[c],"only_unnamed":true})).is_err());
    assert_eq!(
        scouting::people_for_review(&store)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let full = scouting::review_groups(&store, true).unwrap();
    assert_eq!(
        full["groups"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|g| g["hidden"] == true)
            .count(),
        2
    );
    scouting::feedback(&store, "restore", json!({"person":a})).unwrap();
    let visible = scouting::people(&store).unwrap();
    assert!(visible.iter().any(|g| &g.id == a));
    assert!(!visible.iter().any(|g| &g.id == b));
    assert!(
        visible
            .iter()
            .any(|g| &g.id == c && g.owner && g.different_from.contains(d))
    );
    assert!(
        visible
            .iter()
            .any(|g| &g.id == d && g.different_from.contains(c))
    );
    assert!(scouting::feedback(&store, "restore", json!({"person":a})).is_err());
    scouting::undo_last(&store).unwrap();
    assert!(
        scouting::people(&store)
            .unwrap()
            .iter()
            .all(|g| !g.owner && g.different_from.is_empty())
    );
}

#[test]
fn review_rejects_stale_membership_owner_and_dismissals_and_chains_hidden_edits() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    separated_groups(&store);
    let groups = scouting::people(&store).unwrap();
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| &groups[i].id);
    let revision = || scouting::review_groups(&store, true).unwrap()["revision"].clone();
    let stale = revision();
    scouting::feedback(&store, "merge", json!({"keep":b,"remove":c})).unwrap();
    for (remove, dismissed) in [(vec![b], vec![]), (vec![], vec![b])] {
        assert!(scouting::feedback(&store,"review_person",json!({"keep":a,"remove":remove,"dismissed":dismissed,"label":"Alex","expected_revision":stale})).is_err());
    }
    let stale = revision();
    scouting::feedback(&store, "owner", json!({"person":d})).unwrap();
    assert!(
        scouting::feedback(
            &store,
            "review_person",
            json!({"keep":a,"owner":true,"remove":[],"expected_revision":stale})
        )
        .is_err()
    );
    assert!(scouting::undo_last_checked(&store, Some(stale.as_str().unwrap().into())).is_err());
    assert!(
        scouting::people(&store)
            .unwrap()
            .iter()
            .any(|p| p.owner && &p.id == d)
    );
    let mut token = revision();
    for id in [a, b] {
        let ack = scouting::feedback_with_receipt(
            &store,
            "hide",
            json!({"people":[id],"expected_revision":token,"only_unnamed":true}),
        )
        .unwrap();
        let loaded = scouting::review_groups(&store, true).unwrap();
        assert_eq!(loaded["sequence"], ack.sequence);
        assert_eq!(loaded["revision"], ack.revision.unwrap());
        token = loaded["revision"].clone();
    }
    scouting::feedback(
        &store,
        "restore",
        json!({"person":a,"expected_revision":token}),
    )
    .unwrap();
    assert!(
        scouting::feedback(
            &store,
            "restore",
            json!({"person":b,"expected_revision":token})
        )
        .is_err()
    );
}

#[test]
fn explicit_clear_overrides_person_name_inheritance() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    separated_groups(&store);
    let groups = scouting::people(&store).unwrap();
    let (a, b) = (&groups[0].id, &groups[1].id);
    scouting::feedback(&store, "name", json!({"person":b,"label":"Alex"})).unwrap();
    scouting::feedback(
        &store,
        "review_person",
        json!({"keep":a,"remove":[b],"label":"","clear_label":true}),
    )
    .unwrap();
    assert!(
        scouting::people(&store)
            .unwrap()
            .iter()
            .all(|g| g.label.is_none())
    );
}
