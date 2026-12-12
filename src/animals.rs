//! Early species detections are independent of human identity and recurring pets.
use crate::{
    model::{Asset, digest},
    scouting,
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub mod cli;
pub mod feedback;
pub mod household;
pub mod identity;
pub mod provider;
pub mod scene;
pub(crate) mod scout;

pub const NATIVE: &str = "atlas-native-v4";
pub const PROTOCOL: &str = "atlas-native-multistage-1";
pub const SCHEMA: &str = "animal-detections-1";
pub const SELECTION: &str = "atlas-selection-basis-animals-1";

pub fn enabled(store: &Store) -> Result<bool> {
    crate::workflow::pipeline::current(store)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Species {
    Cat,
    Dog,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SpeciesCandidate {
    pub species: Species,
    pub score: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SceneStatus {
    Physical,
    Depicted,
    Toy,
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IndividualIdentity {
    Unavailable,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Detection {
    pub id: String,
    pub source_id: String,
    pub generation: String,
    pub species_candidates: Vec<SpeciesCandidate>,
    pub box_normalized: [f64; 4],
    pub detection_confidence: f64,
    pub scene_status: SceneStatus,
    pub individual_identity: IndividualIdentity,
    pub thumbnail: String,
}

pub fn valid_box(b: &[f64]) -> bool {
    b.len() == 4
        && b.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        && b[2] > 0.0
        && b[3] > 0.0
        && b[0] + b[2] <= 1.000001
        && b[1] + b[3] <= 1.000001
}

pub(crate) fn validate(body: &Value) -> Result<()> {
    ensure!(
        body["schema_version"] == SCHEMA,
        "Unsupported animal payload schema"
    );
    ensure!(
        body["coordinate_space"] == "normalized-oriented-top-left",
        "Unsupported animal coordinate space"
    );
    for field in ["width", "height"] {
        ensure!(
            body[field].as_u64().is_some_and(|n| n > 0 && n <= 3000),
            "Invalid oriented animal dimensions"
        );
    }
    ensure!(
        body["detector_version"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "Missing animal detector generation"
    );
    let rows = body["animals"]
        .as_array()
        .context("Missing animal detections")?;
    ensure!(rows.len() <= 64, "Too many animal detections");
    for row in rows {
        let b: Vec<f64> = serde_json::from_value(row["box"].clone())?;
        ensure!(valid_box(&b), "Invalid animal source region extents");
        let labels: Vec<SpeciesCandidate> =
            serde_json::from_value(row["species_candidates"].clone())?;
        ensure!(
            !labels.is_empty()
                && labels.len() <= 2
                && labels
                    .iter()
                    .all(|v| v.score.is_finite() && (0.0..=1.0).contains(&v.score)),
            "Invalid animal species candidates"
        );
        ensure!(
            labels
                .iter()
                .map(|v| &v.species)
                .collect::<BTreeSet<_>>()
                .len()
                == labels.len(),
            "Repeated animal species candidate"
        );
        ensure!(
            row["scene_status"] == "unknown" && row["individual_identity"] == "unavailable",
            "Native species detection cannot establish physical scene or individual identity"
        );
        ensure!(
            row["detection_confidence"]
                .as_f64()
                .is_some_and(|n| n.is_finite() && (0.0..=1.0).contains(&n)),
            "Invalid animal detection score"
        );
        ensure!(
            row["thumbnail"]
                .as_str()
                .is_some_and(|s| s.len() <= 256 * 1024),
            "Invalid animal thumbnail"
        );
    }
    Ok(())
}

pub fn detections(store: &Store) -> Result<Vec<Detection>> {
    read_detections(store, None, usize::MAX, 256 * 1024)
}

pub(crate) fn detections_for_review(
    store: &Store,
    thumbnail_budget: usize,
) -> Result<Vec<Detection>> {
    read_detections(store, None, thumbnail_budget, 32 * 1024)
}

fn source_detections(
    store: &Store,
    source: &str,
    thumbnail_budget: usize,
) -> Result<Vec<Detection>> {
    read_detections(store, Some(source), thumbnail_budget, 32 * 1024)
}

fn read_detections(
    store: &Store,
    source: Option<&str>,
    mut thumbnail_budget: usize,
    max_thumbnail: usize,
) -> Result<Vec<Detection>> {
    let sql = if source.is_some() {
        "SELECT asset,body FROM observations o WHERE asset=? AND stage='animals' AND status='done'
         AND NOT EXISTS (SELECT 1 FROM exclusions e WHERE e.asset=o.asset AND e.active=1)
         ORDER BY asset,request_id"
    } else {
        "SELECT asset,body FROM observations o WHERE stage='animals' AND status='done'
         AND NOT EXISTS (SELECT 1 FROM exclusions e WHERE e.asset=o.asset AND e.active=1)
         ORDER BY asset,request_id"
    };
    let mut statement = store.db.prepare(sql)?;
    let mut rows = statement.query(rusqlite::params_from_iter(source))?;
    let mut previous = None;
    let mut out = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let source: String = row.get(0)?;
        ensure!(
            previous.as_ref() != Some(&source),
            "Multiple native versions present; use a coherent snapshot"
        );
        let body: Value = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
        validate(&body)?;
        let generation = body["detector_version"].as_str().unwrap();
        for row in body["animals"].as_array().unwrap() {
            let box_normalized: [f64; 4] = serde_json::from_value(row["box"].clone())?;
            let species_candidates = serde_json::from_value(row["species_candidates"].clone())?;
            // Array positions and future display labels do not define identity.
            let id = format!(
                "AN{}",
                digest(&serde_json::to_vec(&json!([
                    &source,
                    generation,
                    box_normalized
                ]))?)
            );
            let raw_thumbnail = row["thumbnail"].as_str().unwrap();
            let thumbnail = if raw_thumbnail.len() <= max_thumbnail.min(thumbnail_budget) {
                thumbnail_budget -= raw_thumbnail.len();
                raw_thumbnail.into()
            } else {
                String::new()
            };
            out.insert(
                id.clone(),
                Detection {
                    id,
                    source_id: source.clone(),
                    generation: generation.into(),
                    species_candidates,
                    box_normalized,
                    detection_confidence: row["detection_confidence"].as_f64().unwrap(),
                    scene_status: SceneStatus::Unknown,
                    individual_identity: IndividualIdentity::Unavailable,
                    thumbnail,
                },
            );
        }
        previous = Some(source);
    }
    Ok(out.into_values().collect())
}

/// Species/day diversity applies before individual matching is available.
pub(crate) fn selection_order(
    assets: &[&Asset],
    detections: &[Detection],
    seed: &str,
) -> Vec<String> {
    let by_id: BTreeMap<_, _> = assets.iter().map(|a| (a.id.as_str(), *a)).collect();
    let mut groups = BTreeMap::<Species, BTreeMap<String, Vec<&Asset>>>::new();
    for d in detections {
        let Some(a) = by_id.get(d.source_id.as_str()) else {
            continue;
        };
        let species = d
            .species_candidates
            .iter()
            .max_by(|a, b| a.score.total_cmp(&b.score).then(a.species.cmp(&b.species)))
            .unwrap()
            .species
            .clone();
        groups
            .entry(species)
            .or_default()
            .entry(a.capture_day.clone().unwrap_or_else(|| "undated".into()))
            .or_default()
            .push(a);
    }
    crate::sampling::interleave(
        groups
            .into_values()
            .map(|days| {
                crate::sampling::interleave(
                    days.into_values()
                        .map(|assets| crate::sampling::order(&assets, seed))
                        .collect(),
                )
            })
            .collect(),
    )
}

pub fn coverage(store: &Store) -> Result<Value> {
    let plan = scouting::plan(store)?;
    let excluded = crate::evidence::excluded(store)?;
    let mut required: BTreeSet<_> = plan.animals.iter().cloned().collect();
    let mut rows = BTreeMap::new();
    let mut query = store.db.prepare(
        "SELECT asset,status,body FROM observations WHERE stage='animals' ORDER BY request_id",
    )?;
    for row in query.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })? {
        let (source, status, body) = row?;
        required.insert(source.clone());
        rows.insert(source, (status, body));
    }
    let (mut done, mut zero, mut unavailable, mut failed, mut pending, mut skipped) =
        (0, 0, 0, 0, 0, 0);
    for source in &required {
        if excluded.contains(source) {
            skipped += 1;
            continue;
        }
        match rows.get(source) {
            Some((status, body)) if status == "done" => {
                done += 1;
                let body: Value =
                    serde_json::from_str(body.as_deref().context("Animal result missing")?)?;
                if body["animals"].as_array().is_some_and(Vec::is_empty) {
                    zero += 1;
                }
            }
            Some((status, body))
                if status == "blocked"
                    && body
                        .as_deref()
                        .and_then(|b| serde_json::from_str::<Value>(b).ok())
                        .is_some_and(|b| b["status"] == "unavailable") =>
            {
                unavailable += 1
            }
            Some((status, _)) if status == "failed" || status == "blocked" => failed += 1,
            _ => pending += 1,
        }
    }
    Ok(
        json!({"schema_version":SCHEMA,"required":required.len()-skipped,"successful":done,"successful_zero":zero,"unavailable":unavailable,"failed":failed,"unprocessed":pending,"excluded":skipped,"individual_identity":"unavailable","scene_policy":"native detections guide sampling provisionally; household evidence requires physical-animal attribution"}),
    )
}
