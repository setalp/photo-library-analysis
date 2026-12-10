use super::PersonObservation;
use crate::grounding::{self, Documentary, Grounded, Visible};
use anyhow::{Context, Result, anyhow, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn short(text: &str, limit: usize) -> bool {
    text.chars().count() <= limit && !text.contains(['\n', '\r'])
}

fn keep_rows(section: &mut Value, limit: usize, accepts: impl Fn(&Value) -> bool) -> usize {
    let Some(rows) = section.as_array_mut() else {
        *section = json!([]);
        return 1;
    };
    let before = rows.len();
    rows.retain(accepts);
    rows.truncate(limit);
    before - rows.len()
}

fn consensus<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    let mut values = values.into_iter().map(str::trim).filter(|s| !s.is_empty());
    let Some(first) = values.next() else {
        return String::new();
    };
    if values.all(|next| next == first) {
        first.into()
    } else {
        String::new()
    }
}

fn recover_people(body: &mut Value, context: &Value) -> usize {
    let ordinary = body["medium"] == "photograph" && body["layout"] == "single_scene";
    let aliases = &context["face_aliases"];
    let input = &mut body["person_observations"];
    let count = input.as_array().map_or(1, Vec::len);
    let mut by_face: BTreeMap<String, Vec<PersonObservation>> = BTreeMap::new();
    let mut order = Vec::new();
    if ordinary {
        for row in input.as_array().into_iter().flatten() {
            let Ok(mut row) = serde_json::from_value::<PersonObservation>(row.clone()) else {
                continue;
            };
            if !aliases[&row.face_id].is_string() {
                continue;
            }
            for text in [
                &mut row.clothing,
                &mut row.action,
                &mut row.expression,
                &mut row.interaction,
            ] {
                if !short(text, 90) {
                    text.clear();
                }
            }
            if row.with_face_id.as_deref().is_some_and(|other| {
                other == row.face_id
                    || !aliases[other].is_string()
                    || row.interaction.trim().is_empty()
            }) {
                row.with_face_id = None;
                row.interaction.clear();
            }
            let rows = by_face.entry(row.face_id.clone()).or_default();
            if rows.is_empty() {
                order.push(row.face_id.clone());
            }
            rows.push(row);
        }
    }
    let result: Vec<_> = order
        .into_iter()
        .filter_map(|face_id| {
            let rows = by_face.remove(&face_id)?;
            let clothing = consensus(rows.iter().map(|row| row.clothing.as_str()));
            let action = consensus(rows.iter().map(|row| row.action.as_str()));
            let expression = consensus(rows.iter().map(|row| row.expression.as_str()));
            let mut interaction = consensus(rows.iter().map(|row| row.interaction.as_str()));
            let mut with_face_id = None;
            if !interaction.is_empty() {
                let mut partners = rows
                    .iter()
                    .filter(|row| !row.interaction.trim().is_empty())
                    .map(|row| row.with_face_id.as_deref());
                let first = partners.next().flatten();
                if partners.all(|id| id == first) {
                    with_face_id = first.map(str::to_owned);
                } else {
                    interaction.clear();
                }
            }
            if [&clothing, &action, &expression, &interaction]
                .iter()
                .all(|text| text.is_empty())
            {
                return None;
            }
            Some(PersonObservation {
                face_id,
                clothing,
                action,
                expression,
                interaction,
                with_face_id,
            })
        })
        .take(3)
        .collect();
    let dropped = count.saturating_sub(result.len());
    *input = json!(result);
    dropped
}

pub(crate) fn validate(body: &Value, context: &Value) -> Result<Grounded> {
    let stripped = crate::animals::scene::strip_body(body, context)?;
    let mut checked = validate_sections(&stripped, context)?;
    crate::animals::scene::validate_into(body, context, &mut checked)?;
    if checked
        .animal_observations
        .iter()
        .any(|row| !row.visible_refs.is_empty())
    {
        // Section recovery can remove malformed visible rows. Animal references
        // still address the original response, never the shifted retained array.
        ensure!(
            body["visible"].as_array().map(Vec::len) == Some(checked.observation.visible.len()),
            "Animal visible references cannot be rebound after section recovery"
        );
    }
    Ok(checked)
}

fn validate_sections(body: &Value, context: &Value) -> Result<Grounded> {
    let initial = if body["person_observations"].is_array() && body["scene_context"].is_object() {
        grounding::validate(body, context)
    } else {
        Err(anyhow!("An observation section is missing"))
    };
    let error = match initial {
        Ok(checked) => return Ok(checked),
        Err(error) => error,
    };
    if !body.is_object() {
        return Err(error);
    }
    let mut repaired = body.clone();
    let people_changed = recover_people(&mut repaired, context);
    let text_only = repaired["medium"] == "document" || repaired["layout"] == "text_dominant";
    let visible_changed = keep_rows(&mut repaired["visible"], 6, |row| {
        !text_only
            && serde_json::from_value::<Visible>(row.clone()).is_ok_and(|v| {
                !v.subject.trim().is_empty()
                    && !v.detail.trim().is_empty()
                    && short(&v.subject, 120)
                    && short(&v.detail, 320)
            })
    });
    let documentary_changed = keep_rows(&mut repaired["documentary"], 8, |row| {
        if !row.is_object() {
            return false;
        }
        let mut row = row.clone();
        if row.get("quote").is_some_and(Value::is_null) {
            row["quote"] = json!("");
        }
        serde_json::from_value::<Documentary>(row).is_ok()
    });
    keep_rows(&mut repaired["uncertainties"], 4, |row| {
        row.as_str()
            .is_some_and(|s| !s.trim().is_empty() && short(s, 240))
    });
    // Setting references use indexes into visible evidence. Preserve only
    // settings that still point at the original array geometry.
    let mut settings_removed = visible_changed > 0 || !repaired["scene_context"].is_object();
    if settings_removed {
        repaired["scene_context"] = json!({"settings":[]});
    }
    let mut checked = grounding::validate(&repaired, context)
        .or_else(|failure| {
            if settings_removed || repaired["scene_context"]["settings"] == json!([]) {
                return Err(failure);
            }
            repaired["scene_context"] = json!({"settings":[]});
            settings_removed = true;
            grounding::validate(&repaired, context)
        })
        .map_err(|_| error)?;
    let obs = &checked.observation;
    if obs.visible.is_empty()
        && obs.documentary.is_empty()
        && obs.person_observations.as_ref().is_none_or(Vec::is_empty)
        && obs
            .scene_context
            .as_ref()
            .is_none_or(|scene| scene.settings.is_empty())
    {
        return Err(anyhow!(
            "No usable visual evidence after section validation"
        ));
    }
    checked.warnings.push("Usable observation sections were retained after validation; the original model response is saved.".into());
    if people_changed > 0 {
        checked.warnings.push(format!(
            "{people_changed} repeated or invalid person rows were consolidated or withheld."
        ));
    }
    if visible_changed > 0 || documentary_changed > 0 {
        checked.warnings.push(format!("Withheld {visible_changed} scene rows and {documentary_changed} document rows that could not be used."));
    }
    if settings_removed {
        checked.warnings.push(
            "Setting classification was withheld because its evidence could not be verified."
                .into(),
        );
    }
    Ok(checked)
}

pub(crate) fn repair_section(body: &Value) -> Option<&'static str> {
    let medium = body["medium"].as_str()?;
    let layout = body["layout"].as_str()?;
    match (medium, layout) {
        ("photograph", "single_scene" | "multiple_panels" | "unclear")
        | ("illustration" | "mixed_or_unclear", "single_scene" | "multiple_panels" | "unclear") => {
            Some("visible")
        }
        ("document" | "screenshot" | "mixed_or_unclear" | "illustration", "text_dominant")
        | ("document" | "screenshot", "single_scene" | "unclear" | "multiple_panels") => {
            Some("documentary")
        }
        _ => None,
    }
}

pub(crate) fn repair_observation(
    original: &Value,
    retry: &Value,
    section: &str,
    context: &Value,
) -> Result<Grounded> {
    let replacement = retry
        .get(section)
        .filter(|rows| rows.is_array())
        .context("Targeted retry did not return the requested section")?;
    let mut body = original.clone();
    body[section] = replacement.clone();
    if section == "visible" {
        body["scene_context"] = json!({"settings":[]});
    }
    let mut checked = validate(&body, context)?;
    if checked
        .animal_observations
        .iter()
        .any(|row| !row.visible_refs.is_empty())
    {
        // A targeted retry returns only its requested section. It provides no
        // new animal attribution to bind old references to replacement rows.
        ensure!(
            original["visible"] == body["visible"],
            "Animal visible references cannot be rebound by a targeted retry"
        );
    }
    let repaired = if section == "visible" {
        !checked.observation.visible.is_empty()
    } else {
        !checked.observation.documentary.is_empty()
    };
    if !repaired {
        return Err(anyhow!(
            "Targeted retry produced no usable evidence in the requested section"
        ));
    }
    checked.warnings.push(format!(
        "A targeted retry replaced only the {section} section."
    ));
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_people_keep_compatible_details_and_drop_conflicts() {
        let body = json!({"medium":"photograph","layout":"single_scene","visible":[{"subject":"scene","detail":"A tree outdoors","face_id":null}],"documentary":[],"uncertainties":[],"scene_context":{"settings":[]},"person_observations":[
            {"face_id":"F1","clothing":"blue jacket","action":"sitting","expression":"","interaction":"holding hands","with_face_id":"F2"},
            {"face_id":"F1","clothing":"blue jacket","action":"standing","expression":"smiling","interaction":"holding hands","with_face_id":"F3"},
            {"face_id":"F99","clothing":"red shirt","action":"","expression":"","interaction":"","with_face_id":null}
        ]});
        let context = json!({"face_aliases":{"F1":"native-a","F2":"native-b","F3":"native-c"},"faces":[{"id":"F1"},{"id":"F2"},{"id":"F3"}],"ocr":[]});
        assert!(grounding::validate(&body, &context).is_err());
        let checked = validate(&body, &context).unwrap();
        let rows = checked.observation.person_observations.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].face_id, "native-a");
        assert_eq!(rows[0].clothing, "blue jacket");
        assert_eq!(rows[0].expression, "smiling");
        assert!(
            rows[0].action.is_empty()
                && rows[0].interaction.is_empty()
                && rows[0].with_face_id.is_none()
        );
        assert_eq!(checked.observation.visible[0].detail, "A tree outdoors");
    }

    #[test]
    fn focused_repair_leaves_valid_native_and_model_sections_available() {
        let context = json!({"face_aliases":{},"faces":[],"ocr":[{"id":"T1","text":"Event: Reunion","confidence":1.0}]});
        let first = json!({"medium":"document","layout":"text_dominant","visible":[],"documentary":["invalid row"],"uncertainties":["Some printed entries are unreadable"],"scene_context":{"settings":[]},"person_observations":[]});
        assert!(validate(&first, &context).is_err());
        let field = repair_section(&first).unwrap();
        assert_eq!(field, "documentary");
        let retry = json!({"documentary":[{"subject":"unspecified","role":"Event","value":"Reunion","quote":null,"ocr_ids":["T1"]}]});
        let checked = repair_observation(&first, &retry, field, &context).unwrap();
        assert_eq!(checked.observation.documentary[0].value, "Reunion");
        assert_eq!(
            checked.observation.uncertainties,
            ["Some printed entries are unreadable"]
        );
        assert_eq!(checked.native_fields[0].value, "Reunion");
        assert!(checked.animal_observations.is_empty());
    }

    fn animal_context() -> Value {
        json!({"face_aliases":{},"faces":[],"ocr":[{"id":"T1","text":"Event: Reunion","confidence":1.0}],
            "animal_scene_contract":crate::animals::scene::VERSION,"animal_source_id":"source-one",
            "animal_aliases":{"A1":"ANone"},"animals":[{"id":"A1","box":[0.1,0.2,0.4,0.5],"detector_generation":"fixture-detector"}]})
    }

    fn animal_body() -> Value {
        json!({"medium":"photograph","layout":"single_scene",
            "visible":[{"subject":"dog","detail":"A dog stands on the grass.","face_id":null}],
            "documentary":[],"uncertainties":[],"scene_context":{"settings":[]},"person_observations":[],
            "animal_observations":[{"animal_id":"A1","scene_status":"physical","detail":"A dog stands on the grass.",
                "visible_refs":[0],"mirror_or_uncertain_reflection":false,"interactions":[]}]})
    }

    fn documentary_retry() -> Value {
        json!({"documentary":[{"subject":"unspecified","role":"Event","value":"Reunion","quote":null,"ocr_ids":["T1"]}]})
    }

    #[test]
    fn animal_sections_survive_documentary_repair_with_original_source_binding() {
        let mut first = animal_body();
        first["documentary"] = json!(["invalid row"]);
        let original = first.clone();
        let retry = documentary_retry();
        let checked = repair_observation(&first, &retry, "documentary", &animal_context()).unwrap();
        assert_eq!(checked.observation.documentary[0].value, "Reunion");
        assert_eq!(checked.animal_observations.len(), 1);
        let animal = &checked.animal_observations[0];
        assert_eq!(animal.observation_id, "ANone");
        assert_eq!(animal.source_id, "source-one");
        assert_eq!(animal.scene_status, crate::animals::SceneStatus::Physical);
        assert_eq!(animal.visible_refs, [0]);
        let mut composite = first.clone();
        composite["documentary"] = retry["documentary"].clone();
        assert_eq!(
            animal.response_revision,
            crate::model::digest(&serde_json::to_vec(&composite).unwrap())
        );
        assert_eq!(first, original, "The original response remains immutable");
    }

    #[test]
    fn empty_animal_section_allows_targeted_visible_repair() {
        let mut first = animal_body();
        first["visible"] = json!(["invalid row"]);
        first["animal_observations"] = json!([]);
        let retry =
            json!({"visible":[{"subject":"scene","detail":"A tree outdoors.","face_id":null}]});
        let checked = repair_observation(&first, &retry, "visible", &animal_context()).unwrap();
        assert_eq!(checked.observation.visible[0].detail, "A tree outdoors.");
        assert!(checked.animal_observations.is_empty());
    }

    #[test]
    fn targeted_repairs_reject_semantically_invalid_animals() {
        let valid = animal_body();
        let mut screenshot = valid.clone();
        screenshot["medium"] = json!("screenshot");
        let mut missing_row = valid.clone();
        missing_row["animal_observations"][0]["visible_refs"] = json!([1]);
        let mut unknown_alias = valid.clone();
        unknown_alias["animal_observations"][0]["animal_id"] = json!("A99");
        let mut reflected = valid;
        reflected["animal_observations"][0]["mirror_or_uncertain_reflection"] = json!(true);
        for (first, expected) in [
            (
                screenshot,
                "Physical animal requires an ordinary non-reflected scene",
            ),
            (missing_row, "Invalid animal visible references or detail"),
            (unknown_alias, "Unknown animal region alias"),
            (
                reflected,
                "Physical animal requires an ordinary non-reflected scene",
            ),
        ] {
            let mut retry = documentary_retry();
            // A section retry cannot silently overwrite invalid original animal
            // evidence, even if an unexpected extra field tries to clear it.
            retry["animal_observations"] = json!([]);
            let error =
                repair_observation(&first, &retry, "documentary", &animal_context()).unwrap_err();
            assert!(error.to_string().contains(expected), "{error:#}");
        }
    }

    #[test]
    fn targeted_visible_replacement_cannot_rebind_original_animal_evidence() {
        let first = animal_body();
        let retry = json!({"visible":[{"subject":"dog","detail":"A dog appears on a poster.","face_id":null}]});
        let error = repair_observation(&first, &retry, "visible", &animal_context()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("cannot be rebound by a targeted retry")
        );
        // Repeating the identical supporting visible array retains its binding.
        let checked = repair_observation(
            &first,
            &json!({"visible":first["visible"]}),
            "visible",
            &animal_context(),
        )
        .unwrap();
        assert_eq!(checked.animal_observations[0].visible_refs, [0]);
    }

    #[test]
    fn section_recovery_cannot_shift_animal_visible_references() {
        let mut first = animal_body();
        first["visible"] = json!([{"subject":"","detail":"invalid row","face_id":null},
            {"subject":"dog","detail":"A dog stands on the grass.","face_id":null}]);
        // Index zero must not acquire the second row's support after filtering.
        let error = validate(&first, &animal_context()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("cannot be rebound after section recovery")
        );
    }

    #[test]
    fn repair_keeps_animal_field_requirements_scoped_to_the_saved_contract() {
        let mut first = animal_body();
        let mut legacy_context = animal_context();
        legacy_context
            .as_object_mut()
            .unwrap()
            .remove("animal_scene_contract");
        let error =
            repair_observation(&first, &documentary_retry(), "documentary", &legacy_context)
                .unwrap_err();
        assert!(format!("{error:#}").contains("unknown field `animal_observations`"));
        first.as_object_mut().unwrap().remove("animal_observations");
        assert!(
            repair_observation(&first, &documentary_retry(), "documentary", &legacy_context)
                .is_ok()
        );
        let error = repair_observation(
            &first,
            &documentary_retry(),
            "documentary",
            &animal_context(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("Missing animal observations"));
    }
}
