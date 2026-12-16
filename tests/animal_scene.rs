use library_atlas::{
    animals::{SceneStatus, scene},
    grounding,
};
use serde_json::{Value, json};

fn context() -> Value {
    json!({"faces":[{"id":"F1","box":[0.1,0.1,0.2,0.2]}],"face_aliases":{"F1":"native-face"},"ocr":[],"coordinate_space":"normalized-oriented-top-left","animal_scene_contract":scene::VERSION,"animal_source_id":"source-one","animal_aliases":{"A1":"ANone"},"animals":[{"id":"A1","box":[0.3,0.2,0.4,0.5],"species_candidates":[{"species":"dog","score":0.9}],"detector_generation":"fixture-detector"}]})
}
fn body() -> Value {
    json!({"medium":"photograph","layout":"single_scene","visible":[{"subject":"dog","detail":"A dog stands beside a person, with its full body visible.","face_id":null},{"subject":"person","detail":"A person touches the dog's back.","face_id":"F1"}],"documentary":[],"uncertainties":[],"animal_observations":[{"animal_id":"A1","scene_status":"physical","detail":"The dog stands beside a person.","visible_refs":[0],"mirror_or_uncertain_reflection":false,"interactions":[{"face_id":"F1","kind":"touching","detail":"The person touches the dog's back."}]}]})
}
fn validate(body: &Value, ctx: &Value) -> anyhow::Result<grounding::Grounded> {
    let mut grounded = grounding::validate(&scene::strip_body(body, ctx)?, ctx)?;
    scene::validate_into(body, ctx, &mut grounded)?;
    Ok(grounded)
}
#[test]
fn physical_scene_and_interaction_resolve_only_supplied_native_regions() {
    let grounded = validate(&body(), &context()).unwrap();
    let row = &grounded.animal_observations[0];
    assert_eq!(row.observation_id, "ANone");
    assert_eq!(row.source_id, "source-one");
    assert_eq!(row.bbox, [0.3, 0.2, 0.4, 0.5]);
    assert_eq!(row.interactions[0].face_id, "native-face");
    assert_eq!(row.scene_status, SceneStatus::Physical);
    assert_eq!(row.response_revision.len(), 64);
    let mut schema = grounding::schema(&context()).unwrap();
    scene::extend_schema(&context(), &mut schema).unwrap();
    assert_eq!(schema["properties"]["animal_observations"]["maxItems"], 4);
    assert_ne!(scene::contract("legacy"), "legacy");
}
#[test]
fn species_detection_does_not_establish_physical_presence() {
    for status in ["depicted", "toy", "unknown"] {
        let mut raw = body();
        raw["animal_observations"][0]["scene_status"] = json!(status);
        raw["animal_observations"][0]["interactions"] = json!([]);
        let row = validate(&raw, &context())
            .unwrap()
            .animal_observations
            .remove(0);
        assert_ne!(row.scene_status, SceneStatus::Physical);
        assert!(row.interactions.is_empty());
    }
    let mut raw = body();
    raw["medium"] = json!("screenshot");
    assert!(validate(&raw, &context()).is_err());
    raw = body();
    raw["animal_observations"][0]["mirror_or_uncertain_reflection"] = json!(true);
    assert!(validate(&raw, &context()).is_err());
}
#[test]
fn aliases_geometry_and_depicted_people_fail_closed_and_unsupported_labels_are_repaired() {
    for (field, value) in [
        ("animal_id", json!("invented")),
        ("visible_refs", json!([9])),
        ("box", json!([0., 0., 1., 1.])),
    ] {
        let mut raw = body();
        raw["animal_observations"][0][field] = value;
        assert!(validate(&raw, &context()).is_err(), "{field}");
    }
    // A label with no cited detail is repaired to unknown, keeping the photo.
    let mut raw = body();
    raw["animal_observations"][0]["visible_refs"] = json!([]);
    let grounded = validate(&raw, &context()).unwrap();
    assert_eq!(
        grounded.animal_observations[0].scene_status,
        SceneStatus::Unknown
    );
    assert!(grounded.animal_observations[0].interactions.is_empty());
    let mut raw = body();
    raw["animal_observations"][0]["interactions"][0]["face_id"] = json!("other-source-face");
    assert!(validate(&raw, &context()).is_err());
    raw = body();
    raw["visible"][1]["detail"] = json!("A person is shown on a laptop screen.");
    assert!(validate(&raw, &context()).is_err());
    raw = body();
    raw["animal_observations"] =
        json!([raw["animal_observations"][0], raw["animal_observations"][0]]);
    assert!(validate(&raw, &context()).is_err());
}
#[test]
fn old_observation_contract_and_saved_grounded_json_remain_unchanged() {
    let mut raw = body();
    raw.as_object_mut().unwrap().remove("animal_observations");
    let mut ctx = context();
    ctx.as_object_mut().unwrap().remove("animal_scene_contract");
    assert_eq!(scene::strip_body(&raw, &ctx).unwrap(), raw);
    let grounded = validate(&raw, &ctx).unwrap();
    assert!(grounded.animal_observations.is_empty());
    assert!(
        serde_json::to_value(grounded)
            .unwrap()
            .get("animal_observations")
            .is_none()
    );
    let mut schema = grounding::schema(&ctx).unwrap();
    let old = schema.clone();
    scene::extend_schema(&ctx, &mut schema).unwrap();
    assert_eq!(schema, old);
}

#[test]
fn animal_only_and_empty_scout_contexts_have_satisfiable_item_schemas() {
    fn no_empty_enums(value: &Value) {
        if let Some(values) = value.get("enum") {
            assert!(!values.as_array().unwrap().is_empty());
        }
        match value {
            Value::Object(values) => values.values().for_each(no_empty_enums),
            Value::Array(values) => values.iter().for_each(no_empty_enums),
            _ => {}
        }
    }
    let mut ctx = context();
    ctx["faces"] = json!([]);
    ctx["face_aliases"] = json!({});
    for animals in [true, false] {
        if !animals {
            ctx["animal_aliases"] = json!({});
            ctx["animals"] = json!([]);
        }
        let mut schema = grounding::schema(&ctx).unwrap();
        scene::extend_schema(&ctx, &mut schema).unwrap();
        no_empty_enums(&schema);
        let field = &schema["properties"]["animal_observations"];
        if animals {
            assert_eq!(field["items"]["properties"]["interactions"]["maxItems"], 0);
        } else {
            assert_eq!(field["maxItems"], 0);
        }
    }
}

#[test]
fn animal_scene_only_decodes_the_selected_native_source() {
    let temp = tempfile::tempdir().unwrap();
    let store = library_atlas::store::Store::open(temp.path()).unwrap();
    store
        .write(|tx| {
            tx.set(
                "fresh_pipeline",
                &json!({"version":library_atlas::workflow::pipeline::RUN_VERSION}).to_string(),
            )?;
            let selected = json!({
                "schema_version":"animal-detections-1",
                "coordinate_space":"normalized-oriented-top-left",
                "width":100,"height":100,"detector_version":"ad",
                "animals":[{"box":[0.1,0.1,0.3,0.4],"species_candidates":[{"species":"cat","score":0.95}],
                            "detection_confidence":0.95,"scene_status":"unknown",
                            "individual_identity":"unavailable","thumbnail":""}]
            });
            for (asset, body) in [("selected", selected.to_string()), ("unrelated", "{".into())] {
                tx.execute(
                    "INSERT INTO observations (request_id,asset,stage,version,status,body) VALUES(?1,?1,'animals','fictional','done',?2)",
                    rusqlite::params![asset, body],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let mut context = json!({});
    scene::context(&store, "selected", &mut context).unwrap();
    assert_eq!(context["animals"].as_array().unwrap().len(), 1);
    assert!(scene::context(&store, "unrelated", &mut json!({})).is_err());
}
