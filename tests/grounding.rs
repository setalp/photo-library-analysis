use library_atlas::grounding;
use serde_json::json;

#[test]
fn compact_confidence_does_not_round_uncertain_readings_above_the_review_threshold() {
    let ctx = library_atlas::grounding::context(
        &[],
        &json!({"ocr":[{"text":"Date: 14 May","confidence":0.7999}]}),
    );
    assert_eq!(ctx["ocr"][0]["confidence"], 0.79);
    assert_eq!(
        library_atlas::grounding::literal_fields(&ctx)[0].status,
        "low_confidence_ocr_unverified"
    );
}
fn document() -> serde_json::Value {
    json!({"medium":"document","layout":"text_dominant","visible":[],"documentary":[{"subject":"Alex River","role":"booking date","value":"25 April","quote":"Alex River: 25 April","ocr_ids":["T1"]}],"uncertainties":[]})
}
fn context() -> serde_json::Value {
    json!({"faces":[{"id":"F1","box":[0.1,0.1,0.2,0.2]}],"ocr":[{"id":"T1","text":"Alex River: 25 April"}]})
}
#[test]
fn literal_document_subject_and_date_keep_their_evidence_role() {
    let result = grounding::validate(&document(), &context()).unwrap();
    assert_eq!(result.observation.documentary[0].subject, "Alex River");
    assert_eq!(result.observation.documentary[0].value, "25 April");
    assert_eq!(result.transcription_status, ["matched_native_ocr"]);
    assert!(result.rejected_fields.is_empty());
}

#[test]
fn a_holder_named_elsewhere_on_the_document_keeps_its_fields_as_a_likely_reading() {
    let context = json!({"faces":[],"ocr":[{"id":"T1","text":"Guest: Alex River"},{"id":"T2","text":"Payment due: 25 April"}]});
    let mut body = document();
    body["documentary"][0] = json!({"subject":"Alex River","role":"Payment due","value":"25 April","quote":null,"ocr_ids":["T1","T2"]});
    let grounded = grounding::validate(&body, &context).unwrap();
    // Guess-first: the name is printed on this source, so the link is kept and flagged.
    assert_eq!(grounded.observation.documentary[0].subject, "Alex River");
    assert_eq!(grounded.observation.documentary[0].value, "25 April");
    assert!(
        grounded
            .warnings
            .iter()
            .any(|w| w.contains("likely reading"))
    );
    // A subject printed nowhere on the source is still removed.
    body["documentary"][0]["subject"] = json!("Jordan Lake");
    let grounded = grounding::validate(&body, &context).unwrap();
    assert_eq!(grounded.observation.documentary[0].subject, "unspecified");
}
#[test]
fn a_model_supplied_label_for_an_unlabelled_value_is_kept_and_marked_inferred() {
    let context = json!({"faces":[],"ocr":[{"id":"T1","text":"Alex River"},{"id":"T2","text":"14 March 1990"}]});
    let mut body = document();
    body["documentary"][0] = json!({"subject":"Alex River","role":"date of birth","value":"14 March 1990","quote":null,"ocr_ids":["T2"]});
    let grounded = grounding::validate(&body, &context).unwrap();
    assert_eq!(grounded.observation.documentary[0].role, "date of birth");
    assert_eq!(grounded.observation.documentary[0].subject, "Alex River");
    assert_eq!(grounded.field_role_status, ["model_inferred_label"]);
}
#[test]
fn invented_names_dates_citations_and_geometry_do_not_become_source_facts() {
    for (field, value) in [("value", json!("26 April")), ("ocr_ids", json!(["T2"]))] {
        let mut body = document();
        body["documentary"][0][field] = value;
        let result = grounding::validate(&body, &context()).unwrap();
        assert!(result.observation.documentary.is_empty());
        assert_eq!(result.rejected_fields.len(), 1);
    }
    let mut claimed = document();
    claimed["documentary"][0]["subject"] = json!("the library owner");
    let unlinked = grounding::validate(&claimed, &context()).unwrap();
    assert_eq!(unlinked.observation.documentary[0].subject, "unspecified");
    assert_eq!(unlinked.observation.documentary[0].value, "25 April");
    let mut body = document();
    body["visible"] =
        json!([{"subject":"person at left","detail":"wearing a coat","face_id":"invented"}]);
    body["medium"] = json!("photograph");
    body["layout"] = json!("single_scene");
    let result = grounding::validate(&body, &context()).unwrap();
    assert_eq!(result.observation.visible[0].face_id, None);
    body["visible"][0]["face_point"] = json!([100, 200]);
    assert!(grounding::validate(&body, &context()).is_err());
}

#[test]
fn document_scene_leakage_is_rejected_before_a_result_is_saved() {
    let mut body = document();
    body["visible"] =
        json!([{"subject":"Header","detail":"SUDOKU and a printed date.","face_id":null}]);
    assert!(grounding::validate(&body, &context()).is_err());
    body["medium"] = json!("screenshot");
    assert!(grounding::validate(&body, &context()).is_err());
    body["medium"] = json!("photograph");
    body["layout"] = json!("single_scene");
    body["visible"][0]["detail"] = json!("A grid of square windows.");
    assert!(grounding::validate(&body, &context()).is_ok());
    body["layout"] = json!("text_dominant");
    body["visible"] = json!([]);
    assert!(grounding::validate(&body, &context()).is_err());
    body["medium"] = json!("document");
    assert!(grounding::validate(&body, &context()).is_ok());
}
#[test]
fn visual_text_readings_remain_unverified_and_collages_do_not_establish_presence() {
    let mut body = document();
    body["documentary"][0]["ocr_ids"] = json!([]);
    body["layout"] = json!("multiple_panels");
    let result = grounding::validate(&body, &context()).unwrap();
    assert_eq!(result.transcription_status, ["visual_reading_unverified"]);
    assert!(result.warnings.iter().any(|s| s.contains("co-presence")));
    let schema = grounding::schema(&context()).unwrap();
    assert_eq!(
        schema["properties"]["visible"]["items"]["properties"]["face_id"]["enum"],
        json!([null, "F1"])
    );
}
#[test]
fn punctuation_diacritics_and_name_boundaries_are_not_erased_by_validation() {
    for (source, value) in [
        ("Amount: 10.0", "1.00"),
        ("Date: 04/05/2024", "04052024"),
        ("नाम: आरव", "आराव"),
        ("नाम: रामा", "राम"),
        ("Name: Cafe\u{301}", "Cafe"),
    ] {
        let mut body = document();
        body["documentary"][0]["subject"] = json!("unspecified");
        body["documentary"][0]["quote"] = json!(source);
        body["documentary"][0]["value"] = json!(value);
        let ctx = json!({"faces":[],"ocr":[{"id":"T1","text":source}]});
        assert!(
            grounding::validate(&body, &ctx)
                .unwrap()
                .observation
                .documentary
                .is_empty()
        );
    }
    let mut body = document();
    body["documentary"][0] = json!({"subject":"Ann","role":"Host","value":"Joanne","quote":"Host: Joanne","ocr_ids":["T1"]});
    let ctx = json!({"faces":[],"ocr":[{"id":"T1","text":"Host: Joanne"}]});
    let checked = grounding::validate(&body, &ctx).unwrap();
    assert_eq!(checked.observation.documentary[0].subject, "unspecified");
    assert_eq!(checked.observation.documentary[0].role, "Host");
}
#[test]
fn source_quotes_are_copied_exactly_without_model_retranscription() {
    let mut body = document();
    body["documentary"][0]["quote"] = serde_json::Value::Null;
    let checked = grounding::validate(&body, &context()).unwrap();
    assert_eq!(
        checked.observation.documentary[0].quote,
        "Alex River: 25 April"
    );
    assert_eq!(checked.transcription_status, ["copied_native_ocr"]);
    for refs in [json!([]), json!(["missing"])] {
        body["documentary"][0]["ocr_ids"] = refs;
        assert!(
            grounding::validate(&body, &context())
                .unwrap()
                .observation
                .documentary
                .is_empty()
        );
    }
}
#[test]
fn short_model_face_references_resolve_only_through_the_native_map() {
    let face = library_atlas::scouting::Face {
        id: "native-stable-face-digest".into(),
        asset: "source".into(),
        index: 0,
        box_normalized: vec![0.1, 0.2, 0.3, 0.4],
        detection_confidence: 0.99,
        embedding: vec![],
        thumbnail: String::new(),
        pixels: None,
        sharpness: None,
    };
    let ctx = grounding::context(&[face], &json!({"ocr":[]}));
    let prompt = grounding::prompt(&ctx).unwrap();
    assert!(!prompt.contains("native-stable-face-digest"));
    assert!(prompt.contains("F1"));
    let body = json!({"medium":"photograph","layout":"single_scene","visible":[{"subject":"person at left","detail":"wearing a coat","face_id":"F1"}],"documentary":[],"uncertainties":[]});
    assert_eq!(
        grounding::validate(&body, &ctx)
            .unwrap()
            .observation
            .visible[0]
            .face_id
            .as_deref(),
        Some("native-stable-face-digest")
    );
}
#[test]
fn low_confidence_ocr_remains_an_unresolved_reading_even_when_the_model_agrees() {
    let mut ctx = context();
    ctx["ocr"][0]["confidence"] = json!(0.5);
    let checked = grounding::validate(&document(), &ctx).unwrap();
    assert_eq!(
        checked.transcription_status,
        ["low_confidence_ocr_unverified"]
    );
    assert!(
        checked
            .warnings
            .iter()
            .any(|w| w.contains("unresolved transcription"))
    );
}
#[test]
fn literal_native_fields_survive_model_omissions_without_invented_subject_links() {
    let ctx = json!({"faces":[],"ocr":[{"id":"T1","text":"Reserva a nombre de: Lucía Prado","confidence":1.0},{"id":"T2","text":"Fecha del evento: 14/05/2024","confidence":0.5},{"id":"T3","text":"https://example.invalid"},{"id":"T4","text":"12:30"}]});
    let body = json!({"medium":"document","layout":"text_dominant","visible":[],"documentary":[],"uncertainties":[]});
    let checked = grounding::validate(&body, &ctx).unwrap();
    assert_eq!(checked.native_fields.len(), 2);
    assert_eq!(checked.native_fields[0].label, "Reserva a nombre de");
    assert_eq!(checked.native_fields[0].value, "Lucía Prado");
    assert_eq!(
        checked.native_fields[1].status,
        "low_confidence_ocr_unverified"
    );
    assert!(checked.observation.documentary.is_empty());
}

fn fixture_face(i: usize, side: f64) -> library_atlas::scouting::Face {
    library_atlas::scouting::Face {
        id: format!("springfield-face-{i}"),
        asset: "source".into(),
        index: i,
        box_normalized: vec![0.01 * i as f64, 0.1, side, side],
        detection_confidence: 0.9,
        embedding: vec![],
        thumbnail: String::new(),
        pixels: None,
        sharpness: None,
    }
}

#[test]
fn the_model_reads_no_engine_ids_or_empty_omission_counts() {
    let mut ctx = grounding::context(&[fixture_face(0, 0.2)], &json!({"ocr":[]}));
    ctx["animal_scene_contract"] = json!("animal-scene-fixture");
    ctx["animal_source_id"] = json!("a".repeat(64));
    ctx["animal_aliases"] = json!({"A1":"animal-private-id"});
    ctx["animals"] = json!([{"id":"A1","box":[0.3,0.2,0.4,0.5]}]);
    let prompt = grounding::prompt(&ctx).unwrap();
    for hidden in [
        "aaaaaaaa",
        "animal-private-id",
        "animal-scene-fixture",
        "springfield-face-0",
        "coordinate_space",
        "face_regions_omitted",
        "ocr_regions_omitted",
    ] {
        assert!(!prompt.contains(hidden), "{hidden}");
    }
    assert!(prompt.contains("\"F1\""));
    // A real omission is still a hint worth reading.
    ctx["ocr_regions_omitted"] = json!(3);
    assert!(
        grounding::prompt(&ctx)
            .unwrap()
            .contains("\"ocr_regions_omitted\":3")
    );
}

#[test]
fn crowd_photos_keep_the_largest_faces_in_detection_order() {
    let d = tempfile::tempdir().unwrap();
    let s = library_atlas::store::Store::open(d.path()).unwrap();
    let cap = library_atlas::workflow::MAX_CONTEXT_FACES;
    // Faces 0, 2, 4, ... are larger than their odd neighbours.
    let faces: Vec<_> = (0..cap * 2)
        .map(|i| fixture_face(i, if i % 2 == 0 { 0.2 } else { 0.05 }))
        .collect();
    let ctx = library_atlas::workflow::image_context(&s, &faces, &json!({"ocr":[]})).unwrap();
    let kept: Vec<_> = ctx["face_aliases"]
        .as_object()
        .unwrap()
        .values()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let mut expected: Vec<_> = (0..cap * 2)
        .step_by(2)
        .map(|i| format!("springfield-face-{i}"))
        .collect();
    expected.sort();
    let mut sorted = kept.clone();
    sorted.sort();
    assert_eq!(sorted, expected);
    assert_eq!(ctx["face_regions_omitted"], cap);
    assert_eq!(ctx["face_aliases"]["F1"], "springfield-face-0");
    assert_eq!(ctx["face_aliases"]["F2"], "springfield-face-2");
    // A photo within the cap is unchanged.
    let few = library_atlas::workflow::image_context(&s, &faces[..3], &json!({"ocr":[]})).unwrap();
    assert_eq!(few["face_aliases"].as_object().unwrap().len(), 3);
}
