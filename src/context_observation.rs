//! Versioned, source-referenced ordinary scene evidence for fresh runs.
//! Personal place/relationship roles are downstream hypotheses, never image facts.
use crate::{
    grounding::{self, Grounded, Observation},
    model::digest,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "atlas-context-observation-2";
const PROMPT: &str = include_str!("../contracts/context-observation-v2.prompt.txt");
const SCHEMA: &str = include_str!("../contracts/context-observation-v2.schema.json");
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneContext {
    pub settings: Vec<Setting>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub kind: String,
    pub support: String,
    pub visible_refs: Vec<usize>,
    pub ocr_refs: Vec<String>,
}

pub fn contract() -> String {
    digest(
        format!(
            "{VERSION}{}{PROMPT}{}{SCHEMA}",
            grounding::PROMPT,
            grounding::SCHEMA
        )
        .as_bytes(),
    )
}
pub fn prompt(context: &Value) -> Result<String> {
    let base = grounding::prompt(context)?.replacen(
        "occupation, building function, exact venue",
        "occupation, exact venue",
        1,
    );
    Ok(format!("{base}\n{PROMPT}"))
}
pub fn schema(context: &Value) -> Result<Value> {
    let mut schema = grounding::schema(context)?;
    let mut field: Value = serde_json::from_str(SCHEMA)?;
    let ids: Vec<_> = context["ocr"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| v["id"].clone())
        .collect();
    if ids.is_empty() {
        field["properties"]["settings"]["items"]["properties"]["ocr_refs"]["maxItems"] = json!(0);
    } else {
        field["properties"]["settings"]["items"]["properties"]["ocr_refs"]["items"] =
            json!({"enum":ids});
    }
    fn add(schema: &mut Value, field: &Value) {
        schema["properties"]["scene_context"] = field.clone();
        schema["required"]
            .as_array_mut()
            .unwrap()
            .push(json!("scene_context"));
    }
    add(&mut schema, &field);
    let mut empty = field.clone();
    empty["properties"]["settings"]["maxItems"] = json!(0);
    let branches = schema["anyOf"].as_array_mut().unwrap();
    let mut ordinary = branches.last().unwrap().clone();
    ordinary["properties"]["medium"]["enum"] = json!(["photograph"]);
    ordinary["properties"]["layout"]["enum"] = json!(["single_scene"]);
    add(&mut ordinary, &field);
    for branch in branches.iter_mut() {
        add(branch, &empty);
    }
    branches.push(ordinary);
    Ok(schema)
}

/// This validation checks references and the declared evidence strength, not pixel truth.
pub fn validate(observation: &mut Observation, context: &Value) -> Result<()> {
    let Some(scene) = &mut observation.scene_context else {
        return Ok(());
    };
    ensure!(scene.settings.len() <= 3, "Too many setting candidates");
    ensure!(
        scene.settings.is_empty()
            || (observation.medium == "photograph" && observation.layout == "single_scene"),
        "Only ordinary single-scene photos can supply setting context"
    );
    let mut kinds = BTreeSet::new();
    // Guess-first policy: repair small citation slips instead of discarding the
    // whole image reading. Keep the first setting of each kind, drop references
    // to visible items that do not exist, and remove repeated references.
    let mut first_kinds = BTreeSet::new();
    scene
        .settings
        .retain(|setting| first_kinds.insert(setting.kind.clone()));
    let visible_count = observation.visible.len();
    for setting in &mut scene.settings {
        let mut seen_refs = BTreeSet::new();
        setting
            .visible_refs
            .retain(|&i| i < visible_count && seen_refs.insert(i));
        setting.visible_refs.truncate(4);
        if setting.visible_refs.is_empty() && setting.kind != "unknown" && visible_count > 0 {
            setting.visible_refs.push(0);
        }
        let mut seen_ocr = BTreeSet::new();
        setting.ocr_refs.retain(|id| seen_ocr.insert(id.clone()));
        setting.ocr_refs.truncate(4);
    }
    for setting in &mut scene.settings {
        ensure!(
            [
                "residential_interior",
                "office_workspace",
                "classroom",
                "campus",
                "hospitality",
                "outdoors",
                "transport",
                "medical",
                "unknown"
            ]
            .contains(&setting.kind.as_str()),
            "Unknown setting kind"
        );
        ensure!(
            ["clear", "suggestive", "negated"].contains(&setting.support.as_str()),
            "Unknown setting support"
        );
        ensure!(
            kinds.insert(setting.kind.clone()),
            "Duplicate setting candidate"
        );
        ensure!(
            setting.visible_refs.len() <= 4 && setting.ocr_refs.len() <= 4,
            "Setting reference limit exceeded"
        );
        ensure!(
            setting.kind == "unknown" || !setting.visible_refs.is_empty() || visible_count == 0,
            "Setting requires concrete visual references"
        );
        ensure!(
            setting
                .visible_refs
                .iter()
                .all(|&i| i < observation.visible.len()),
            "Invalid setting visual reference"
        );
        ensure!(
            setting.visible_refs.iter().collect::<BTreeSet<_>>().len()
                == setting.visible_refs.len()
                && setting.ocr_refs.iter().collect::<BTreeSet<_>>().len() == setting.ocr_refs.len(),
            "Duplicate setting reference"
        );
        for id in &setting.ocr_refs {
            ensure!(
                context["ocr"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|r| r["id"] == *id),
                "Invalid setting OCR reference"
            );
        }
        // Uncertain prose or unverified low-quality OCR cannot become a clear setting
        // merely through the second structured channel. Unrelated negatives do not
        // erase a positive scene (e.g. an office without paperwork).
        let uncertain = setting.visible_refs.iter().any(|&i| {
            let text = observation.visible[i].detail.to_lowercase();
            [
                "may be",
                "might be",
                "could be",
                "possibly",
                "perhaps",
                "unclear",
                "not sure",
                "appears to be",
                "seems to be",
            ]
            .iter()
            .any(|p| text.contains(p))
        }) || setting.ocr_refs.iter().any(|id| {
            context["ocr"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| r["id"] == *id && r["confidence"].as_f64().is_some_and(|n| n < 0.8))
        });
        let nouns: &[&str] = match setting.kind.as_str() {
            "residential_interior" => &["home", "residential", "living room", "bedroom"],
            "office_workspace" => &["office", "workspace"],
            "classroom" => &["classroom"],
            "campus" => &["campus"],
            "hospitality" => &["restaurant", "cafe", "hotel"],
            _ => &[],
        };
        let negated = setting.visible_refs.iter().any(|&i| {
            let text = observation.visible[i].detail.to_lowercase();
            nouns.iter().any(|noun| {
                ["not a ", "not an ", "not the ", "no ", "not ", "without a "]
                    .iter()
                    .any(|prefix| text.contains(&format!("{prefix}{noun}")))
            })
        });
        if negated {
            setting.support = "negated".into();
        } else if uncertain && setting.support == "clear" {
            setting.support = "suggestive".into();
        }
    }
    Ok(())
}

/// One shared channel used by both place and relationship consumers.
/// Zero/absent context stays unknown; legacy prose is never silently upgraded.
pub fn signals(grounded: &Grounded) -> BTreeMap<String, u8> {
    let mut result = BTreeMap::new();
    if grounded.observation.medium != "photograph" || grounded.observation.layout != "single_scene"
    {
        return result;
    }
    for s in grounded
        .observation
        .scene_context
        .as_ref()
        .into_iter()
        .flat_map(|s| &s.settings)
    {
        let value = match s.support.as_str() {
            "clear" => 2,
            "suggestive" => 1,
            _ => 0,
        };
        if value == 0 {
            continue;
        }
        let tags: &[&str] = match s.kind.as_str() {
            "residential_interior" => &["home"],
            "office_workspace" => &["work"],
            "classroom" => &["school", "study"],
            "campus" => &["college", "study"],
            "hospitality" => &["social"],
            _ => &[],
        };
        for tag in tags {
            result
                .entry((*tag).into())
                .and_modify(|n: &mut u8| *n = (*n).max(value))
                .or_insert(value);
        }
    }
    result
}
