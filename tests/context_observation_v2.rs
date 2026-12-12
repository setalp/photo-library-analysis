use library_atlas::{context_observation, grounding};
use serde_json::{Value, json};

fn observation(detail: &str, support: &str) -> Value {
    json!({"medium":"photograph","layout":"single_scene","visible":[{"subject":"scene","detail":detail,"face_id":null}],"documentary":[],"uncertainties":[],"scene_context":{"settings":[{"kind":"office_workspace","support":support,"visible_refs":[0],"ocr_refs":[]}]}})
}
fn context() -> Value {
    json!({"faces":[],"ocr":[{"id":"T1","text":"Reception","confidence":0.9}]})
}

#[test]
fn structured_setting_preserves_uncertainty_negation_and_unrelated_negatives() {
    for (detail, expected) in [
        (
            "Shared desks and chairs in an office without paperwork",
            Some(2),
        ),
        ("This may be an office desk", Some(1)),
        ("Possibly an office workspace", Some(1)),
        ("This is not an office; it is a restaurant", None),
    ] {
        let g = grounding::validate(&observation(detail, "clear"), &context()).unwrap();
        assert_eq!(
            context_observation::signals(&g).get("work").copied(),
            expected,
            "{detail}"
        );
    }
    let g = grounding::validate(
        &observation("Shared desks and monitors", "negated"),
        &context(),
    )
    .unwrap();
    assert!(context_observation::signals(&g).is_empty());
}

#[test]
fn invalid_refs_and_nonordinary_sources_cannot_supply_setting_evidence() {
    // An out-of-range visible reference is repaired to an existing item; the
    // reading is kept. An invented OCR reference is still rejected.
    let mut body = observation("Shared desks and chairs", "clear");
    body["scene_context"]["settings"][0]["visible_refs"] = json!([4, 0, 0]);
    let g = grounding::validate(&body, &context()).unwrap();
    assert!(context_observation::signals(&g).contains_key("work"));
    let mut body = observation("Shared desks and chairs", "clear");
    body["scene_context"]["settings"][0]["ocr_refs"] = json!(["invented"]);
    assert!(grounding::validate(&body, &context()).is_err());
    let mut body = observation("Shared desks and chairs", "clear");
    body["medium"] = json!("screenshot");
    body["visible"] = json!([]);
    assert!(grounding::validate(&body, &context()).is_err());
    let mut body = observation("Shared desks and chairs", "clear");
    body["scene_context"]["settings"][0]["ocr_refs"] = json!(["T1"]);
    let mut low = context();
    low["ocr"][0]["confidence"] = json!(0.6);
    let g = grounding::validate(&body, &low).unwrap();
    assert_eq!(context_observation::signals(&g)["work"], 1);
}

#[test]
fn legacy_observation_bytes_and_new_contract_are_separate() {
    let mut legacy = observation("Shared desks and chairs", "clear");
    legacy.as_object_mut().unwrap().remove("scene_context");
    let g = grounding::validate(&legacy, &context()).unwrap();
    assert_eq!(serde_json::to_value(&g.observation).unwrap(), legacy);
    assert!(context_observation::signals(&g).is_empty());
    let schema = context_observation::schema(&context()).unwrap();
    assert!(
        schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("scene_context"))
    );
    assert!(
        !grounding::schema(&context()).unwrap()["required"]
            .as_array()
            .unwrap()
            .contains(&json!("scene_context"))
    );
    assert_eq!(context_observation::contract().len(), 64);
}
