//! Immutable dossier publications. Rendering precedes a short semantic-basis
//! check under the writer lock; job ledger writes cannot invalidate the report.
mod presentation;
mod reader;
pub use presentation::write_presentation;
mod worker;
pub use worker::resolve_map_renderer;

use super::{
    index::EvidenceIndex,
    persistence::{self, RecordKind},
    *,
};
use crate::{
    artifacts,
    model::{Asset, digest},
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummarySentence {
    pub text: String,
    pub prediction_ids: Vec<String>,
    pub subjects: Vec<SubjectRef>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DossierSnapshot {
    pub schema_version: String,
    pub input_revision: String,
    pub basis_hash: String,
    pub entities: Vec<DossierEntity>,
    pub predictions: Vec<Prediction>,
    pub evidence: BTreeMap<String, EvidenceRecord>,
    pub sources: BTreeMap<String, Asset>,
    pub summary: Vec<SummarySentence>,
    pub providers: BTreeMap<String, ProviderState>,
    pub policy_versions: BTreeMap<String, String>,
    pub identity_lineage: Vec<EntityLineage>,
    pub maps: Vec<crate::maps::MapCard>,
    #[serde(default)]
    pub animals: Vec<animal_domain::AnimalCard>,
    #[serde(default)]
    pub edits: Vec<review::EditState>,
    pub geography: geographic::GeographicProjection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<scope::DossierScope>,
    /// Readable profile written from the findings; prose, not a cited conclusion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrative: Option<super::narrative::Narrative>,
}
impl DossierSnapshot {
    pub fn fingerprint(&self) -> Result<String> {
        let basis = fingerprint(&(
            &self.input_revision,
            self.predictions
                .iter()
                .map(|p| (&p.id, &p.revision))
                .collect::<Vec<_>>(),
            &self.entities,
            &self.summary,
            &self.providers,
            &self.policy_versions,
            &self.identity_lineage,
            &self.maps,
            &self.animals,
            &self.edits,
            &self.geography,
        ))?;
        let basis = match &self.scope {
            Some(scope) => fingerprint(&(&basis, scope))?,
            None => basis,
        };
        match &self.narrative {
            Some(narrative) => fingerprint(&(&basis, narrative)),
            None => Ok(basis),
        }
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == SCHEMA_VERSION,
            "unsupported_schema: {}",
            self.schema_version
        );
        ensure!(
            self.basis_hash == self.fingerprint()?,
            "Dossier publication basis mismatch"
        );
        let entities: BTreeSet<_> = self.entities.iter().map(|e| e.subject.clone()).collect();
        if let Some(scope) = &self.scope {
            ensure!(scope.version == scope::VERSION, "Unsupported dossier scope");
            if let Some(owner) = &scope.owner {
                ensure!(
                    scope.status == "ready"
                        && self.entities.iter().filter(|e| e.owner).count() == 1
                        && self.entities.iter().any(|e| e.owner && e.subject == *owner),
                    "Dossier owner binding is inconsistent"
                );
                for prediction in &self.predictions {
                    ensure!(
                        prediction.subjects.contains(owner)
                            && prediction
                                .subjects
                                .iter()
                                .filter(|s| matches!(
                                    s.kind,
                                    SubjectKind::Person
                                        | SubjectKind::DocumentSubject
                                        | SubjectKind::Animal
                                ))
                                .all(|s| *s == *owner || scope.named_subject_ids.contains(&s.id)),
                        "Prediction is outside the owner dossier scope"
                    );
                }
                ensure!(
                    self.animals
                        .iter()
                        .all(|a| scope.named_subject_ids.contains(&a.subject.id)),
                    "Unnamed animal in owner dossier"
                );
            } else {
                ensure!(
                    matches!(scope.status.as_str(), "owner_required" | "ambiguous_owner")
                        && self.predictions.is_empty()
                        && self.animals.is_empty()
                        && self.maps.is_empty(),
                    "Ownerless dossier must not contain findings"
                );
            }
        }
        for row in self.evidence.values() {
            row.validate()?;
            ensure!(
                row.root_sources
                    .iter()
                    .all(|s| self.sources.contains_key(s)),
                "Evidence source missing from snapshot"
            );
        }
        for p in &self.predictions {
            p.validate(&self.evidence)?;
            ensure!(
                p.subjects.iter().all(|s| entities.contains(s)),
                "Prediction subject missing from snapshot"
            );
        }
        for sentence in &self.summary {
            ensure!(
                !sentence.prediction_ids.is_empty()
                    && sentence
                        .prediction_ids
                        .iter()
                        .all(|id| self.predictions.iter().any(|p| &p.id == id)),
                "Summary has an uncited sentence"
            );
        }
        let mut graph: BTreeMap<String, BTreeSet<Dependency>> = self
            .evidence
            .values()
            .map(|e| (e.id.clone(), e.dependencies.clone()))
            .chain(
                self.predictions
                    .iter()
                    .map(|p| (p.id.clone(), p.derivation.dependencies.clone())),
            )
            .collect();
        for entity in &self.entities {
            let mut dependencies = entity.source_subject_links.clone();
            for alias in &entity.aliases {
                let id = alias.id(&entity.subject)?;
                let edges = graph.entry(id.clone()).or_default();
                edges.extend(alias.dependencies.clone());
                edges.extend(alias.evidence_ids.iter().map(|e| Dependency {
                    id: e.clone(),
                    revision: e.clone(),
                    kind: DependencyKind::Observed,
                }));
                dependencies.insert(Dependency {
                    id,
                    revision: fingerprint(alias)?,
                    kind: DependencyKind::Alias,
                });
            }
            ensure!(
                !graph.contains_key(&entity.subject.id),
                "Entity dependency identity collision"
            );
            graph.insert(entity.subject.id.clone(), dependencies);
        }
        for dependencies in graph.values() {
            for dependency in dependencies {
                if matches!(
                    dependency.kind,
                    DependencyKind::Alias | DependencyKind::Entity
                ) {
                    ensure!(
                        graph.contains_key(&dependency.id),
                        "Unresolved entity/alias dependency"
                    );
                }
            }
        }
        validate_dependencies(&graph)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub media_type: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: String,
    pub publication_id: String,
    pub basis_hash: String,
    pub revision: String,
    pub reader_file: String,
    pub snapshot_file: String,
    pub artifacts: Vec<Artifact>,
    pub prediction_revisions: BTreeMap<String, String>,
    pub policy_versions: BTreeMap<String, String>,
    pub model_version: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publication {
    pub manifest: Manifest,
    pub dossier: DossierSnapshot,
    pub reader: String,
}

fn previous(store: &Store) -> Result<Option<Publication>> {
    store
        .get("dossier_latest")?
        .map(|id| persistence::read(store, RecordKind::Publication, &id))
        .transpose()
        .map(Option::flatten)
}
/// Pointer discovery is deliberately independent of execution-policy decoding.
/// Opening the report still verifies its complete immutable artifact manifest.
pub fn status(store: &Store) -> Result<Value> {
    let _snapshot = store.snapshot()?;
    let id = store.get("dossier_latest")?;
    let refresh_needed = store.get("dossier_refresh_needed")?.as_deref() == Some("true");
    // A cheap opaque edit token permits one automatic refresh per changed input
    // after a failed attempt. It is not an analytical or publication fingerprint.
    let refresh_revision = if refresh_needed {
        Some(fingerprint(&(
            store.feedback_rows()?,
            store.get("animal-review-state-1")?,
            store.get("dossier-review-history-v1")?,
        ))?)
    } else {
        None
    };
    Ok(
        json!({"schema_version":"publication-status-v1","publication_id":id,
        "dossier_available":id.is_some(),"legacy_available":store.root.join("connected-profile.md").is_file(),
        "refresh_needed":refresh_needed,"refresh_revision":refresh_revision}),
    )
}
pub fn derive(store: &Store) -> Result<(EvidenceIndex, DossierSnapshot)> {
    let _snapshot = store.snapshot()?;
    // Reconciliation needs earlier prediction periods, not another complete
    // retained copy of the source metadata, evidence and rendered publication.
    let previous_predictions = previous(store)?
        .map(|publication| publication.dossier.predictions)
        .unwrap_or_default();
    let plan = store
        .get_json::<Value>("fresh_pipeline")?
        .unwrap_or(Value::Null);
    let model = plan["model_digest"].as_str().unwrap_or("unavailable");
    let (index, mut predictions, animals) = analytical(store, &previous_predictions, model)?;
    drop(previous_predictions);
    let expected_comparisons = predictions
        .iter()
        .map(|p| comparison::packets(&index, p).map(|rows| rows.len()))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .sum::<usize>();
    let applied_comparisons = comparison::apply_saved(store, &index, &mut predictions)?;
    project(
        store,
        index,
        predictions,
        animals,
        (expected_comparisons, applied_comparisons),
        model,
    )
}

/// Guess passes that run on every publication: pair-photo and library-prior
/// relationship guesses, then refreshed wording. Evaluation applies the same
/// passes so its scores describe the findings the reader sees.
pub(crate) fn apply_guesses(
    store: &Store,
    index: &EvidenceIndex,
    predictions: &mut [Prediction],
) -> Result<()> {
    // A guess never blocks publication.
    let (verdicts, generation_apart) = pair_scene::readings(store, index).unwrap_or_default();
    relationships::guess_from_pair_scenes(index, predictions, &verdicts)?;
    relationships::guess_from_library(index, predictions, &generation_apart)?;
    domains::refresh_wording(index, predictions);
    relationships::refresh_wording(index, predictions);
    Ok(())
}

fn project(
    store: &Store,
    mut index: EvidenceIndex,
    mut predictions: Vec<Prediction>,
    animals: Vec<animal_domain::AnimalCard>,
    (expected_comparisons, applied_comparisons): (usize, usize),
    model: &str,
) -> Result<(EvidenceIndex, DossierSnapshot)> {
    let comparison_version = policy::COMPARISON;
    index.providers.insert("hypothesis_comparison".into(), if expected_comparisons == applied_comparisons {
        ProviderState::Available {version:comparison_version.into()}
    } else if applied_comparisons > 0 {
        ProviderState::Partial {version:comparison_version.into(),reason:format!("{applied_comparisons} of {expected_comparisons} current evidence packets assessed; remaining conclusions use source-based rules")}
    } else { ProviderState::Unavailable {reason:"Local model assessment has not completed for current evidence; conclusions use source-based rules".into()} });
    if let Some(state) = store.get_json::<ProviderState>("dossier_followup_provider")? {
        index.providers.insert("question_discovery".into(), state);
    }
    apply_guesses(store, &index, &mut predictions)?;
    animal_domain::refresh_wording(&index, &mut predictions)?;
    let geography = geographic::augment(store, &mut index.clone())?;
    let (maps, maps_limited) = project_maps(store, &index, &predictions, &geography)?;
    if maps_limited {
        index.providers.insert("detailed_maps".into(), ProviderState::Partial {
            version: geographic::VERSION.into(),
            reason: "Some map views exceed the saved map limit. Their source evidence is still available.".into(),
        });
    }
    let summary = predictions
        .iter()
        .filter(|p| !p.wording.is_empty())
        .map(|p| {
            let names = p
                .subjects
                .iter()
                .filter_map(|s| index.entities.get(&s.id))
                .map(|e| e.display_label.as_str())
                .collect::<Vec<_>>()
                .join(" and ");
            SummarySentence {
                text: format!("{names}: {}.", p.wording),
                prediction_ids: vec![p.id.clone()],
                subjects: p.subjects.clone(),
            }
        })
        .collect();
    let edits = review::states(
        store,
        &predictions,
        &index.entities.values().cloned().collect::<Vec<_>>(),
    )?;
    let mut dossier = DossierSnapshot {
        schema_version: SCHEMA_VERSION.into(),
        input_revision: index.revision.clone(),
        basis_hash: String::new(),
        entities: scope::published_entities(&index, &predictions, &animals),
        predictions,
        evidence: index.evidence.clone(),
        sources: index.sources.clone(),
        summary,
        providers: index.providers.clone(),
        policy_versions: BTreeMap::from([
            (
                "pipeline".into(),
                store
                    .get_json::<Value>("fresh_pipeline")?
                    .and_then(|p| p["version"].as_str().map(str::to_owned))
                    .unwrap_or_else(|| "saved-evidence".into()),
            ),
            ("candidate".into(), policy::CANDIDATES.into()),
            ("ranker".into(), policy::RANKER.into()),
            ("wording".into(), policy::WORDING.into()),
            ("reader".into(), reader::VERSION.into()),
            ("scope".into(), scope::VERSION.into()),
            ("animal_dossier".into(), animal_domain::VERSION.into()),
            ("enrichment".into(), enrichment::contract(store)?),
            ("effort".into(), policy::EFFORT.into()),
            ("model".into(), model.into()),
        ]),
        identity_lineage: geography.lineage.clone(),
        maps,
        animals,
        edits,
        geography,
        scope: index.scope.clone(),
        narrative: None,
    };
    super::narrative::attach(store, &mut dossier)?;
    dossier.basis_hash = dossier.fingerprint()?;
    dossier.validate()?;
    Ok((index, dossier))
}
/// Reconstruct only analytical inputs/results; never reads model assessment
/// outputs or mutable map queues. Used for same-transaction dependency checks.
pub fn analytical(
    store: &Store,
    previous: &[Prediction],
    model: &str,
) -> Result<(
    EvidenceIndex,
    Vec<Prediction>,
    Vec<animal_domain::AnimalCard>,
)> {
    analytical_from_inputs(store, previous, model, true)
}

fn analytical_from_inputs(
    store: &Store,
    previous: &[Prediction],
    model: &str,
    apply_finding_feedback: bool,
) -> Result<(
    EvidenceIndex,
    Vec<Prediction>,
    Vec<animal_domain::AnimalCard>,
)> {
    let mut index = index::build(store)?;
    review::apply_bindings(store, &mut index)?;
    scope::configure(store, &mut index, &[])?;
    super::relationship_scene::augment(store, &mut index)?;
    geographic::augment(store, &mut index)?;
    let mut predictions = domains::derive(&mut index, previous, model)?;
    let mut animals = animal_domain::augment(store, &mut index)?;
    review::apply_display_names(store, &mut index)?;
    scope::configure(store, &mut index, &animals.cards)?;
    animals
        .cards
        .retain(|card| scope::eligible(&index, &card.subject));
    for card in &mut animals.cards {
        card.associated_people.retain(|id| {
            index
                .scope
                .as_ref()
                .and_then(|s| s.owner.as_ref())
                .is_some_and(|owner| owner.id == *id)
        });
    }
    predictions.extend(animals.predictions);
    predictions.extend(relationships::derive(&mut index, previous, model)?);
    review::apply_display_names(store, &mut index)?;
    for card in &mut animals.cards {
        if let Some(entity) = index.entities.get(&card.subject.id) {
            card.display_label = entity.display_label.clone();
        }
    }
    if apply_finding_feedback {
        review::apply(store, &mut index, &mut predictions)?;
    }
    predictions.retain(|prediction| scope::allows_prediction(&index, prediction));
    index.providers.extend(animals.providers);
    index.revision = index.analytical_revision()?;
    predictions.sort_by(|a, b| a.id.cmp(&b.id));
    Ok((index, predictions, animals.cards))
}
fn safe_path(root: &Path, path: &str) -> Result<std::path::PathBuf> {
    ensure!(
        !path.is_empty()
            && Path::new(path)
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "Invalid saved artifact path"
    );
    let joined = root.join(path);
    if joined.exists() {
        ensure!(
            joined.canonicalize()?.starts_with(root.canonicalize()?),
            "Artifact escapes workspace"
        );
    }
    Ok(joined)
}
fn prepare(dossier: DossierSnapshot) -> Result<Publication> {
    let reader = if let Some(scope) = &dossier.scope {
        reader::render_owner(
            &dossier.entities,
            &dossier.predictions,
            &dossier.animals,
            scope,
        )?
    } else {
        reader::render(&dossier.entities, &dossier.predictions)?
    };
    let body = serde_json::to_vec(&dossier)?;
    let snapshot_file = format!("dossier-{}.json", digest(&body));
    let reader_file = format!("dossier-{}.md", digest(reader.as_bytes()));
    let mut artifacts = vec![
        Artifact {
            path: snapshot_file.clone(),
            sha256: digest(&body),
            bytes: body.len() as u64,
            media_type: "application/json".into(),
        },
        Artifact {
            path: reader_file.clone(),
            sha256: digest(reader.as_bytes()),
            bytes: reader.len() as u64,
            media_type: "text/markdown".into(),
        },
    ];
    for card in &dossier.maps {
        for image in &card.artifacts {
            artifacts.push(Artifact {
                path: image.path.clone(),
                sha256: image.sha256.clone(),
                bytes: image.bytes,
                media_type: "image/png".into(),
            });
        }
    }
    let id = format!(
        "dossier-publication-{}",
        fingerprint(&(&dossier.basis_hash, &artifacts))?
    );
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION.into(),
        publication_id: id,
        basis_hash: dossier.basis_hash.clone(),
        revision: dossier.basis_hash.clone(),
        reader_file,
        snapshot_file,
        artifacts,
        prediction_revisions: dossier
            .predictions
            .iter()
            .map(|p| (p.id.clone(), p.revision.clone()))
            .collect(),
        policy_versions: dossier.policy_versions.clone(),
        model_version: dossier.policy_versions["model"].clone(),
    };
    Ok(Publication {
        manifest,
        dossier,
        reader,
    })
}
pub fn export(store: &Store) -> Result<Value> {
    let preparation = (|| -> Result<()> {
        let renderer = resolve_map_renderer(store, None, None)?;
        let packs = crate::analysis_assets::selection::resolve_for_maps(store, None)?;
        prepare_maps_plan(store, &packs, renderer.as_ref())?;
        Ok(())
    })();
    if let Err(error) = preparation {
        store.write(|tx| tx.set("dossier_map_preparation_error", &format!("{error:#}")))?;
    }
    export_with_checkpoint(store, || Ok(()))
}
/// Attempt publication after the edit transaction has committed. The receipt is
/// separate so a failed refresh cannot be mistaken for a failed save.
pub fn refresh_after_review(store: &Store) -> Value {
    let refresh = (|| -> Result<Value> {
        let locked = Store::open(&store.root)?;
        match export(&locked) {
            Ok(report) => Ok(report),
            Err(error) => {
                locked.write(|tx| tx.set("dossier_refresh_needed", "true"))?;
                Err(error)
            }
        }
    })();
    refresh.unwrap_or_else(|error| {
        json!({
            "schema_version": SCHEMA_VERSION,
            "state": "refresh_needed",
            "reason": format!("{error:#}"),
        })
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PreparedMaps {
    plan: geographic::MapPlan,
    targets_hash: String,
}
pub fn prepare_maps_plan(
    store: &Store,
    packs: &Path,
    renderer: Option<&crate::maps::MapRenderer>,
) -> Result<geographic::MapPlan> {
    let plan = {
        let (index, dossier) = derive(store)?;
        geographic::prepare_plan(store, &index, &dossier.predictions, packs, renderer)?
    };
    let targets = {
        let (index, dossier) = derive(store)?;
        geographic::map_targets(&index, &dossier.predictions, &dossier.geography)?
    };
    ensure!(
        fingerprint(&(geographic::VERSION, &targets))? == plan.target_fingerprint,
        "Map targets changed during preparation; current dossier remains available and map work can be replanned"
    );
    let prepared = PreparedMaps {
        plan: plan.clone(),
        targets_hash: fingerprint(&targets)?,
    };
    store.write(|tx| {
        tx.set("dossier_map_plan", &serde_json::to_string(&prepared)?)?;
        tx.set("dossier_map_packs", &packs.to_string_lossy())?;
        if let Some(renderer) = renderer {
            tx.set("dossier_map_worker", &renderer.path.to_string_lossy())?;
            tx.set("dossier_map_preparation_error", "")?;
        }
        Ok(())
    })?;
    Ok(plan)
}
fn project_maps(
    store: &Store,
    index: &EvidenceIndex,
    predictions: &[Prediction],
    geography: &geographic::GeographicProjection,
) -> Result<(Vec<crate::maps::MapCard>, bool)> {
    let (targets, limited) = geographic::bounded_map_targets(index, predictions, geography);
    if let Some(saved) = store.get_json::<PreparedMaps>("dossier_map_plan")?
        && saved.targets_hash == fingerprint(&targets)?
        && saved.plan.target_fingerprint == fingerprint(&(geographic::VERSION, &targets))?
        && let Ok(cards) = geographic::ready_cards_checked(store, &saved.plan, index, predictions)
    {
        return Ok((cards, limited));
    }
    let cards = targets
        .into_iter()
        .map(|target| {
            let (viewport, geometry_error) = match crate::maps::Viewport::fit(&target.extent) {
                Ok(viewport) => (viewport, None),
                Err(error) => (None, Some(error.to_string())),
            };
            crate::maps::MapCard {
                target_id: target.id,
                site_id: target.site_id,
                state: if viewport.is_some() {
                    crate::maps::MapCardState::RenderDeferred
                } else {
                    crate::maps::MapCardState::MissingGeometry
                },
                reason: geometry_error.or_else(|| {
                    Some(
                        if viewport.is_some() {
                            "Local map preparation has not completed"
                        } else {
                            "The saved sources do not resolve this location spatially"
                        }
                        .into(),
                    )
                }),
                viewport,
                render_input_hash: None,
                pack_manifest_hash: None,
                attribution: vec![],
                artifacts: vec![],
            }
        })
        .collect();
    Ok((cards, limited))
}
pub fn export_with_checkpoint(
    store: &Store,
    mut before_commit: impl FnMut() -> Result<()>,
) -> Result<Value> {
    for _ in 0..3 {
        let (index, dossier) = derive(store)?;
        let publication = prepare(dossier)?;
        let snapshot_bytes = serde_json::to_vec(&publication.dossier)?;
        artifacts::stage(
            &safe_path(&store.root, &publication.manifest.snapshot_file)?,
            &snapshot_bytes,
        )?;
        drop(snapshot_bytes);
        artifacts::stage(
            &safe_path(&store.root, &publication.manifest.reader_file)?,
            publication.reader.as_bytes(),
        )?;
        before_commit()?;
        let tx = store.edit()?;
        // Compare the actual basis, not SQLite's coarse mutation counter.
        if derive(store)?.1.basis_hash != publication.manifest.basis_hash {
            tx.rollback()?;
            continue;
        }
        for row in index.evidence.values() {
            persistence::immutable(&tx, RecordKind::Evidence, &row.id, &row.id, row)?;
        }
        for p in &publication.dossier.predictions {
            persistence::immutable(
                &tx,
                RecordKind::Prediction,
                &format!("{}@{}@{}", p.id, p.revision, fingerprint(p)?),
                &p.revision,
                p,
            )?;
        }
        persistence::immutable(
            &tx,
            RecordKind::Index,
            &format!("dossier-index-{}", fingerprint(&index)?),
            &index.revision,
            &index,
        )?;
        persistence::immutable(
            &tx,
            RecordKind::Publication,
            &publication.manifest.publication_id,
            &publication.manifest.basis_hash,
            &publication,
        )?;
        tx.set("dossier_latest", &publication.manifest.publication_id)?;
        tx.set("dossier_refresh_needed", "false")?;
        tx.commit()?;
        if let Some(prepared) = store.get_json::<PreparedMaps>("dossier_map_plan")?
            && fingerprint(&geographic::ready_cards(store, &prepared.plan)?)?
                == fingerprint(&publication.dossier.maps)?
        {
            crate::maps::bind_map_publication(
                store,
                &prepared.plan.queue_id,
                &publication.manifest.publication_id,
            )?;
        }
        let manifest = serde_json::to_value(&publication.manifest)?;
        artifacts::refresh_alias(
            &store.root.join("dossier.md"),
            &publication.reader,
            &manifest,
        )?;
        return Ok(manifest);
    }
    store.write(|tx| tx.set("dossier_refresh_needed", "true"))?;
    Ok(
        json!({"schema_version":SCHEMA_VERSION,"state":"refresh_needed","publication_id":store.get("dossier_latest")?,"reason":"Evidence changed during three bounded publication attempts"}),
    )
}
pub fn load(store: &Store, id: Option<&str>) -> Result<Publication> {
    let _snapshot = store.snapshot()?;
    let id = id
        .map(str::to_owned)
        .or(store.get("dossier_latest")?)
        .context("No saved dossier publication")?;
    let saved: Publication = persistence::read(store, RecordKind::Publication, &id)?
        .context("missing_saved_artifact: publication")?;
    ensure!(
        saved.manifest.schema_version == SCHEMA_VERSION,
        "unsupported_schema: {}",
        saved.manifest.schema_version
    );
    ensure!(
        saved.manifest.publication_id == id
            && saved.manifest.basis_hash == saved.dossier.basis_hash
            && id
                == format!(
                    "dossier-publication-{}",
                    fingerprint(&(&saved.manifest.basis_hash, &saved.manifest.artifacts))?
                ),
        "Saved dossier identity mismatch"
    );
    saved.dossier.validate()?;
    ensure!(
        saved.manifest.snapshot_file != saved.manifest.reader_file,
        "Saved snapshot and reader paths collide"
    );
    ensure!(
        saved
            .manifest
            .artifacts
            .iter()
            .any(|a| a.path == saved.manifest.snapshot_file)
            && saved
                .manifest
                .artifacts
                .iter()
                .any(|a| a.path == saved.manifest.reader_file),
        "Missing required saved artifact manifest entry"
    );
    let valid_hash = |hash: &str| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let mut images = BTreeMap::new();
    for card in &saved.dossier.maps {
        for image in &card.artifacts {
            ensure!(
                (1..=2).contains(&image.scale)
                    && image.width == 360 * u32::from(image.scale)
                    && image.height == 224 * u32::from(image.scale)
                    && image.bytes > 0
                    && image.bytes <= 8 * 1024 * 1024
                    && valid_hash(&image.sha256)
                    && valid_hash(&image.render_input_hash)
                    && valid_hash(&image.renderer_sha256)
                    && card.render_input_hash.as_deref() == Some(&image.render_input_hash)
                    && image.path != saved.manifest.snapshot_file
                    && image.path != saved.manifest.reader_file,
                "Invalid saved map artifact receipt"
            );
            if let Some(previous) = images.insert(image.path.as_str(), image) {
                ensure!(
                    fingerprint(previous)? == fingerprint(image)?,
                    "Conflicting saved map artifact receipts"
                );
            }
        }
    }
    let mut manifested_images = BTreeSet::new();
    for artifact in &saved.manifest.artifacts {
        ensure!(
            !artifact.path.is_empty()
                && Path::new(&artifact.path)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
                && valid_hash(&artifact.sha256),
            "Invalid saved artifact metadata"
        );
        if artifact.path != saved.manifest.snapshot_file
            && artifact.path != saved.manifest.reader_file
        {
            let image = images
                .get(artifact.path.as_str())
                .context("Saved manifest has an unreferenced map artifact")?;
            ensure!(
                artifact.media_type == "image/png"
                    && artifact.sha256 == image.sha256
                    && artifact.bytes == image.bytes,
                "Saved map artifact differs from its immutable receipt"
            );
            manifested_images.insert(artifact.path.as_str());
            // Map pixels are independent recoverable artifacts. Keep the exact
            // frozen receipt; the map view/worker validates actual bytes and
            // filesystem containment when opening them. Missing/corrupt pixels
            // must not prevent reading core evidence or preparing a replacement.
            continue;
        }
        ensure!(
            artifact.media_type
                == if artifact.path == saved.manifest.snapshot_file {
                    "application/json"
                } else {
                    "text/markdown"
                },
            "Invalid core artifact media type"
        );
        let path = safe_path(&store.root, &artifact.path)?;
        let bytes = std::fs::read(path)
            .with_context(|| format!("missing_saved_artifact: {}", artifact.path))?;
        ensure!(
            bytes.len() as u64 == artifact.bytes && digest(&bytes) == artifact.sha256,
            "hash_mismatch: {}",
            artifact.path
        );
        if artifact.path == saved.manifest.snapshot_file {
            // Value serialization only clones an already ordered JSON tree.
            // Consume that tree and finish its hash before constructing the
            // saved dossier's Value, keeping one full comparison tree alive.
            let artifact_basis = snapshot_fingerprint(&bytes)?;
            let saved_basis = fingerprint(&saved.dossier)?;
            ensure!(
                artifact_basis == saved_basis,
                "Saved snapshot differs from its publication record"
            );
        }
        if artifact.path == saved.manifest.reader_file {
            ensure!(
                bytes == saved.reader.as_bytes(),
                "Saved reader differs from its publication record"
            );
        }
    }
    ensure!(
        images.keys().all(|path| manifested_images.contains(path)),
        "Saved map receipt is missing from the artifact manifest"
    );
    Ok(saved)
}

fn snapshot_fingerprint(bytes: &[u8]) -> Result<String> {
    super::numeric::fingerprint(serde_json::from_slice::<Value>(bytes)?)
}

pub fn evidence(store: &Store, publication: &str, prediction: &str) -> Result<Value> {
    let saved = load(store, Some(publication))?;
    let p = saved
        .dossier
        .predictions
        .iter()
        .find(|p| p.id == prediction)
        .context("Prediction not in saved publication")?;
    let ids: BTreeSet<_> = p
        .candidates
        .iter()
        .flat_map(|c| c.support.iter().chain(&c.opposition))
        .collect();
    let evidence: Vec<_> = ids
        .into_iter()
        .filter_map(|id| saved.dossier.evidence.get(id))
        .collect();
    let sources: BTreeSet<_> = evidence
        .iter()
        .flat_map(|r| r.root_sources.iter())
        .collect();
    let refs: Vec<_> = sources
        .into_iter()
        .filter_map(|id| saved.dossier.sources.get(id))
        .collect();
    Ok(
        json!({"schema_version":SCHEMA_VERSION,"publication_id":publication,"prediction_id":prediction,"basis_hash":saved.manifest.basis_hash,"prediction":p,"evidence":evidence,"sources":refs,"current_overlay":{"excluded_sources":crate::evidence::excluded(store)?}}),
    )
}
pub fn source_evidence(store: &Store, publication: &str, sources: &[String]) -> Result<Value> {
    ensure!(
        !sources.is_empty() && sources.len() <= 256,
        "Choose between one and 256 saved sources"
    );
    let saved = load(store, Some(publication))?;
    let ids: BTreeSet<_> = sources.iter().collect();
    ensure!(
        ids.iter().all(|id| saved.dossier.sources.contains_key(*id)),
        "Source not in saved publication"
    );
    let evidence: Vec<_> = saved
        .dossier
        .evidence
        .values()
        .filter(|row| row.root_sources.iter().any(|id| ids.contains(id)))
        .collect();
    let refs: Vec<_> = ids
        .iter()
        .filter_map(|id| saved.dossier.sources.get(*id))
        .collect();
    Ok(
        json!({"schema_version":SCHEMA_VERSION,"publication_id":publication,"prediction_id":"","basis_hash":saved.manifest.basis_hash,"evidence":evidence,"sources":refs,"current_overlay":{"excluded_sources":crate::evidence::excluded(store)?}}),
    )
}
pub fn extract_source(
    store: &Store,
    publication: &str,
    source: &str,
    output: &Path,
) -> Result<Value> {
    let saved = load(store, Some(publication))?;
    let asset = saved
        .dossier
        .sources
        .get(source)
        .context("Source not in saved publication")?;
    let file = crate::inventory::extract_saved(store, asset).context("unavailable_source")?;
    let bytes = std::fs::read(file.path())?;
    let expected = source
        .strip_prefix('A')
        .context("Invalid source identity")?;
    ensure!(digest(&bytes) == expected, "hash_mismatch: source");
    artifacts::stage(output, &bytes)?;
    Ok(
        json!({"schema_version":SCHEMA_VERSION,"publication_id":publication,"source_id":source,"sha256":expected,"path":output}),
    )
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use crate::model::{FORMAT, Inventory, Metadata};
    use std::io::Write;

    /// Run once before a lifetime-only change with ATLAS_LIFETIME_RECORD=1,
    /// then against the same authored store without that flag. No private data
    /// or inference is involved; existing baseline files are never replaced.
    #[test]
    #[ignore = "explicit before/after authored-fixture byte compatibility check"]
    fn authored_publication_lifetime_byte_parity() {
        let root = std::path::PathBuf::from(
            std::env::var_os("ATLAS_LIFETIME_FIXTURE").expect("set ATLAS_LIFETIME_FIXTURE"),
        );
        std::fs::create_dir_all(&root).unwrap();
        let store = Store::open(&root.join("run")).unwrap();
        if store.get("inventory").unwrap().is_none() {
            let assets = (0..24)
                .map(|n| {
                    let mut metadata = Metadata::default();
                    metadata.add("authored", "caption", format!("Fictional source {n}"));
                    metadata.add(
                        "authored",
                        "numeric-and-nested",
                        json!({"cycle":5.904_683_541_031_949e-251,
                            "tail":-8.084_917_856_989_876e-44,"signed_zero":-0.0,
                            "rows":(0..128).map(|i|json!({"index":i,"text":"Authored metadata; not a private source","values":[1,1.0,0.1]})).collect::<Vec<_>>()}),
                    );
                    Asset {
                        id: format!("fictional-source-{n:02}"),
                        kind: "still".into(),
                        copies: vec![],
                        metadata,
                        capture_day: Some(format!("2024-01-{:02}", n + 1)),
                        capture_utc: Some(format!("2024-01-{:02}T12:00:00Z", n + 1)),
                        date_conflict: false,
                        gps: Some([19.0 + f64::from(n % 3) * 0.01, 72.8]),
                        gps_conflict: false,
                        origin: "camera".into(),
                    }
                })
                .collect();
            let inventory = Inventory {
                format: FORMAT.into(),
                run_id: store.run_id.clone(),
                snapshot: "authored-lifetime-fixture".into(),
                complete: true,
                coverage: Default::default(),
                assets,
                issues: vec![],
            };
            store
                .write(|tx| {
                    tx.execute(
                        "INSERT INTO snapshots(id,body) VALUES(?,?)",
                        rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?],
                    )?;
                    tx.set("inventory", &inventory.snapshot)?;
                    jobs::freeze(tx, policy::EffortPolicy::freeze(0, BTreeSet::new()))?;
                    Ok(())
                })
                .unwrap();
        }
        // Stabilize the initial map/publication checkpoint before comparing.
        let first = export(&store).unwrap();
        assert_eq!(export(&store).unwrap(), first);
        let (index, dossier) = derive(&store).unwrap();
        let saved = load(&store, None).unwrap();
        let mut query = store
            .db
            .prepare("SELECT id,kind,revision,body FROM derived_plans ORDER BY id")
            .unwrap();
        let records: Vec<(String, String, String, String)> = query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        let artifacts = [
            ("index.json", serde_json::to_vec(&index).unwrap()),
            (
                "derived-snapshot.json",
                serde_json::to_vec(&dossier).unwrap(),
            ),
            ("publication.json", serde_json::to_vec(&saved).unwrap()),
            ("manifest.json", serde_json::to_vec(&first).unwrap()),
            ("records.json", serde_json::to_vec(&records).unwrap()),
            (
                "snapshot-artifact.json",
                std::fs::read(store.root.join(&saved.manifest.snapshot_file)).unwrap(),
            ),
            (
                "reader-artifact.md",
                std::fs::read(store.root.join(&saved.manifest.reader_file)).unwrap(),
            ),
        ];
        let record = std::env::var("ATLAS_LIFETIME_RECORD").as_deref() == Ok("1");
        for (name, bytes) in artifacts {
            let path = root.join(name);
            if record {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .unwrap()
                    .write_all(&bytes)
                    .unwrap();
            } else {
                assert_eq!(std::fs::read(path).unwrap(), bytes, "changed {name}");
            }
        }
    }
}
