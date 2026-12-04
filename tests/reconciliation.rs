mod support;
use support::FixtureStore;

use library_atlas::reconcile;
use serde_json::json;
#[test]
fn reconciliation_rejects_missing_invented_and_out_of_packet_citations() {
    let good = json!({"findings":[{"description":"A forwarded invitation names a recipient; attendance is unresolved.","status":"source_description","source_ids":["source-1"],"conflicting_source_ids":[],"alternatives":[]}],"limitations":["Only one source."]});
    let allowed = vec!["source-1".into()];
    assert!(reconcile::validate(&good, &allowed).is_ok());
    let mut bad = good.clone();
    bad["findings"][0]["source_ids"] = json!(["made-up"]);
    assert!(reconcile::validate(&bad, &allowed).is_err());
    bad = good.clone();
    bad["findings"][0]["source_ids"] = json!([]);
    assert!(reconcile::validate(&bad, &allowed).is_err());
    bad = good.clone();
    bad["findings"][0]["conflicting_source_ids"] = json!(["outside"]);
    assert!(reconcile::validate(&bad, &allowed).is_err());
    bad = good.clone();
    bad["owner"] = json!("invented owner");
    assert!(reconcile::validate(&bad, &allowed).is_err());
    bad = good;
    bad["findings"][0]["status"] = json!("proven");
    assert!(reconcile::validate(&bad, &allowed).is_err());
}
#[test]
fn low_confidence_readings_are_preserved_locally_but_withheld_from_reconciliation() {
    let native = json!({"ocr":[{"text":"Date: 1 May 2024","confidence":0.5}]});
    let ctx = library_atlas::grounding::context(&[], &native);
    let body = json!({"medium":"document","layout":"text_dominant","visible":[],"documentary":[{"subject":"unspecified","role":"Date","value":"1 May 2024","quote":null,"ocr_ids":["T1"]}],"uncertainties":["The reading 1 May 2024 needs review."]});
    let mut grounded = library_atlas::grounding::validate(&body, &ctx).unwrap();
    assert_eq!(
        grounded.observation.documentary[0].quote,
        "Date: 1 May 2024"
    );
    let source = reconcile::packet_source(&grounded, &native);
    assert!(!source.to_string().contains("1 May 2024"));
    assert_eq!(source["withheld_fields"].as_array().unwrap().len(), 1);
    assert!(
        source["observation"]["documentary"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    grounded.transcription_status[0] = "matched_native_ocr".into();
    assert!(
        !reconcile::packet_source(&grounded, &native)
            .to_string()
            .contains("1 May 2024")
    );
}
#[test]
fn short_citations_resolve_to_the_exact_original_sources() {
    let packet = reconcile::Packet {
        id: "packet".into(),
        focus: "fixture".into(),
        assets: vec!["original-a".into(), "original-b".into()],
        body: json!({}),
    };
    let mut body = json!({"findings":[{"description":"The sources disagree.","status":"contradicted","source_ids":["S1"],"conflicting_source_ids":["S2"],"alternatives":[]}],"limitations":[]});
    let checked = reconcile::validate_and_resolve(&body, &packet).unwrap();
    assert_eq!(checked["findings"][0]["source_ids"], json!(["original-a"]));
    assert_eq!(
        checked["findings"][0]["conflicting_source_ids"],
        json!(["original-b"])
    );
    body["findings"][0]["source_ids"] = json!(["S3"]);
    assert!(reconcile::validate_and_resolve(&body, &packet).is_err());
}

#[test]
fn uncited_document_scene_text_cannot_bypass_the_documentary_channel() {
    let native = json!({"ocr":[{"text":"Event: Workshop","confidence":1.0}]});
    let ctx = library_atlas::grounding::context(&[], &native);
    let body = json!({"medium":"document","layout":"single_scene","visible":[{"subject":"Footer","detail":"A date '8-1-09' is printed below.","face_id":null}],"documentary":[],"uncertainties":[]});
    assert!(library_atlas::grounding::validate(&body, &ctx).is_err());
    let mut valid = body.clone();
    valid["visible"] = json!([]);
    let mut grounded = library_atlas::grounding::validate(&valid, &ctx).unwrap();
    // Old saved observations remain inspectable and still need downstream defense.
    grounded.observation.visible = serde_json::from_value(body["visible"].clone()).unwrap();
    let source = reconcile::packet_source(&grounded, &native);
    assert_eq!(grounded.observation.visible.len(), 1);
    assert_eq!(source["document_scene_descriptions_withheld"], 1);
    assert!(!source.to_string().contains("8-1-09"));
    assert_eq!(source["native_fields"][0]["value"], "Workshop");
}

#[test]
fn identity_rejections_change_semantic_revision_while_names_do_not() {
    use library_atlas::{inventory, scouting, store::Store};
    use std::{fs, io::Write};
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("input.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for i in 0..2 {
        zip.start_file(format!("{i}.png"), zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(format!("fixture{i}").as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let mut store = Store::open(&dir.path().join("run")).unwrap();
    let inv = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    for (i, a) in inv.assets.iter().enumerate() {
        let body = json!({"faces":[{"box":[0.1,0.2,0.3,0.4],"detection_confidence":1.0,"embedding":if i==0 {vec![1.0,0.0]} else {vec![0.0,1.0]},"thumbnail":""}]});
        store
            .seed(
                "INSERT INTO observations VALUES(?,?,'faces','fixture','done',?,NULL,1)",
                rusqlite::params![a.id, a.id, body.to_string()],
            )
            .unwrap();
    }
    let groups = scouting::people(&store).unwrap();
    let original = reconcile::input_revision(&store).unwrap();
    scouting::feedback(
        &store,
        "name",
        json!({"person":groups[0].id,"label":"Nickname"}),
    )
    .unwrap();
    assert_eq!(original, reconcile::input_revision(&store).unwrap());
    scouting::feedback(
        &store,
        "reject",
        json!({"left":groups[0].id,"right":groups[1].id}),
    )
    .unwrap();
    assert_ne!(original, reconcile::input_revision(&store).unwrap());
    scouting::undo_last(&store).unwrap();
    assert_eq!(original, reconcile::input_revision(&store).unwrap());
}

#[test]
fn repair_packet_factoring_round_trips_every_source_value() {
    let policy = "tentative face identity link; does not establish physical co-presence";
    let method =
        "literal printed label/value split; unverified OCR, no owner or person link inferred";
    let source = serde_json::json!({"source_id":"S1","native_field_method":method,"native_ocr":[{"text":"Avery · २०२४ · 12 May","confidence":0.51}],"tentative_face_identity_links":[{"native_face_id":"F123","person_id":"P456","participant_owner_label":false,"status":policy}],"warnings":[]});
    let mut other = source.clone();
    other["source_id"] = serde_json::json!("S2");
    other["tentative_face_identity_links"][0]["participant_owner_label"] = serde_json::json!(true);
    let original = serde_json::json!({"focus":"fixture","sources":[source,other],"statistics":{"sources_in_packet":2}});
    let mut compact = library_atlas::reconcile::repair_packet(&original);
    assert!(compact.to_string().len() < original.to_string().len());
    let policies = compact
        .as_object_mut()
        .unwrap()
        .remove("shared_source_policies")
        .unwrap();
    for source in compact["sources"].as_array_mut().unwrap() {
        source["native_field_method"] = policies["native_field_method"].clone();
        for link in source["tentative_face_identity_links"]
            .as_array_mut()
            .unwrap()
        {
            link["status"] = policies["face_identity_link_status"].clone();
        }
    }
    assert_eq!(compact, original);
}

#[test]
fn repair_factoring_never_changes_distinct_or_missing_policies() {
    let no_sources = serde_json::json!({"focus":"fixture"});
    assert_eq!(
        library_atlas::reconcile::repair_packet(&no_sources),
        no_sources
    );
    let original = serde_json::json!({"sources":[{"native_field_method":"method one","tentative_face_identity_links":[{"status":"tentative"}]},{"native_field_method":"method two","tentative_face_identity_links":[{"status":"different"}]}]});
    assert_eq!(library_atlas::reconcile::repair_packet(&original), original);
    let missing = serde_json::json!({"sources":[{"native_field_method":"method","tentative_face_identity_links":[{"status":"tentative"}]},{"tentative_face_identity_links":[{}]}]});
    assert_eq!(library_atlas::reconcile::repair_packet(&missing), missing);
    let no_links = serde_json::json!({"sources":[{"tentative_face_identity_links":[{"status":"tentative"},{"status":"tentative"}]},{"source_id":"S2"}]});
    let factored = library_atlas::reconcile::repair_packet(&no_links);
    assert_eq!(factored["sources"][1], no_links["sources"][1]);
}
