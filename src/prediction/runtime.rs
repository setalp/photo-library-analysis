//! The automatic policy owns dossier work in Reconcile. Context is saved-evidence
//! only; publication availability is separate from analysis completion.
use super::{
    ProviderState, comparison, discovery, enrichment, jobs,
    persistence::{self, RecordKind},
    publication,
};
use crate::{model::Progress, store::Store, workflow::state::PhaseState};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Instant};
const LOOP_ID: &str = "dossier-loop-v1";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoopPlan {
    pub schema_version: String,
    pub input_revision: String,
    pub basis_hash: String,
    pub state: PhaseState,
    pub comparison: Value,
    pub followup: ProviderState,
    pub publication_id: Option<String>,
    pub refresh_needed: bool,
    #[serde(default)]
    pub enrichment: Value,
    #[serde(default)]
    pub passes: Vec<Value>,
    #[serde(default)]
    pub provider_paths: BTreeMap<String, String>,
    #[serde(default)]
    pub provider_available: BTreeMap<String, bool>,
    #[serde(default)]
    pub animals: Value,
}
pub fn saved(store: &Store) -> Result<Option<LoopPlan>> {
    persistence::read(store, RecordKind::Loop, LOOP_ID)
}
pub fn progress_token(store: &Store) -> Result<usize> {
    Ok(jobs::ledger(store)?.map_or(0, |l| l.terminal_jobs.len() + l.checkpoints.len()))
}
pub fn phase_state(store: &Store) -> Result<PhaseState> {
    let Some(plan) = saved(store)? else {
        return Ok(PhaseState::Pending);
    };
    if plan.input_revision != publication::derive(store)?.1.input_revision {
        return Ok(PhaseState::Pending);
    }
    if plan.state == PhaseState::CompleteWithGaps
        && plan.provider_paths.iter().any(|(name, path)| {
            plan.provider_available.get(name) == Some(&false) && Path::new(path).is_file()
        })
    {
        return Ok(PhaseState::Pending);
    }
    Ok(plan.state)
}
pub fn status(store: &Store) -> Result<Value> {
    let plan = saved(store)?;
    Ok(
        json!({"schema_version":"dossier-loop-v1","state":phase_state(store)?,"plan":plan,"budget":jobs::ledger(store)?}),
    )
}
pub fn run(
    store: &Store,
    native: &Path,
    inference: &Path,
    model: &Path,
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    let components = super::evaluation::components(store)?;
    jobs::ledger(store)?.context("Dossier allowance must be frozen with the main sample")?;
    jobs::recover(store)?;
    // Prepared identity assets may improve the first saved dossier/questions;
    // cached successful embeddings do not consume another dispatch.
    if components.animal_identity
        && let Err(error) = crate::animals::cli::run_configured_for_dossier(store, native)
    {
        store.write(|tx| tx.set("dossier_animal_preparation_error", &format!("{error:#}")))?;
    }
    let mut enrichment_status = if components.enrichment {
        step(store, "enrichment", || {
            enrichment::run(store, inference, model, &mut progress)
        })?
    } else {
        Default::default()
    };
    // Already-analyzed shared photos receive a focused, bounded observation of
    // relationship-relevant visual cues. This uses the existing run allowance.
    let mut relationship_scenes = observe_relationship_scenes(
        store,
        inference,
        model,
        components.comparison,
        false,
        &mut progress,
    )?;
    // A short left/right question on crops of the owner with each named person.
    // Its guesses lead the relationship rows; saved answers are reused.
    let pair_scenes = if components.comparison {
        let index = step(store, "derive", || publication::derive(store))?.0;
        step(store, "pair-scenes", || {
            Ok(super::pair_scene::run(
                store,
                &index,
                inference,
                model,
                &mut progress,
            ))
        })?
    } else {
        json!({"state":"skipped"})
    };
    // Both results own full source metadata. End their scopes before another
    // derive/model operation; last use alone does not release their allocations.
    let initial_start = Instant::now();
    progress(Progress::step("Organising findings", 0, 1, initial_start));
    let mut comparisons = {
        let (index, mut dossier) = step(store, "derive", || publication::derive(store))?;
        if components.comparison {
            step(store, "comparison", || {
                comparison::compare(
                    store,
                    &index,
                    &mut dossier.predictions,
                    inference,
                    model,
                    &mut progress,
                )
            })?
        } else {
            Default::default()
        }
    };
    progress(Progress::step("Organising findings", 1, 1, initial_start));
    let export_start = Instant::now();
    progress(Progress::step(
        "Preparing saved dossier",
        0,
        1,
        export_start,
    ));
    step(store, "export", || publication::export(store))?;
    let mut passes = vec![
        json!({"enrichment":enrichment_status,"relationship_scenes":relationship_scenes,"pair_scenes":pair_scenes,"comparison":comparisons}),
    ];
    let initial_basis = step(store, "derive", || publication::derive(store))?
        .1
        .basis_hash;
    jobs::checkpoint(store, "initial-publication", &initial_basis, true, None)?;
    progress(Progress::step(
        "Preparing saved dossier",
        1,
        1,
        export_start,
    ));
    let mut followup = ProviderState::Available {
        version: "question-discovery-v1".into(),
    };
    let mut discovery_finished = false;
    loop {
        if !components.discovery {
            discovery_finished = true;
            break;
        }
        let selected = {
            let (index, dossier) = step(store, "derive", || publication::derive(store))?;
            step(store, "discovery-select", || {
                discovery::select(store, &index, &dossier.predictions)
            })?
        };
        let Some(mut tranche) = selected else {
            discovery_finished = true;
            break;
        };
        if let Err(error) = step(store, "discovery-photos", || {
            discovery::run_tranche(store, &mut tranche, native, inference, model, &mut progress)
        }) {
            followup = ProviderState::Unavailable {
                reason: format!("{error:#}"),
            };
            break;
        }
        // A round that analysed no photo has nothing new to reconcile, and
        // the next selection would face the same evidence: close the round
        // and end discovery instead of repeating the text and photo passes.
        if tranche
            .tranche
            .sources
            .iter()
            .all(|source| tranche.failures.contains_key(source))
        {
            let basis = step(store, "derive", || publication::derive(store))?
                .1
                .basis_hash;
            jobs::checkpoint(store, &tranche.id, &basis, true, Some(false))?;
            followup = ProviderState::Partial {
                version: "question-discovery-v1".into(),
                reason: "No follow-up photo could be analysed; discovery ended".into(),
            };
            discovery_finished = true;
            break;
        }
        if components.animal_identity
            && let Err(error) = crate::animals::cli::run_configured_for_dossier(store, native)
        {
            store.write(|tx| tx.set("dossier_animal_preparation_error", &format!("{error:#}")))?;
        }
        enrichment_status = if components.enrichment {
            jobs::open_enrichment_reserve(store)?;
            step(store, "enrichment", || {
                enrichment::run(store, inference, model, &mut progress)
            })?
        } else {
            Default::default()
        };
        // D1 can reveal the first physical shared photo for a named connection.
        // Reuse prior observations and focus only newly eligible saved scenes,
        // within the same original source/attempt/runtime allowance.
        relationship_scenes = observe_relationship_scenes(
            store,
            inference,
            model,
            components.comparison,
            true,
            &mut progress,
        )?;
        let (index, mut updated) = step(store, "derive", || publication::derive(store))?;
        comparisons = if components.comparison {
            step(store, "comparison", || {
                comparison::compare(
                    store,
                    &index,
                    &mut updated.predictions,
                    inference,
                    model,
                    &mut progress,
                )
            })?
        } else {
            Default::default()
        };
        drop(updated);
        passes.push(json!({"enrichment":enrichment_status,"relationship_scenes":relationship_scenes,"comparison":comparisons}));
        let export_start = Instant::now();
        progress(Progress::step(
            "Preparing saved dossier",
            0,
            1,
            export_start,
        ));
        step(store, "export", || publication::export(store))?;
        let current_basis = step(store, "derive", || publication::derive(store))?
            .1
            .basis_hash;
        let gain =
            !discovery::independent_signals(store, &index)?.is_subset(&tranche.independent_before);
        drop(index);
        jobs::checkpoint(store, &tranche.id, &current_basis, true, Some(gain))?;
        if !tranche.failures.is_empty() {
            followup = ProviderState::Partial {
                version: "question-discovery-v1".into(),
                reason: format!(
                    "{} follow-up operations unavailable or failed; saved evidence retained",
                    tranche.failures.len()
                ),
            };
        }
        progress(Progress::step(
            "Preparing saved dossier",
            1,
            1,
            export_start,
        ));
    }
    // Preserve the second half of H/J for changed evidence during discovery.
    // Once discovery is exhausted (including B=0), use any remainder on saved
    // text. An unavailable active tranche retains its reserve for restoration.
    if discovery_finished {
        enrichment_status = if components.enrichment {
            jobs::open_enrichment_reserve(store)?;
            step(store, "enrichment", || {
                enrichment::run(store, inference, model, &mut progress)
            })?
        } else {
            Default::default()
        };
        // A late owner/name edit can change eligibility after the last tranche.
        // This finite final pass never refills a ledger or retries terminal work.
        relationship_scenes = observe_relationship_scenes(
            store,
            inference,
            model,
            components.comparison,
            true,
            &mut progress,
        )?;
        let (index, mut dossier) = step(store, "derive", || publication::derive(store))?;
        comparisons = if components.comparison {
            step(store, "comparison", || {
                comparison::compare(
                    store,
                    &index,
                    &mut dossier.predictions,
                    inference,
                    model,
                    &mut progress,
                )
            })?
        } else {
            Default::default()
        };
        passes.push(json!({"enrichment":enrichment_status,"relationship_scenes":relationship_scenes,"comparison":comparisons}));
    }
    let durable_followup = discovery::provider_state(store)?;
    if matches!(followup, ProviderState::Available { .. }) {
        followup = durable_followup;
    }
    store.write(|tx| {
        tx.set(
            "dossier_followup_provider",
            &serde_json::to_string(&followup)?,
        )
    })?;
    let animals = if components.animal_identity {
        match crate::animals::cli::run_configured_for_dossier(store, native) {
            Ok(status) => serde_json::to_value(status)?,
            Err(error) => json!({"state":"unavailable","reason":format!("{error:#}")}),
        }
    } else {
        json!({"state":"disabled_by_frozen_evaluation","reason":"Evaluation component switch; ordinary runs enable all components"})
    };
    // Last model call: a readable profile written from the final findings.
    let narrative = if discovery_finished && components.comparison {
        let start = Instant::now();
        progress(Progress::step("Writing your profile", 0, 1, start));
        // The profile is written from lines that name places. Name them from
        // the offline map first, as export would, so the saved profile still
        // matches the report export writes. A failure is recorded by export.
        let _ = step(store, "maps-plan", || plan_available_maps(store));
        let dossier = step(store, "derive", || publication::derive(store))?.1;
        let value = step(store, "narrative", || {
            Ok(super::narrative::run(store, &dossier, inference, model))
        })?;
        let mut done = Progress::step("Writing your profile", 1, 1, start);
        done.reused = usize::from(value["state"] == "reused");
        if value["state"] == "too_few_findings" {
            done.stage = "Profile skipped for too few findings".into();
        } else {
            done.failed = usize::from(!matches!(
                value["state"].as_str(),
                Some("written" | "reused")
            ));
        }
        progress(done);
        value
    } else {
        json!({"state":"skipped"})
    };
    let wrote_narrative = matches!(narrative["state"].as_str(), Some("written" | "reused"));
    // Reported on the final pass; never a pass of its own.
    if let Some(last) = passes.last_mut() {
        last["narrative"] = narrative;
    }
    let mut publication = step(store, "export", || publication::export(store))?;
    // Map work has an independent cumulative allowance and can never block
    // publication of text conclusions. Its CLI writes publication checkpoints.
    let start = Instant::now();
    progress(Progress::step("Building report maps", 0, 1, start));
    let maps = step(store, "maps", || prepare_available_maps(store));
    let mut done = Progress::step("Building report maps", 1, 1, start);
    if let Err(error) = maps {
        done.failed = 1;
        store.write(|tx| tx.set("dossier_map_preparation_error", &format!("{error:#}")))?;
    }
    progress(done);
    let save_start = Instant::now();
    progress(Progress::step("Saving your report", 0, 1, save_start));
    if wrote_narrative
        && let Some(rewritten) = step(store, "narrative", || {
            narrative_after_maps(store, inference, model)
        })?
    {
        if let Some(last) = passes.last_mut() {
            last["narrative_after_maps"] = rewritten;
        }
        publication = step(store, "export", || publication::export(store))?;
    }
    if let Some(id) = store.get("dossier_latest")? {
        publication["publication_id"] = json!(id);
    }
    let refresh_needed = publication["state"] == "refresh_needed";
    let (current_input_revision, current_basis_hash) = {
        let current = step(store, "derive", || publication::derive(store))?.1;
        (current.input_revision, current.basis_hash)
    };
    let state = if comparisons.fallback > 0
        || comparisons.failed > 0
        || ["failed", "deferred", "fallback", "uncovered_pairs"]
            .iter()
            .any(|key| relationship_scenes[key].as_u64().unwrap_or(0) > 0)
        || enrichment_status.failed > 0
        || enrichment_status.deferred > 0
        || enrichment_status.reason.is_some()
        || matches!(
            animals["state"].as_str(),
            Some("unavailable" | "partial" | "deferred" | "failed")
        )
        || refresh_needed
        || !matches!(followup, ProviderState::Available { .. })
    {
        PhaseState::CompleteWithGaps
    } else {
        PhaseState::Complete
    };
    let plan = LoopPlan {
        schema_version: "dossier-loop-v1".into(),
        input_revision: current_input_revision,
        basis_hash: current_basis_hash,
        state,
        comparison: serde_json::to_value(comparisons)?,
        followup,
        publication_id: publication["publication_id"].as_str().map(str::to_owned),
        refresh_needed,
        enrichment: serde_json::to_value(enrichment_status)?,
        passes,
        provider_paths: BTreeMap::from([
            ("native".into(), native.to_string_lossy().into_owned()),
            ("inference".into(), inference.to_string_lossy().into_owned()),
            (
                "model".into(),
                model.join("config.json").to_string_lossy().into_owned(),
            ),
        ]),
        provider_available: BTreeMap::from([
            ("native".into(), native.is_file()),
            ("inference".into(), inference.is_file()),
            ("model".into(), model.join("config.json").is_file()),
        ]),
        animals,
    };
    store.write(|tx| persistence::runtime(tx, RecordKind::Loop, LOOP_ID, &plan))?;
    let success = plan.comparison["completed"].as_u64().unwrap_or(0)
        + plan.comparison["reused"].as_u64().unwrap_or(0);
    // Failed comparison jobs already contribute to the fallback count.
    let planned = success + plan.comparison["fallback"].as_u64().unwrap_or(0);
    progress(Progress::step("Saving your report", 1, 1, save_start));
    Ok(
        json!({"state":state,"planned_packets":planned,"successful_packets":success,"stale":false,"plan":plan}),
    )
}
/// Runs one reconcile step and records its time in runtime_ledger (phase
/// `dossier-reconcile`), so a run shows where the time outside the model went.
fn step<T>(store: &Store, name: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    publication::timed(store, "dossier-reconcile", name, f)
}
/// Whether the focused relationship-photo observation runs. Measured on a
/// real run, it added person descriptions but changed no role or row: pair
/// scenes and library statistics decide roles. Off, it also stops spending
/// the follow-up allowance and marking runs incomplete when its time ran out.
const RELATIONSHIP_SCENES: bool = false;

fn observe_relationship_scenes(
    store: &Store,
    inference: &Path,
    model: &Path,
    enabled: bool,
    followup: bool,
    progress: &mut impl FnMut(Progress),
) -> Result<Value> {
    if !enabled || !RELATIONSHIP_SCENES {
        return Ok(Value::Null);
    }
    // Selection's full source index is dropped before dispatch; the observer
    // retains only its bounded source inputs and releases them before comparison.
    let plan = if followup {
        let (index, dossier) = publication::derive(store)?;
        super::relationship_scene::followup_selection_from_index(
            store,
            &index,
            &dossier.predictions,
        )?
    } else {
        super::relationship_scene::selection(store)?
    };
    Ok(serde_json::to_value(super::relationship_scene::run(
        store,
        inference,
        model,
        super::policy::EFFORT,
        &plan,
        progress,
    )?)?)
}
/// Place names can still change during map work (a pack prepared late, or
/// "Retry map" after the report). A profile written for the old names is
/// then written again for the renamed lines, not dropped. `None` when the
/// saved profile still matches; otherwise the narrative step's outcome, and
/// the caller exports the report again.
pub fn narrative_after_maps(
    store: &Store,
    inference: &Path,
    model: &Path,
) -> Result<Option<Value>> {
    let dossier = publication::derive(store)?.1;
    if dossier.narrative.is_some() {
        return Ok(None);
    }
    Ok(Some(super::narrative::run(
        store, &dossier, inference, model,
    )))
}
/// Resolves place names from the offline map without rendering anything.
fn plan_available_maps(store: &Store) -> Result<()> {
    let renderer = publication::resolve_map_renderer(store, None, None)?;
    let packs = crate::analysis_assets::selection::resolve_for_maps(store, None)?;
    if packs.is_dir() {
        publication::prepare_maps_plan(store, &packs, renderer.as_ref())?;
    }
    Ok(())
}
fn prepare_available_maps(store: &Store) -> Result<()> {
    use crate::maps::{self, cli::MapCommand};
    let renderer = publication::resolve_map_renderer(store, None, None)?
        .context("Compatible local map renderer unavailable")?;
    let packs = crate::analysis_assets::selection::resolve_for_maps(store, None)?;
    if !packs.is_dir() {
        return Ok(());
    }
    let plan = publication::prepare_maps_plan(store, &packs, Some(&renderer))?;
    maps::cli::execute_with_checkpoint(
        store,
        MapCommand::PrepareMapWork {
            publication: Some(plan.queue_id),
            publication_id: None,
            packs: Some(packs),
            map_worker: Some(renderer.path),
            prepare_regions: false,
            // The run itself is the request to draw maps: a queue paused when
            // the report window closed during "Retry map" continues here.
            resume: true,
            new_allowance: false,
            inference_worker: None,
            model: None,
        },
        |_, _, _| {
            let saved = publication::export_with_checkpoint(store, || Ok(()))?;
            Ok(saved["publication_id"].as_str().map(str::to_owned))
        },
    )?;
    Ok(())
}
pub fn final_audit(store: &Store) -> Result<Value> {
    let saved_basis = publication::load(store, None)?.dossier.basis_hash;
    let current_basis = publication::derive(store)?.1.basis_hash;
    let fresh = saved_basis == current_basis;
    let native = crate::workflow::coverage::native(store)?;
    let ledger = jobs::ledger(store)?;
    let phase = phase_state(store)?;
    Ok(
        json!({"version":"dossier-completion-audit-v1","complete":fresh&&phase==PhaseState::Complete&&native["complete"]==true,
        "checks":{"publication_current":fresh,"dossier_terminal":!phase.pending(),"budget_saved":ledger.is_some()},"native":native,
        "map_work_is_independent":true,"empirical_quality":"not_established_by_engineering_checks"}),
    )
}
