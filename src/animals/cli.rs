//! Explicit local asset preparation and a bounded automatic hook. Preparation
//! registers verified paths; it never downloads a model or invents thresholds.
use super::{
    SceneStatus,
    identity::{self, Policy, SceneEvidence},
    provider::{self, Crop, CropInput},
};
use crate::{store::Store, visual};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub(crate) const CONFIG: &str = "animal_prepared_configuration_v1";
const INPUTS: &str = "animal_crop_inputs_v1";

#[derive(Debug, Subcommand)]
pub enum AnimalCommand {
    /// Register a verified local Core ML animal asset; does not download weights.
    PrepareAnimalModel {
        manifest: PathBuf,
        #[arg(long)]
        policy: Option<PathBuf>,
        /// Acknowledge a model or matching policy without held-out acceptance.
        #[arg(long)]
        experimental: bool,
    },
    /// Read prepared-asset and empirical acceptance state without loading a model.
    AnimalModelStatus,
    /// Read preliminary animal groups and the guarded feedback revision.
    AnimalReview,
    /// Read up to three saved crop thumbnails without loading other photos.
    AnimalReviewThumbnails {
        #[arg(long)]
        json: String,
    },
    /// Name or merge reviewed animals, or undo the latest review edit.
    AnimalFeedback {
        #[arg(long)]
        json: String,
    },
    /// Resume prepared animal embeddings within the existing visual allowance.
    RunAnimalModel {
        #[arg(long)]
        native_worker: PathBuf,
        /// Optional explicit observed crop/scene inputs for engineering evaluation.
        #[arg(long)]
        crops: Option<PathBuf>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    pub version: String,
    pub manifest: PathBuf,
    pub generation: String,
    pub model_id: String,
    pub license: String,
    pub crop: Crop,
    pub policy: Option<Policy>,
    pub experimental: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunStatus {
    pub state: String,
    pub reason: String,
    pub generation: Option<String>,
    pub appearances: usize,
    pub groups: usize,
    pub production_ready: bool,
}

pub fn configuration(store: &Store) -> Result<Option<Configuration>> {
    store.get_json(CONFIG)
}
fn read_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    ensure!(
        std::fs::metadata(path)?.len() <= limit,
        "Animal configuration exceeds size limit"
    );
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}
pub fn prepare(
    store: &Store,
    manifest: &Path,
    policy: Option<&Path>,
    experimental: bool,
) -> Result<Configuration> {
    let prepared = provider::prepare(manifest)?;
    let policy: Option<Policy> = policy.map(|p| read_json(p, 128 * 1024)).transpose()?;
    let config = configuration_for(prepared, policy, experimental)?;
    store.write(|tx| tx.set(CONFIG, &serde_json::to_string(&config)?))?;
    Ok(config)
}
pub(crate) fn configuration_for(
    prepared: provider::Prepared,
    policy: Option<Policy>,
    experimental: bool,
) -> Result<Configuration> {
    if let Some(policy) = &policy {
        policy.validate()?;
        ensure!(
            policy.generation == prepared.generation
                && policy.dimensions == prepared.manifest.dimensions,
            "Matching policy does not describe the prepared animal generation"
        );
    }
    let accepted = policy.as_ref().is_some_and(Policy::production_ready);
    ensure!(
        accepted || experimental,
        "This asset has no accepted identity policy; explicit --experimental is required"
    );
    let config = Configuration {
        version: "animal-prepared-configuration-1".into(),
        manifest: prepared.path,
        generation: prepared.generation,
        model_id: prepared.manifest.model_id,
        license: prepared.manifest.license,
        crop: prepared.manifest.crop,
        policy,
        experimental: !accepted,
    };
    Ok(config)
}
fn empty(state: &str, reason: &str, generation: Option<String>) -> RunStatus {
    RunStatus {
        state: state.into(),
        reason: reason.into(),
        generation,
        appearances: 0,
        groups: 0,
        production_ready: false,
    }
}
/// Call after animal scouting and visual configuration, before dossier publication.
/// With no configured asset it is a cheap no-op; successful vectors are reused.
pub fn run_configured(store: &Store, native_worker: &Path) -> Result<RunStatus> {
    run_configured_selection(store, native_worker, None, None)
}

/// Preview identity work remains broad so the participant can name/merge pets.
/// Dossier reconciliation dispatches new embeddings only for named animals.
pub fn run_configured_for_dossier(store: &Store, native_worker: &Path) -> Result<RunStatus> {
    let guard = provider::DossierGuard::capture(store)?;
    let mut index = crate::prediction::index::build(store)?;
    crate::prediction::review::apply_bindings(store, &mut index)?;
    crate::prediction::scope::configure(store, &mut index, &[])?;
    let selected = crate::prediction::scope::named_animal_observation_ids(store, &index)?;
    if selected.is_empty() {
        return Ok(empty(
            "not_selected",
            "No named animals selected for this owner dossier",
            None,
        ));
    }
    run_configured_selection(store, native_worker, Some(&selected), Some(&guard))
}

fn run_configured_selection(
    store: &Store,
    native_worker: &Path,
    selected: Option<&BTreeSet<String>>,
    guard: Option<&provider::DossierGuard>,
) -> Result<RunStatus> {
    let Some(config) = configuration(store)? else {
        return Ok(empty(
            "detection_only",
            "No prepared animal identity asset; species observations remain available",
            None,
        ));
    };
    ensure!(
        config.version == "animal-prepared-configuration-1",
        "Unsupported animal configuration"
    );
    let prepared = provider::prepare(&config.manifest)?;
    ensure!(
        prepared.generation == config.generation,
        "Prepared animal asset changed; prepare it explicitly again"
    );
    let Some(limit) = visual::configured_time_limit(store)? else {
        return Ok(empty(
            "deferred",
            "Visual allowance has not been frozen",
            Some(config.generation),
        ));
    };
    let configured: Option<Vec<CropInput>> =
        store.get_json(&format!("{INPUTS}:{}", config.generation))?;
    let mut index = crate::prediction::index::build(store)?;
    let observed = super::scene::augment(store, &mut index)?;
    let observed_scenes: std::collections::BTreeMap<_, _> = observed
        .inputs
        .into_iter()
        .map(|i| (i.observation_id, i.scene))
        .collect();
    let mut inputs = match configured {
        Some(inputs) => inputs,
        None if config.crop == Crop::Body => super::detections(store)?
            .into_iter()
            .filter(|d| selected.is_none_or(|ids| ids.contains(&d.id)))
            .map(|d| CropInput {
                observation_id: d.id,
                box_normalized: d.box_normalized,
                crop: Crop::Body,
                crop_evidence_ids: BTreeSet::new(),
                scene: SceneEvidence {
                    status: SceneStatus::Unknown,
                    evidence_ids: BTreeSet::new(),
                    root_source_ids: BTreeSet::from([d.source_id]),
                    mirror_or_uncertain_reflection: false,
                },
            })
            .collect(),
        None => {
            return Ok(empty(
                "unavailable",
                "This crop configuration needs an observed head or validated mask provider",
                Some(config.generation),
            ));
        }
    };
    if let Some(selected) = selected {
        inputs.retain(|i| selected.contains(&i.observation_id));
    }
    let requested_count = inputs.len();
    inputs.truncate(512);
    for input in &mut inputs {
        if let Some(scene) = observed_scenes.get(&input.observation_id) {
            input.scene = scene.clone();
        }
    }
    // Selected batches publish to a separate recovery key. Keep preview
    // appearances until the combined catalog is atomically saved below.
    let retained: Vec<identity::Appearance> = if selected.is_some() {
        store
            .get_json::<Vec<identity::Appearance>>("animal_appearances_current")?
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.generation == prepared.generation)
            .collect()
    } else {
        vec![]
    };
    if selected.is_some() {
        let existing: BTreeSet<_> = retained.iter().map(|a| a.observation_id.as_str()).collect();
        let mut available = 512usize.saturating_sub(existing.len());
        inputs.retain(|input| {
            if existing.contains(input.observation_id.as_str()) {
                true
            } else if available > 0 {
                available -= 1;
                true
            } else {
                false
            }
        });
    }
    let capacity_deferred = requested_count - inputs.len();
    let mut appearances = if let Some(guard) = guard {
        provider::run_dossier_selection(store, native_worker, &prepared, &inputs, limit, guard)?
    } else {
        provider::run_prepared(store, native_worker, &prepared, &inputs, limit)?
    };
    let completed_selected = appearances.len();
    if selected.is_some() {
        // A narrower dossier request must not erase successful preview work or
        // change the unrelated identities available in the People editor.
        let completed: BTreeSet<_> = appearances
            .iter()
            .map(|a| a.observation_id.clone())
            .collect();
        appearances.extend(retained.into_iter().filter(|a| {
            a.generation == prepared.generation && !completed.contains(&a.observation_id)
        }));
        appearances.sort_by(|a, b| a.observation_id.cmp(&b.observation_id));
    }
    crate::prediction::animal_domain::validate_scene_provenance(
        &index,
        &mut appearances,
        &super::detections(store)?,
    );
    store.write(|tx| {
        tx.set(
            "animal_appearances_current",
            &serde_json::to_string(&appearances)?,
        )
    })?;
    let mut status = RunStatus {
        state: "experimental".into(), reason: "Provisional recurring-animal matches and source-supported household suggestions available; identity accuracy is unbenchmarked".into(),
        generation: Some(config.generation), appearances: appearances.len(), groups: 0, production_ready: false,
    };
    if let Some(policy) = &config.policy {
        policy.validate()?;
        ensure!(
            policy.generation == prepared.generation
                && policy.dimensions == prepared.manifest.dimensions,
            "Configured matching policy changed generation"
        );
        let prior: Option<identity::Membership> = store
            .get_json(super::feedback::MODEL_MEMBERSHIP)?
            .or(identity::current(store)?);
        let base = identity::group(&appearances, policy, prior.as_ref())?;
        store.write(|tx| {
            tx.set(
                super::feedback::MODEL_MEMBERSHIP,
                &serde_json::to_string(&base)?,
            )
        })?;
        let membership = super::feedback::bridge(store, &base)?;
        identity::persist(store, &membership)?;
        status.groups = membership.groups.len();
        status.production_ready = membership.production_ready;
        if status.production_ready {
            status.state = "accepted".into();
            status.reason =
                "Accepted policy applied to physically supported animal observations".into();
        }
    }
    if completed_selected < requested_count {
        status.state = "partial".into();
        status.reason = format!(
            "{} of {} prepared crop embeddings available; {} deferred by the 512-appearance grouping limit. Failed or budget-limited work remains recorded separately from identity acceptance",
            completed_selected, requested_count, capacity_deferred,
        );
        if guard.is_some_and(provider::DossierGuard::changed) {
            status.reason.push_str(" Concurrent saved changes deferred remaining uncached crops; successful vectors and charges were retained.");
        }
    }
    store.write(|tx| tx.set("animal_run_status", &serde_json::to_string(&status)?))?;
    Ok(status)
}
pub fn status(store: &Store) -> Result<Value> {
    Ok(
        json!({"configuration":configuration(store)?,"last_run":store.get_json::<RunStatus>("animal_run_status")?,"identity":provider::status(store)?}),
    )
}
pub fn dispatch(store: &Store, action: AnimalCommand) -> Result<Value> {
    match action {
        AnimalCommand::PrepareAnimalModel {
            manifest,
            policy,
            experimental,
        } => Ok(json!({"configuration":prepare(store,&manifest,policy.as_deref(),experimental)?})),
        AnimalCommand::AnimalModelStatus => status(store),
        AnimalCommand::AnimalReview => Ok(serde_json::to_value(super::feedback::review(store)?)?),
        AnimalCommand::AnimalReviewThumbnails { json } => {
            ensure!(
                json.len() <= 4096,
                "Animal thumbnail request exceeds size limit"
            );
            let sources: Vec<super::feedback::ThumbnailSource> = serde_json::from_str(&json)?;
            Ok(json!({"thumbnails": super::feedback::review_thumbnails(store, &sources)?}))
        }
        AnimalCommand::AnimalFeedback { json } => {
            ensure!(
                json.len() <= 128 * 1024,
                "Animal feedback request exceeds size limit"
            );
            let request = serde_json::from_str(&json)?;
            Ok(serde_json::to_value(super::feedback::apply(
                store, &request,
            )?)?)
        }
        AnimalCommand::RunAnimalModel {
            native_worker,
            crops,
        } => {
            if let Some(path) = crops {
                let inputs: Vec<CropInput> = read_json(&path, 2 * 1024 * 1024)?;
                ensure!(inputs.len() <= 512, "Too many animal crop inputs");
                let config = configuration(store)?.context("Prepare an animal asset first")?;
                ensure!(
                    inputs
                        .iter()
                        .all(|i| i.crop == config.crop && super::valid_box(&i.box_normalized)),
                    "Crop input does not match prepared configuration"
                );
                store.write(|tx| {
                    tx.set(
                        &format!("{INPUTS}:{}", config.generation),
                        &serde_json::to_string(&inputs)?,
                    )
                })?;
            }
            Ok(serde_json::to_value(run_configured(
                store,
                &native_worker,
            )?)?)
        }
    }
}
