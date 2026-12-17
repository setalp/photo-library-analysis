//! Source-bound model observations of native animal regions. Validation checks
//! reference integrity and declared scene context, not the model's pixel accuracy.
use super::{
    SceneStatus,
    household::ObservedContext,
    identity::SceneEvidence,
    provider::{Crop, CropInput},
};
use crate::{
    grounding::Grounded,
    model::digest,
    prediction::{self, index::EvidenceIndex, *},
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "animal-scene-observation-2";
pub const MAX_ANIMALS: usize = 4;
pub const PROMPT: &str = "Animal region observations: use only the supplied animal_id aliases and their native oriented boxes. Species proposals are detection hints, not evidence that a living animal is physically present. For each clearly attributable region, report physical, depicted (screen/photo/art), toy, or unknown, with a short visible detail and visible_refs into this response's visible array. physical requires an ordinary single-scene photograph, visible body details, and no uncertain reflection. Mark mirrors or uncertain reflections explicitly; do not identify reflected animals as separate physical individuals. Interactions may only describe concrete visible behavior (touching, holding, feeding, playing, walking_with, or near) with supplied face_id aliases whose people are physically in this scene. Do not infer ownership, household membership, names, relationships, species certainty, or identity across photos. Leave unclear regions unknown and interactions empty. Return at most four animal_observations; no new boxes or IDs.";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interaction {
    pub face_id: String,
    pub kind: String,
    pub detail: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub observation_id: String,
    pub source_id: String,
    pub detector_generation: String,
    pub bbox: [f64; 4],
    pub scene_status: SceneStatus,
    pub detail: String,
    pub visible_refs: Vec<usize>,
    pub mirror_or_uncertain_reflection: bool,
    pub interactions: Vec<Interaction>,
    pub producer_version: String,
    pub response_revision: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    animal_id: String,
    scene_status: SceneStatus,
    detail: String,
    visible_refs: Vec<usize>,
    mirror_or_uncertain_reflection: bool,
    interactions: Vec<Interaction>,
}

/// Add explicitly source-filtered native regions before freezing the image job.
pub fn context(store: &Store, source: &str, context: &mut Value) -> Result<()> {
    if !crate::workflow::pipeline::current(store)? {
        return Ok(());
    }
    let mut rows = super::source_detections(store, source, 0)?;
    rows.sort_by(|a, b| {
        b.detection_confidence
            .total_cmp(&a.detection_confidence)
            .then(a.id.cmp(&b.id))
    });
    let omitted = rows.len().saturating_sub(MAX_ANIMALS);
    rows.truncate(MAX_ANIMALS);
    let aliases: BTreeMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(i, d)| (format!("A{}", i + 1), d.id.clone()))
        .collect();
    context["animal_scene_contract"] = json!(VERSION);
    context["animal_source_id"] = json!(source);
    context["animal_aliases"] = json!(aliases);
    context["animals"] = json!(rows.iter().enumerate().map(|(i,d)|json!({"id":format!("A{}",i+1),"box":d.box_normalized,"species_candidates":d.species_candidates,"detector_generation":d.generation})).collect::<Vec<_>>());
    context["animal_regions_omitted"] = json!(omitted);
    Ok(())
}
pub fn active(context: &Value) -> bool {
    context["animal_scene_contract"] == VERSION && context["animal_aliases"].is_object()
}
pub fn contract(base: &str) -> String {
    digest(format!("{base};{VERSION};{PROMPT};max-animals-{MAX_ANIMALS}").as_bytes())
}
pub fn prompt(context: &Value) -> String {
    if !active(context) {
        return String::new();
    }
    format!("\n{PROMPT}\nNative animal regions: {}", context["animals"])
}
pub fn extend_schema(context: &Value, schema: &mut Value) -> Result<()> {
    if !active(context) {
        return Ok(());
    }
    let aliases: Vec<_> = context["animal_aliases"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let faces: Vec<_> = context["face_aliases"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k.clone())
        .collect();
    // Guided grammars compile array items even when maxItems is zero. An empty
    // enum is unsatisfiable and would reject the entire animal-only request.
    let interaction = if faces.is_empty() {
        json!({"type":"string"})
    } else {
        json!({"type":"object","additionalProperties":false,"required":["face_id","kind","detail"],"properties":{"face_id":{"enum":faces},"kind":{"enum":["touching","holding","feeding","playing","walking_with","near"]},"detail":{"type":"string","minLength":1,"maxLength":90}}})
    };
    let field = if aliases.is_empty() {
        json!({"type":"array","maxItems":0,"items":{"type":"string"}})
    } else {
        json!({"type":"array","maxItems":MAX_ANIMALS,"items":{"type":"object","additionalProperties":false,"required":["animal_id","scene_status","detail","visible_refs","mirror_or_uncertain_reflection","interactions"],"properties":{
            "animal_id":{"enum":aliases},"scene_status":{"enum":["physical","depicted","toy","unknown"]},"detail":{"type":"string","maxLength":120},"visible_refs":{"type":"array","maxItems":3,"uniqueItems":true,"items":{"type":"integer","minimum":0,"maximum":5}},"mirror_or_uncertain_reflection":{"type":"boolean"},"interactions":{"type":"array","maxItems":if faces.is_empty(){0}else{2},"items":interaction}
        }}})
    };
    fn add(schema: &mut Value, field: &Value) -> Result<()> {
        schema["properties"]["animal_observations"] = field.clone();
        let required = schema["required"]
            .as_array_mut()
            .context("Observation schema lacks required fields")?;
        if !required.contains(&json!("animal_observations")) {
            required.push(json!("animal_observations"));
        }
        Ok(())
    }
    add(schema, &field)?;
    for branch in schema["anyOf"]
        .as_array_mut()
        .context("Observation schema lacks branches")?
    {
        add(branch, &field)?;
    }
    Ok(())
}
pub fn strip_body(body: &Value, context: &Value) -> Result<Value> {
    let mut body = body.clone();
    if active(context) {
        ensure!(
            body["animal_observations"].is_array(),
            "Missing animal observations"
        );
        body.as_object_mut()
            .context("Observation is not an object")?
            .remove("animal_observations");
    }
    Ok(body)
}
pub fn validate_into(body: &Value, context: &Value, grounded: &mut Grounded) -> Result<()> {
    if !active(context) {
        return Ok(());
    }
    let rows: Vec<Raw> = serde_json::from_value(body["animal_observations"].clone())?;
    ensure!(
        rows.len() <= MAX_ANIMALS,
        "Too many animal scene observations"
    );
    let source = context["animal_source_id"]
        .as_str()
        .context("Missing animal source binding")?;
    let mut seen = BTreeSet::new();
    let mut observations = Vec::new();
    for mut raw in rows {
        ensure!(
            seen.insert(raw.animal_id.clone()),
            "Duplicate animal scene region"
        );
        let id = context["animal_aliases"][&raw.animal_id]
            .as_str()
            .context("Unknown animal region alias")?;
        let region = context["animals"]
            .as_array()
            .context("Missing animal regions")?
            .iter()
            .find(|d| d["id"] == raw.animal_id)
            .context("Missing native animal region")?;
        let bbox: [f64; 4] = serde_json::from_value(region["box"].clone())?;
        ensure!(super::valid_box(&bbox), "Invalid native animal region");
        ensure!(
            raw.detail.chars().count() <= 120
                && !raw.detail.contains(['\n', '\r'])
                && raw.visible_refs.len() <= 3
                && raw.visible_refs.iter().collect::<BTreeSet<_>>().len() == raw.visible_refs.len()
                && raw
                    .visible_refs
                    .iter()
                    .all(|i| *i < grounded.observation.visible.len()),
            "Invalid animal visible references or detail"
        );
        let ordinary = grounded.observation.medium == "photograph"
            && grounded.observation.layout == "single_scene";
        // A label with no cited detail is repaired to unknown rather than
        // failing the whole photo: the rest of the answer stays usable.
        if raw.scene_status != SceneStatus::Unknown
            && (raw.detail.trim().is_empty() || raw.visible_refs.is_empty())
        {
            raw.scene_status = SceneStatus::Unknown;
            raw.interactions.clear();
            grounded
                .warnings
                .push("Animal scene label without visible support was set to unknown".into());
        }
        ensure!(
            raw.scene_status != SceneStatus::Physical
                || ordinary && !raw.mirror_or_uncertain_reflection,
            "Physical animal requires an ordinary non-reflected scene"
        );
        ensure!(
            raw.interactions.len() <= 2
                && (raw.interactions.is_empty() || raw.scene_status == SceneStatus::Physical),
            "Only physical animals can supply interactions"
        );
        let mut interactions = raw.interactions;
        let mut people = BTreeSet::new();
        for interaction in &mut interactions {
            ensure!(
                people.insert(interaction.face_id.clone())
                    && [
                        "touching",
                        "holding",
                        "feeding",
                        "playing",
                        "walking_with",
                        "near"
                    ]
                    .contains(&interaction.kind.as_str())
                    && !interaction.detail.trim().is_empty()
                    && interaction.detail.chars().count() <= 90
                    && !interaction.detail.contains(['\n', '\r']),
                "Invalid animal interaction"
            );
            let face = context["face_aliases"][&interaction.face_id]
                .as_str()
                .context("Unknown interaction face")?;
            ensure!(
                grounded.observation.supports_presence(face),
                "Animal interaction person is not physically in scene"
            );
            interaction.face_id = face.into();
        }
        observations.push(Observation {
            observation_id: id.into(),
            source_id: source.into(),
            detector_generation: region["detector_generation"]
                .as_str()
                .context("Missing detector generation")?
                .into(),
            bbox,
            scene_status: raw.scene_status,
            detail: raw.detail,
            visible_refs: raw.visible_refs,
            mirror_or_uncertain_reflection: raw.mirror_or_uncertain_reflection,
            interactions,
            producer_version: VERSION.into(),
            response_revision: digest(&serde_json::to_vec(body)?),
        });
    }
    grounded.animal_observations = observations;
    Ok(())
}

#[derive(Default)]
pub struct Projection {
    pub inputs: Vec<CropInput>,
    pub contexts: Vec<ObservedContext>,
}
/// Both pre-publication scope and the proof graph need the same source-bound
/// regions. Discard stale detector coordinates before either can use them.
pub(crate) fn observed_regions(
    store: &Store,
    detections: &BTreeMap<String, super::Detection>,
) -> Result<Vec<(String, Grounded)>> {
    let mut records = crate::visual::records(store)?;
    records.extend(prediction::discovery::records(store)?);
    crate::publication::apply(&mut records);
    let mut output = Vec::new();
    for (source, body) in records {
        let Ok(mut grounded) = serde_json::from_value::<Grounded>(body) else {
            continue;
        };
        grounded.animal_observations.retain(|observation| {
            detections
                .get(&observation.observation_id)
                .is_some_and(|detection| {
                    observation.source_id == source
                        && observation.producer_version == VERSION
                        && observation.detector_generation == detection.generation
                        && observation.bbox == detection.box_normalized
                        && detection.source_id == source
                })
        });
        if !grounded.animal_observations.is_empty() {
            output.push((source, grounded));
        }
    }
    Ok(output)
}

/// Reconstruct observed scene evidence from immutable saved visual responses.
/// No predicted residence, role or animal identity is an input.
pub fn augment(store: &Store, index: &mut EvidenceIndex) -> Result<Projection> {
    let detections: BTreeMap<_, _> = super::detections(store)?
        .into_iter()
        .map(|d| (d.id.clone(), d))
        .collect();
    let records = observed_regions(store, &detections)?;
    let mut faces = BTreeMap::new();
    for person in crate::scouting::people(store)? {
        if let Some(entity) = index.entities.get(&person.id) {
            for face in person.faces {
                faces.insert((face.asset, face.id), entity.subject.clone());
            }
        }
    }
    let inventory = crate::model::Inventory {
        format: crate::model::FORMAT.into(),
        run_id: String::new(),
        snapshot: String::new(),
        complete: true,
        coverage: Default::default(),
        assets: index.sources.values().cloned().collect(),
        issues: vec![],
    };
    let units = crate::evidence_units::build(&inventory);
    let copies =
        prediction::index::source_copy_units(store, &index.sources.keys().cloned().collect())?;
    let model: Value = store.get_json("visual_config")?.unwrap_or(Value::Null);
    let model_pin = digest(&serde_json::to_vec(&json!([
        model["model_digest"],
        model["worker_digest"],
        model["contract"]
    ]))?);
    let mut result = Projection::default();
    for (source, grounded) in records {
        let Some(asset) = index.sources.get(&source).cloned() else {
            continue;
        };
        for observation in &grounded.animal_observations {
            let detection = &detections[&observation.observation_id];
            let animal = SubjectRef {
                kind: SubjectKind::Animal,
                id: detection.id.clone(),
                generation: detection.generation.clone(),
                membership_revision: None,
            };
            let mut base = prediction::index::row(
                &asset,
                EvidenceFeature::LiteralField {
                    field: "animal_scene_status".into(),
                    literal: observation.detail.clone(),
                    normalized: Some(
                        serde_json::to_value(&observation.scene_status)?
                            .as_str()
                            .unwrap()
                            .into(),
                    ),
                    subject: animal.clone(),
                    document_role: "model_observed_native_region".into(),
                },
                &format!("{VERSION}:{model_pin}:{}", observation.response_revision),
                &units,
                BindingReliability::SourceBound,
            );
            base.copy_units = BTreeSet::from([copies[&source].clone()]);
            base.sources[0].region_id = Some(detection.id.clone());
            base.sources[0].bbox = Some(detection.box_normalized);
            let proof = index.insert(base.clone())?;
            result.inputs.push(CropInput {
                observation_id: detection.id.clone(),
                box_normalized: detection.box_normalized,
                crop: Crop::Body,
                crop_evidence_ids: BTreeSet::new(),
                scene: SceneEvidence {
                    status: observation.scene_status.clone(),
                    evidence_ids: BTreeSet::from([proof.clone()]),
                    root_source_ids: BTreeSet::from([source.clone()]),
                    mirror_or_uncertain_reflection: observation.mirror_or_uncertain_reflection,
                },
            });
            if observation.scene_status != SceneStatus::Physical
                || observation.mirror_or_uncertain_reflection
                || asset.date_conflict
            {
                continue;
            }
            let Some(day) = asset.capture_day.clone() else {
                continue;
            };
            let places: BTreeMap<_, _> = index
                .evidence
                .values()
                .filter(|e| {
                    e.root_sources == BTreeSet::from([source.clone()])
                        && e.binding == BindingReliability::SourceBound
                })
                .flat_map(|e| match &e.feature {
                    EvidenceFeature::Context {
                        feature: ContextFeature::GeographicRecurrence,
                        subjects,
                        polarity: Polarity::Positive,
                    } => subjects
                        .iter()
                        .filter(|s| s.kind == SubjectKind::Place)
                        .map(|s| (s.clone(), e.id.clone()))
                        .collect::<Vec<_>>(),
                    _ => Vec::new(),
                })
                .collect();
            if places.len() == 1 {
                let (place, geographic_proof) = places.first_key_value().unwrap();
                let mut context = base.clone();
                context.feature = EvidenceFeature::Context {
                    feature: ContextFeature::AnimalInteraction,
                    subjects: vec![animal.clone(), place.clone()],
                    polarity: Polarity::Positive,
                };
                for id in [&proof, geographic_proof] {
                    context.dependencies.insert(Dependency {
                        id: id.clone(),
                        revision: id.clone(),
                        kind: DependencyKind::Observed,
                    });
                }
                let evidence = index.insert(context.clone())?;
                result.contexts.push(ObservedContext {
                    observation_id: detection.id.clone(),
                    source_id: source.clone(),
                    episode_id: context
                        .episode_units
                        .first()
                        .cloned()
                        .context("Animal location lacks episode")?,
                    episode_units: context.episode_units,
                    day: day.clone(),
                    place_id: Some(place.id.clone()),
                    person_ids: BTreeSet::new(),
                    root_source_ids: context.root_sources,
                    copy_units: context.copy_units,
                    evidence_ids: BTreeSet::from([evidence]),
                });
            }
            for interaction in &observation.interactions {
                let Some(person) = faces.get(&(source.clone(), interaction.face_id.clone())) else {
                    continue;
                };
                if !grounded.observation.supports_presence(&interaction.face_id) {
                    continue;
                }
                let mut context = base.clone();
                context.feature = EvidenceFeature::Context {
                    feature: ContextFeature::AnimalInteraction,
                    subjects: vec![animal.clone(), person.clone()],
                    polarity: Polarity::Positive,
                };
                context.dependencies.insert(Dependency {
                    id: proof.clone(),
                    revision: proof.clone(),
                    kind: DependencyKind::Observed,
                });
                let evidence = index.insert(context.clone())?;
                let episode = context
                    .episode_units
                    .first()
                    .cloned()
                    .context("Animal interaction lacks episode")?;
                result.contexts.push(ObservedContext {
                    observation_id: detection.id.clone(),
                    source_id: source.clone(),
                    episode_id: episode,
                    episode_units: context.episode_units,
                    day: day.clone(),
                    place_id: None,
                    person_ids: BTreeSet::from([person.id.clone()]),
                    root_source_ids: context.root_sources,
                    copy_units: context.copy_units,
                    evidence_ids: BTreeSet::from([evidence]),
                });
            }
        }
    }
    Ok(result)
}
