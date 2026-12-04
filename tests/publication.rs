use library_atlas::{context_observation, grounding, publication, reconcile};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[test]
fn temporal_guesses_are_withheld_without_erasing_literal_source_text() {
    let original = json!({"observation":{"visible":[{"subject":"stadium","detail":"The scene is at night."},{"subject":"nightstand","detail":"A lamp stands on a nightstand."}],"documentary":[{"subject":"unspecified","role":"Printed event time","value":"at night","quote":"The event is at night."}]},"warnings":[]});
    let mut sources = BTreeMap::from([("source".into(), original.clone())]);
    let audit = publication::apply(&mut sources);
    assert_eq!(
        audit["withheld_visible"],
        json!([{"source":"source","row":0,"reason":"unverified temporal interpretation"}])
    );
    assert_eq!(
        sources["source"]["observation"]["documentary"],
        original["observation"]["documentary"]
    );
    assert_eq!(
        sources["source"]["observation"]["visible"],
        json!([original["observation"]["visible"][1]])
    );
    assert_eq!(sources["source"]["warnings"].as_array().unwrap().len(), 1);
    assert!(
        sources["source"]["warnings"][0]
            .as_str()
            .unwrap()
            .contains("1 model description(s) withheld")
    );
    assert_eq!(
        original["observation"]["visible"].as_array().unwrap().len(),
        2
    );
    assert!(
        sources["source"]["observation"]
            .get("scene_context")
            .is_none()
    );
}

fn scene_record(details: &[&str], support: &str, references: &[usize]) -> Value {
    let observation = json!({
        "medium":"photograph", "layout":"single_scene",
        "visible":details.iter().map(|detail| json!({"subject":"scene","detail":detail,"face_id":null})).collect::<Vec<_>>(),
        "documentary":[], "uncertainties":[],
        "scene_context":{"settings":[{"kind":"office_workspace","support":support,"visible_refs":references,"ocr_refs":["T1"]}]}
    });
    serde_json::to_value(grounding::validate(&observation, &scene_context()).unwrap()).unwrap()
}

fn scene_context() -> Value {
    json!({"faces":[],"ocr":[{"id":"T1","text":"Reception","confidence":0.9}]})
}

#[test]
fn retained_scene_references_follow_their_original_rows_into_reconciliation() {
    let original = scene_record(
        &[
            "An outdoor scene at night.",
            "An office workspace contains desks and monitors.",
        ],
        "clear",
        &[1],
    );
    let mut records = BTreeMap::from([("source".into(), original.clone())]);
    publication::apply(&mut records);
    let mut grounded: grounding::Grounded =
        serde_json::from_value(records["source"].clone()).unwrap();
    context_observation::validate(&mut grounded.observation, &scene_context()).unwrap();
    assert_eq!(context_observation::signals(&grounded)["work"], 2);
    let packet = reconcile::packet_source(&grounded, &scene_context());
    let setting = &packet["observation"]["scene_context"]["settings"][0];
    assert_eq!(setting["visible_refs"], json!([0]));
    assert_eq!(setting["ocr_refs"], json!(["T1"]));
    assert_eq!(
        packet["observation"]["visible"][0],
        original["observation"]["visible"][1]
    );
    let once = records.clone();
    publication::apply(&mut records);
    assert_eq!(
        records, once,
        "Repeated publication must not shift references again"
    );
}

#[test]
fn settings_losing_any_visual_support_are_withheld_including_negations() {
    for support in ["clear", "suggestive", "negated"] {
        for references in [vec![0], vec![0, 1]] {
            let original = scene_record(
                &["An office workspace at night.", "A blank green wall."],
                support,
                &references,
            );
            let mut records = BTreeMap::from([("source".into(), original.clone())]);
            publication::apply(&mut records);
            let mut grounded: grounding::Grounded =
                serde_json::from_value(records["source"].clone()).unwrap();
            context_observation::validate(&mut grounded.observation, &scene_context()).unwrap();
            assert!(
                grounded
                    .observation
                    .scene_context
                    .as_ref()
                    .unwrap()
                    .settings
                    .is_empty(),
                "{support}: {references:?}"
            );
            assert!(context_observation::signals(&grounded).is_empty());
            assert_eq!(
                grounded.observation.visible[0].detail,
                "A blank green wall."
            );
            assert!(
                grounded
                    .warnings
                    .iter()
                    .any(|warning| warning.contains("1 scene setting(s) withheld"))
            );
            assert_eq!(
                original["observation"]["scene_context"]["settings"][0]["visible_refs"],
                json!(references)
            );
        }
    }
}
#[test]
fn daypart_variants_are_conservative_but_normal_objects_are_not_substring_matches() {
    let claims = [
        "At\nnight",
        "in the EVENING",
        "at dusk",
        "during the day",
        "night-time",
        "in daylight",
    ];
    for claim in claims {
        let mut sources = BTreeMap::from([(
            "a".into(),
            json!({"observation":{"visible":[{"subject":"scene","detail":claim}]}}),
        )]);
        let audit = publication::apply(&mut sources);
        assert_eq!(
            audit["withheld_visible"].as_array().unwrap().len(),
            1,
            "{claim}"
        );
    }
    let mut sources = BTreeMap::from([(
        "a".into(),
        json!({"observation":{"visible":[{"subject":"nightstand","detail":"A nightstand beside a bed and an overnight bag."}]}}),
    )]);
    assert!(
        publication::apply(&mut sources)["withheld_visible"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
