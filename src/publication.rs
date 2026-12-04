//! Conservative publication checks for known prohibited interpretation classes.
//! Raw model responses remain immutable; literal OCR/document statements survive.
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub const VERSION: &str = "atlas-publication-policy-1";

fn temporal_interpretation(text: &str) -> bool {
    let normalized = format!(
        " {} ",
        text.to_lowercase()
            .split(|c: char| !c.is_alphabetic())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    );
    [
        "at night",
        "nighttime",
        "night time",
        "night sky",
        "daytime",
        "day time",
        "daylight",
        "during the day",
        "in the morning",
        "in the evening",
        "in the afternoon",
        "at dawn",
        "at dusk",
        "at sunrise",
        "at sunset",
    ]
    .iter()
    .any(|phrase| normalized.contains(&format!(" {phrase} ")))
}

pub fn apply(observations: &mut BTreeMap<String, Value>) -> Value {
    let mut withheld_visible = Vec::new();
    for (source, record) in observations {
        let mut count = 0;
        let mut retained_indices = Vec::new();
        if let Some(rows) = record["observation"]["visible"].as_array_mut() {
            let mut next_index = 0;
            rows.retain(|row| {
                let reject = temporal_interpretation(&format!(
                    "{} {}",
                    row["subject"].as_str().unwrap_or(""),
                    row["detail"].as_str().unwrap_or("")
                ));
                if reject {
                    count += 1;
                    withheld_visible.push(json!({"source":source,"row":retained_indices.len(),"reason":"unverified temporal interpretation"}));
                    retained_indices.push(None);
                } else {
                    retained_indices.push(Some(next_index));
                    next_index += 1;
                }
                !reject
            });
        }
        if count > 0 {
            let withheld_settings = remap_settings(record, &retained_indices);
            if !record["warnings"].is_array() {
                record["warnings"] = json!([]);
            }
            record["warnings"].as_array_mut().unwrap().push(json!(format!("{count} model description(s) withheld: source-visible evidence does not establish a capture time of day. Original model responses remain in the local source record.")));
            if withheld_settings > 0 {
                record["warnings"].as_array_mut().unwrap().push(json!(format!("{withheld_settings} scene setting(s) withheld because their supporting visual evidence was withheld.")));
            }
        }
    }
    json!({"version":VERSION,"withheld_visible":withheld_visible,"scope":"Conservative English temporal-language check, not a general semantic verifier. Literal OCR and documentary fields are unchanged; original model responses remain local. Qualified report limits are application-owned."})
}

fn remap_settings(record: &mut Value, retained_indices: &[Option<usize>]) -> usize {
    let Some(settings) = record
        .pointer_mut("/observation/scene_context/settings")
        .and_then(Value::as_array_mut)
    else {
        return 0;
    };
    let before = settings.len();
    settings.retain_mut(|setting| {
        let Some(references) = setting["visible_refs"].as_array() else {
            return false;
        };
        let remapped: Option<Vec<_>> = references
            .iter()
            .map(|index| {
                let index = usize::try_from(index.as_u64()?).ok()?;
                retained_indices.get(index).copied().flatten()
            })
            .collect();
        // A partial reference set cannot establish the original setting's
        // strength or negation. Keep it only when every cited row survives.
        let Some(remapped) = remapped else {
            return false;
        };
        setting["visible_refs"] = json!(remapped);
        true
    });
    before - settings.len()
}
