use super::PersonObservation;
use crate::grounding::{self, Documentary, Grounded, Visible};
use anyhow::{Context, Result, anyhow};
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
    }
}
