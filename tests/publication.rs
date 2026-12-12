use library_atlas::publication;
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn time_of_day_readings_are_published_as_best_guesses() {
    let original = json!({"observation":{"visible":[{"subject":"stadium","detail":"The scene is at night."},{"subject":"nightstand","detail":"A lamp stands on a nightstand."}],"documentary":[{"subject":"unspecified","role":"Printed event time","value":"at night","quote":"The event is at night."}],"scene_context":{"settings":[{"kind":"outdoors","support":"clear","visible_refs":[0],"ocr_refs":[]}]}},"warnings":[]});
    let mut sources = BTreeMap::from([("source".to_string(), original.clone())]);
    let audit = publication::apply(&mut sources);
    assert_eq!(audit["version"], publication::VERSION);
    assert_eq!(audit["withheld_visible"], json!([]));
    // Nothing is removed, remapped or annotated.
    assert_eq!(sources["source"], original);
}
