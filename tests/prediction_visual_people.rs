//! Authored saved observations test provenance and projection, not role accuracy.
use library_atlas::{
    model::{Asset, FORMAT, Inventory, Metadata},
    prediction::{
        index::{self, EvidenceIndex},
        *,
    },
    scouting,
    store::Store,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn fixture(face_count: usize, source_count: usize) -> (tempfile::TempDir, Store, Vec<Vec<String>>) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "fictional-visual-people".into(),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: (0..source_count)
            .map(|n| Asset {
                id: format!("source-{n}"),
                kind: "still".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some(format!("2024-0{}-01", n + 1)),
                capture_utc: None,
                date_conflict: false,
                gps: Some([42., 8.]),
                gps_conflict: false,
                origin: "camera".into(),
            })
            .collect(),
    };
    store.write(|tx| {
        tx.execute("INSERT INTO snapshots(id,body) VALUES(?,?)",rusqlite::params![inventory.snapshot,serde_json::to_string(&inventory)?])?;
        tx.set("inventory",&inventory.snapshot)?;
        tx.set("scout_version","visual-people-fixture")?;
        for asset in &inventory.assets {
            let faces:Vec<_>=(0..face_count).map(|n| {
                let mut embedding=vec![0.;face_count]; embedding[n]=1.;
                json!({"box":[0.01+(n%5) as f64*0.19,0.01+(n/5) as f64*0.2,0.1,0.1],"detection_confidence":1.,"embedding":embedding,"thumbnail":""})
            }).collect();
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts,body) VALUES(?,?,'faces','visual-people-fixture','done',1,?)",rusqlite::params![format!("faces-{}",asset.id),asset.id,json!({"faces":faces}).to_string()])?;
        }
        Ok(())
    }).unwrap();
    scouting::freeze_identity_base(&store).unwrap();
    let faces = scouting::faces(&store).unwrap();
    let ids = inventory
        .assets
        .iter()
        .map(|a| {
            (0..face_count)
                .map(|n| {
                    faces
                        .iter()
                        .find(|f| f.asset == a.id && f.index == n)
                        .unwrap()
                        .id
                        .clone()
                })
                .collect()
        })
        .collect();
    (root, store, ids)
}
fn observation(visible: Value, people: Value) -> Value {
    json!({"medium":"photograph","layout":"single_scene","visible":visible,"documentary":[],"uncertainties":[],"person_observations":people})
}
fn visible(face: Option<&str>, subject: &str, detail: &str) -> Value {
    json!({"face_id":face,"subject":subject,"detail":detail})
}
fn person(face: &str, action: &str, interaction: &str, other: Option<&str>) -> Value {
    json!({"face_id":face,"clothing":"blue coat","action":action,"expression":"smiling","interaction":interaction,"with_face_id":other})
}
fn save(store: &Store, source: usize, observation: Value) {
    let grounded = json!({"observation":observation,"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"authored engineering fixture","native_fields":[]});
    store.write(|tx| {
        tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','visual-people-fixture','done',1,'{}',?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",rusqlite::params![format!("observe-{source}"),format!("source-{source}"),grounded.to_string()])?;
        Ok(())
    }).unwrap();
}
fn appearances(index: &EvidenceIndex) -> Vec<&EvidenceRecord> {
    index
        .evidence
        .values()
        .filter(|e| matches!(e.feature, EvidenceFeature::PersonAppearance { .. }))
        .collect()
}
fn identity(store: &Store, face: &str) -> String {
    scouting::people(store)
        .unwrap()
        .into_iter()
        .find(|p| p.faces.iter().any(|f| f.id == face))
        .unwrap()
        .id
}

#[test]
fn saved_visible_details_preserve_actor_direction_and_native_source_closure() {
    let (_root, store, faces) = fixture(3, 1);
    save(
        &store,
        0,
        observation(
            json!([
                visible(
                    Some(&faces[0][0]),
                    "older adult",
                    "An older adult wearing spectacles"
                ),
                visible(
                    Some(&faces[0][1]),
                    "person at right",
                    "A person in a green shirt"
                ),
                visible(None, "table", "A wooden table with a small cup"),
                visible(None, "people", "An unlinked child wearing a red coat")
            ]),
            json!([
                person(
                    &faces[0][0],
                    "extends an arm",
                    "hands a cup",
                    Some(&faces[0][1])
                ),
                person(
                    &faces[0][1],
                    "reaches for a cup",
                    "takes the cup",
                    Some(&faces[0][0])
                )
            ]),
        ),
    );
    let index = index::build(&store).unwrap();
    let rows = appearances(&index);
    assert_eq!(
        rows.len(),
        2,
        "No appearance is invented for the third native face"
    );
    let left = identity(&store, &faces[0][0]);
    let right = identity(&store, &faces[0][1]);
    for row in rows {
        row.validate().unwrap();
        assert_eq!(row.producer_version, PERSON_APPEARANCE_VERSION);
        assert_eq!(row.root_sources, BTreeSet::from(["source-0".into()]));
        assert_eq!(row.copy_units, BTreeSet::from(["source-0".into()]));
        assert_eq!(row.episode_units.len(), 1);
        assert!(row.observed.start.is_some());
        assert_eq!(row.binding, BindingReliability::SourceBound);
        assert_eq!(row.transcription, TranscriptionQuality::NotApplicable);
        let EvidenceFeature::PersonAppearance {
            subject,
            description,
            clothing,
            action,
            expression,
            interaction,
            with_subject,
            scene,
        } = &row.feature
        else {
            unreachable!()
        };
        assert_eq!(scene, "Detected people with source-supported presence: 3.");
        assert!(!scene.contains("wooden table"));
        assert!(!scene.contains("unlinked child") && !scene.contains("red coat"));
        assert_eq!(clothing, "blue coat");
        assert_eq!(expression, "smiling");
        if subject.id == left {
            assert_eq!(with_subject.as_ref().unwrap().id, right);
            assert!(description.contains("older adult") && description.contains("spectacles"));
            assert_eq!(action, "extends an arm");
            assert_eq!(interaction, "hands a cup");
        } else {
            assert_eq!(subject.id, right);
            assert_eq!(with_subject.as_ref().unwrap().id, left);
            assert_eq!(action, "reaches for a cup");
            assert_eq!(interaction, "takes the cup");
        }
        assert_eq!(
            row.dependencies
                .iter()
                .filter(|d| d.kind == DependencyKind::Entity)
                .map(|d| d.id.clone())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([left.clone(), right.clone()])
        );
        assert_eq!(
            row.sources
                .iter()
                .filter_map(|s| s.region_id.clone())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([faces[0][0].clone(), faces[0][1].clone()])
        );
    }
    assert_eq!(
        index
            .evidence
            .values()
            .filter(|e| matches!(
                &e.feature,
                EvidenceFeature::Context {
                    feature: ContextFeature::Copresence,
                    ..
                }
            ))
            .count(),
        1,
        "Crowd remains one contextual record, not a pair clique"
    );
}

#[test]
fn unlinked_human_narrative_in_any_language_never_becomes_an_actors_scene() {
    for unlinked in [
        "माँ बच्चे को खाना खिला रही है",
        "母亲正给孩子喂饭",
        "Una madre está alimentando a su hijo",
        "A mother is feeding her child",
    ] {
        let (_root, store, faces) = fixture(2, 1);
        save(
            &store,
            0,
            observation(
                json!([
                    visible(Some(&faces[0][0]), "व्यक्ति", "नीला कोट पहने व्यक्ति"),
                    visible(Some(&faces[0][1]), "人物", "穿绿色外套的人"),
                    // English object subject used to bypass the old human denylist.
                    visible(None, "table", unlinked),
                ]),
                json!([person(&faces[0][0], "कप पकड़ता है", "", None)]),
            ),
        );
        let raw = library_atlas::visual::records(&store).unwrap();
        let index = index::build(&store).unwrap();
        let rows = appearances(&index);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(
            |r| matches!(&r.feature, EvidenceFeature::PersonAppearance {description,action,..}
            if description.contains("नीला कोट") && action == "कप पकड़ता है")
        ));
        assert!(rows.iter().any(
            |r| matches!(&r.feature, EvidenceFeature::PersonAppearance {description,..}
            if description.contains("穿绿色外套的人"))
        ));
        for row in rows {
            let EvidenceFeature::PersonAppearance { scene, .. } = &row.feature else {
                unreachable!()
            };
            assert_eq!(scene, "Detected people with source-supported presence: 2.");
            assert!(!scene.contains(unlinked));
            row.validate().unwrap();
        }
        assert_eq!(
            library_atlas::visual::records(&store).unwrap(),
            raw,
            "The original unlinked narrative remains available in immutable saved observations"
        );
    }
}

#[test]
fn documents_displays_collages_and_unknown_faces_do_not_create_person_appearance() {
    for (medium, layout) in [
        ("document", "text_dominant"),
        ("screenshot", "single_scene"),
        ("illustration", "single_scene"),
        ("photograph", "multiple_panels"),
        ("mixed_or_unclear", "single_scene"),
    ] {
        let (_root, store, faces) = fixture(2, 1);
        let mut observed = observation(
            json!([visible(
                Some(&faces[0][0]),
                "person",
                "Standing in a blue coat"
            )]),
            json!([person(&faces[0][0], "standing", "", None)]),
        );
        observed["medium"] = json!(medium);
        observed["layout"] = json!(layout);
        save(&store, 0, observed);
        assert!(
            appearances(&index::build(&store).unwrap()).is_empty(),
            "{medium}/{layout}"
        );
    }
    let (_root, store, faces) = fixture(3, 1);
    save(
        &store,
        0,
        observation(
            json!([
                visible(Some(&faces[0][0]), "person", "A person shown on a monitor"),
                visible(Some(&faces[0][1]), "person", "A person beside the monitor"),
                visible(
                    Some("unknown-native-face"),
                    "person",
                    "An unbound older adult"
                )
            ]),
            json!([
                person(&faces[0][0], "shown on a monitor", "", None),
                person(
                    &faces[0][1],
                    "standing beside a monitor",
                    "waves at the screen",
                    Some(&faces[0][0])
                ),
                person("unknown-native-face", "standing", "", None)
            ]),
        ),
    );
    let index = index::build(&store).unwrap();
    let rows = appearances(&index);
    assert_eq!(rows.len(), 1);
    let EvidenceFeature::PersonAppearance {
        subject,
        with_subject,
        interaction,
        description,
        ..
    } = &rows[0].feature
    else {
        unreachable!()
    };
    assert_eq!(subject.id, identity(&store, &faces[0][1]));
    assert!(with_subject.is_none() && interaction.is_empty());
    assert!(!description.contains("unbound"));
}

#[test]
fn unknown_or_self_target_never_borrows_another_present_person() {
    let (_root, store, faces) = fixture(3, 1);
    for target in ["missing-face", faces[0][0].as_str()] {
        save(
            &store,
            0,
            observation(
                json!([]),
                json!([person(
                    &faces[0][0],
                    "extends an arm",
                    "hands a cup",
                    Some(target)
                )]),
            ),
        );
        let index = index::build(&store).unwrap();
        let rows = appearances(&index);
        assert_eq!(rows.len(), 1);
        let EvidenceFeature::PersonAppearance {
            with_subject,
            interaction,
            action,
            ..
        } = &rows[0].feature
        else {
            unreachable!()
        };
        assert!(with_subject.is_none() && interaction.is_empty());
        assert_eq!(action, "extends an arm");
        assert_eq!(rows[0].dependencies.len(), 1);
    }
}

#[test]
fn merged_native_faces_have_one_actor_and_conflicting_targets_stay_unattributed() {
    let (_root, store, faces) = fixture(4, 1);
    let keep = identity(&store, &faces[0][0]);
    let remove = identity(&store, &faces[0][1]);
    scouting::feedback(&store, "merge", json!({"keep":keep,"remove":remove})).unwrap();
    let observed = observation(
        json!([
            visible(Some(&faces[0][0]), "person", "A blue coat"),
            visible(Some(&faces[0][1]), "person", "A green scarf")
        ]),
        json!([
            person(
                &faces[0][0],
                "extends an arm",
                "hands a cup",
                Some(&faces[0][2])
            ),
            person(
                &faces[0][1],
                "turns toward another person",
                "holds a hand",
                Some(&faces[0][3])
            )
        ]),
    );
    save(&store, 0, observed.clone());
    let index = index::build(&store).unwrap();
    let rows = appearances(&index);
    assert_eq!(rows.len(), 1);
    let EvidenceFeature::PersonAppearance {
        subject,
        with_subject,
        interaction,
        description,
        scene,
        ..
    } = &rows[0].feature
    else {
        unreachable!()
    };
    assert_eq!(subject.id, keep);
    assert!(with_subject.is_none());
    assert!(interaction.contains("hands a cup") && interaction.contains("holds a hand"));
    assert!(description.contains("blue coat") && description.contains("green scarf"));
    assert!(scene.starts_with("Detected people with source-supported presence: 3."));
    let previous = rows[0].clone();
    let mut reordered = observed;
    reordered["visible"].as_array_mut().unwrap().reverse();
    reordered["person_observations"]
        .as_array_mut()
        .unwrap()
        .reverse();
    save(&store, 0, reordered);
    assert_eq!(&previous, appearances(&index::build(&store).unwrap())[0]);
}

#[test]
fn maximum_saved_rows_are_bounded_and_copy_families_remain_one_source_unit() {
    let (_root, store, faces) = fixture(12, 2);
    for (source, faces) in faces.iter().enumerate() {
        save(
            &store,
            source,
            observation(
                Value::Array(
                    faces
                        .iter()
                        .take(6)
                        .map(|f| visible(Some(f), "person", "A visible blue garment"))
                        .collect(),
                ),
                Value::Array(
                    faces
                        .iter()
                        .skip(6)
                        .take(3)
                        .map(|f| person(f, "standing", "", None))
                        .collect(),
                ),
            ),
        );
    }
    store.write(|tx| {tx.execute("INSERT INTO lineage(left_asset,right_asset,kind,basis,confirmed) VALUES('source-0','source-1','fictional-copy','authored',1)",[])?;Ok(())}).unwrap();
    let index = index::build(&store).unwrap();
    let rows = appearances(&index);
    assert_eq!(rows.len(), 2 * PERSON_APPEARANCE_ROW_LIMIT);
    for row in &rows {
        assert_eq!(row.copy_units, BTreeSet::from(["source-0".into()]));
        let EvidenceFeature::PersonAppearance { scene, .. } = &row.feature else {
            unreachable!()
        };
        assert!(scene.starts_with("Detected people with source-supported presence: 12."));
        row.validate().unwrap();
    }
    let mut counts = BTreeMap::<String, usize>::new();
    for row in rows {
        *counts
            .entry(row.root_sources.first().unwrap().clone())
            .or_default() += 1;
    }
    assert!(counts.values().all(|n| *n == PERSON_APPEARANCE_ROW_LIMIT));
}

#[test]
fn typed_person_evidence_rejects_empty_payload_invalid_bindings_and_unbounded_text() {
    let (_root, store, faces) = fixture(2, 1);
    save(
        &store,
        0,
        observation(
            json!([]),
            json!([person(&faces[0][0], "standing", "", None)]),
        ),
    );
    let index = index::build(&store).unwrap();
    let original = appearances(&index)[0].clone();
    let mut raw = serde_json::to_value(&original).unwrap();
    let feature = raw["feature"].clone();
    for (key, value) in [
        (
            "description",
            json!("x".repeat(PERSON_APPEARANCE_DESCRIPTION_LIMIT + 1)),
        ),
        (
            "clothing",
            json!("x".repeat(PERSON_APPEARANCE_DETAIL_LIMIT + 1)),
        ),
        (
            "scene",
            json!("x".repeat(PERSON_APPEARANCE_SCENE_LIMIT + 1)),
        ),
        ("action", json!("standing\nthen sitting")),
        (
            "subject",
            json!({"kind":"animal","id":"animal","generation":"fixture","membership_revision":null}),
        ),
        ("with_subject", feature["subject"].clone()),
    ] {
        raw["feature"] = feature.clone();
        raw["feature"][key] = value;
        let mut row: EvidenceRecord = serde_json::from_value(raw.clone()).unwrap();
        row.id = row.content_id().unwrap();
        assert!(row.validate().is_err(), "accepted invalid {key}");
    }
    raw["feature"] = feature;
    for key in [
        "description",
        "clothing",
        "action",
        "expression",
        "interaction",
    ] {
        raw["feature"][key] = json!("");
    }
    let mut empty: EvidenceRecord = serde_json::from_value(raw).unwrap();
    empty.id = empty.content_id().unwrap();
    assert!(
        empty.validate().is_err(),
        "Scene/count alone cannot create a person's appearance"
    );
}

#[test]
fn absent_model_preference_preserves_legacy_candidate_serialization() {
    let subject = json!({"kind":"person","id":"fictional-person","generation":"fixture","membership_revision":null});
    let legacy = json!({"id":"candidate","predicate":"friend_of","subject":subject,"object":null,"value":{"kind":"role"},"role_group":"social","compatible_with":[],"support":[],"opposition":[],"binding":"source_bound","assessment":"unsupported","assessment_method":"fixture","assessment_reason":"authored","evidence_tier":0,"net_independent_support":0,"leading":false});
    let mut candidate: Candidate = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(candidate.model_preference, None);
    assert_eq!(serde_json::to_value(&candidate).unwrap(), legacy);
    let old = fingerprint(&candidate).unwrap();
    candidate.model_preference = Some(false);
    assert_eq!(
        serde_json::to_value(&candidate).unwrap()["model_preference"],
        false
    );
    assert_ne!(fingerprint(&candidate).unwrap(), old);
}
