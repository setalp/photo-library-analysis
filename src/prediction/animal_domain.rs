//! Animal observations remain useful before recurring-identity acceptance.
use super::{index::EvidenceIndex, *};
use crate::{
    animals::{
        self, Detection, SceneStatus, SpeciesCandidate,
        household::{self, ObservedContext},
        identity::{self, Appearance, Membership},
    },
    store::Store,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "animal-dossier-4";
/// Library-pattern pet guesses. A separate policy keeps `refresh_wording`,
/// which words photo-model associations, from rewording them.
pub const PET_GUESS: &str = "animal-pet-guess-1";
/// A sighting this close to the owner's home of that period is "at home".
const HOME_RADIUS_KM: f64 = 0.5;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityState {
    DetectionOnly,
    Experimental,
    Accepted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Occurrence {
    pub observation_id: String,
    pub source_id: String,
    pub scene_status: SceneStatus,
    pub bbox: [f64; 4],
    pub thumbnail: String,
    pub detector_generation: String,
    pub scene_evidence_ids: BTreeSet<String>,
    /// A display-only identity link supplied by the participant. It does not
    /// extend the analytical membership or make this scene physical.
    #[serde(default, skip_serializing_if = "is_false")]
    pub participant_link: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_available: Option<bool>,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalCard {
    pub subject: SubjectRef,
    pub display_label: String,
    pub species_candidates: Vec<SpeciesCandidate>,
    pub identity_state: IdentityState,
    pub empirical_validation: DomainCoverage,
    pub occurrences: Vec<Occurrence>,
    pub first_day: Option<String>,
    pub last_day: Option<String>,
    pub uncertain_associations: Vec<identity::Association>,
    pub predecessor_revisions: BTreeSet<String>,
    pub associated_people: BTreeSet<String>,
    pub associated_places: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalProjection {
    pub cards: Vec<AnimalCard>,
    pub predictions: Vec<Prediction>,
    pub providers: BTreeMap<String, ProviderState>,
}

/// Derive a view of a saved model membership without renaming the animal or
/// rewriting the saved model result. The new revision identifies its exact
/// surviving observations, so older evidence and findings stay pinned.
pub(crate) fn restrict_membership(
    membership: &Membership,
    available: &BTreeSet<&str>,
) -> Result<Membership> {
    identity::validate_revision(membership)?;
    let mut restricted = membership.clone();
    for group in &mut restricted.groups {
        let count = group.members.len();
        group.members.retain(|id| available.contains(id.as_str()));
        if !group.members.is_empty() && group.members.len() != count {
            group.predecessors.insert(group.membership_revision.clone());
            group.membership_revision = crate::model::digest(&serde_json::to_vec(&(
                &group.generation,
                &group.id,
                &group.members,
            ))?);
        }
    }
    restricted.groups.retain(|group| !group.members.is_empty());
    restricted.uncertain.retain(|possible| {
        available.contains(possible.left.as_str()) && available.contains(possible.right.as_str())
    });
    Ok(restricted)
}

pub(super) fn physical_members(
    model: &Membership,
    appearances: &[Appearance],
    detections: &BTreeMap<String, Detection>,
    physical: impl Fn(&Appearance, &Detection) -> bool,
) -> BTreeSet<String> {
    appearances
        .iter()
        .filter(|a| {
            a.generation == model.generation
                && detections
                    .get(&a.observation_id)
                    .is_some_and(|d| d.source_id == a.source_id && physical(a, d))
        })
        .map(|a| a.observation_id.clone())
        .collect()
}

/// Caller supplies typed scene evidence in the canonical index before this hook.
pub fn augment(store: &Store, index: &mut EvidenceIndex) -> Result<AnimalProjection> {
    let detections = animals::detections(store)?;
    let available: BTreeMap<_, _> = detections
        .iter()
        .filter(|d| index.sources.contains_key(&d.source_id))
        .map(|d| (d.id.clone(), d.clone()))
        .collect();
    let mut appearances: Vec<Appearance> = store
        .get_json("animal_appearances_current")?
        .unwrap_or_default();
    let mut contexts: Vec<ObservedContext> = store
        .get_json("animal_observed_contexts")?
        .unwrap_or_default();
    let observed = animals::scene::augment(store, index)?;
    contexts.extend(observed.contexts);
    let scenes: BTreeMap<_, _> = observed
        .inputs
        .into_iter()
        .map(|i| (i.observation_id, i.scene))
        .collect();
    for appearance in &mut appearances {
        if let Some(scene) = scenes.get(&appearance.observation_id) {
            appearance.scene = scene.clone();
        }
    }
    let resolved = animals::feedback::resolution::resolve(store, &available, |m| {
        Ok(physical_members(m, &appearances, &available, |a, d| {
            scene(index, a, &d.generation) == SceneStatus::Physical
                && !a.scene.mirror_or_uncertain_reflection
        }))
    })?;
    let membership = resolved.membership;
    let names = resolved.labels;
    let mut result = project_with_scenes(
        &detections,
        membership.as_ref(),
        &appearances,
        &contexts,
        &names,
        &scenes,
        index,
    )?;
    let observation_labels = resolved.explicit;
    for card in &mut result.cards {
        if card.identity_state == IdentityState::DetectionOnly
            && let Some(label) = card
                .occurrences
                .first()
                .and_then(|o| observation_labels.get(&o.observation_id))
        {
            card.display_label = label.clone();
        }
        let members = card
            .occurrences
            .iter()
            .map(|o| o.observation_id.clone())
            .collect();
        let assertions = animals::feedback::assertions(store, &members)?;
        if let Some(entity) = index.entities.get_mut(&card.subject.id) {
            entity.display_label = card.display_label.clone();
            entity
                .source_subject_links
                .extend(assertions.into_iter().map(|id| Dependency {
                    revision: id.clone(),
                    id,
                    kind: DependencyKind::UserCorrection,
                }));
            entity.entity_revision = fingerprint(&(&entity.subject, &entity.source_subject_links))?;
        }
    }
    fold_displays(resolved.display, &mut result, index)?;
    let named: BTreeSet<String> = observation_labels.into_keys().collect();
    let guesses = possible_pets(index, &result.cards, &named)?;
    result.predictions.extend(guesses);
    if store.get("candidates")?.is_some() {
        let coverage = animals::coverage(store)?;
        let complete = coverage["required"].as_u64() == coverage["successful"].as_u64();
        let state = if complete {
            ProviderState::Available {
                version: animals::SCHEMA.into(),
            }
        } else {
            ProviderState::Partial {
                version: animals::SCHEMA.into(),
                reason: format!(
                    "Source coverage: {} successful, {} unavailable, {} failed, {} unprocessed",
                    coverage["successful"],
                    coverage["unavailable"],
                    coverage["failed"],
                    coverage["unprocessed"]
                ),
            }
        };
        result
            .providers
            .insert("animal_detection".into(), state.clone());
        index.providers.insert("animal_detection".into(), state);
    }
    index.revision = index.analytical_revision()?;
    Ok(result)
}

/// Fold explicit participant identity links for display, after analytical
/// associations have been computed. Native observation entities/evidence stay
/// addressable through Entity dependencies; added sightings do not enter the
/// model membership, scene proofs, or household support.
pub fn apply_display_feedback(
    store: &Store,
    projection: &mut AnimalProjection,
    index: &mut EvidenceIndex,
) -> Result<()> {
    fold_displays(
        animals::feedback::resolution::displays(store)?,
        projection,
        index,
    )
}
fn fold_displays(
    displays: Vec<animals::feedback::DisplayIdentity>,
    projection: &mut AnimalProjection,
    index: &mut EvidenceIndex,
) -> Result<()> {
    for edited in displays {
        let model_cards: Vec<_> = projection
            .cards
            .iter()
            .filter(|card| {
                card.identity_state != IdentityState::DetectionOnly
                    && card
                        .occurrences
                        .iter()
                        .any(|o| edited.members.contains(&o.observation_id))
            })
            .collect();
        let generation = edited
            .generation
            .as_deref()
            .or_else(|| model_cards.first().map(|c| c.subject.generation.as_str()))
            .unwrap_or("participant-animal-display-1");
        let id = animals::feedback::resolution::display_id(generation, &edited.id)?;
        // A physical cannot-link or a changed model generation can prevent the
        // feedback bridge. Presentation must not bypass that decision.
        if model_cards
            .iter()
            .any(|card| card.subject.id != id || card.subject.generation != generation)
        {
            continue;
        }
        let extras: Vec<_> = projection
            .cards
            .iter()
            .filter(|card| {
                card.subject.id != id
                    && card.identity_state == IdentityState::DetectionOnly
                    && !card.occurrences.is_empty()
                    && card
                        .occurrences
                        .iter()
                        .all(|o| edited.members.contains(&o.observation_id))
            })
            .cloned()
            .collect();
        if extras.is_empty() {
            continue;
        }
        let existing = projection.cards.iter().find(|card| card.subject.id == id);
        let mut target = if let Some(card) = existing {
            card.clone()
        } else {
            let mut card = extras[0].clone();
            card.subject = SubjectRef {
                kind: SubjectKind::Animal,
                id: id.clone(),
                generation: generation.into(),
                membership_revision: None,
            };
            card.occurrences.clear();
            card.associated_people.clear();
            card.associated_places.clear();
            if let Some(label) = &edited.label {
                card.display_label = label.clone();
            }
            card
        };
        let mut entity = if let Some(entity) = index.entities.get(&id) {
            entity.clone()
        } else {
            let mut entity = index.entities[&extras[0].subject.id].clone();
            entity.subject = target.subject.clone();
            entity.source_subject_links.clear();
            entity
        };
        let extra_ids: BTreeSet<_> = extras.iter().map(|c| c.subject.id.clone()).collect();
        for mut extra in extras {
            let observed = &index.entities[&extra.subject.id];
            entity.source_subject_links.insert(Dependency {
                id: observed.subject.id.clone(),
                revision: observed.entity_revision.clone(),
                kind: DependencyKind::Entity,
            });
            for occurrence in &mut extra.occurrences {
                occurrence.participant_link = true;
            }
            target.occurrences.extend(extra.occurrences);
        }
        target
            .occurrences
            .sort_by(|a, b| a.observation_id.cmp(&b.observation_id));
        let days: BTreeSet<_> = target
            .occurrences
            .iter()
            .filter_map(|o| {
                index
                    .sources
                    .get(&o.source_id)
                    .filter(|a| !a.date_conflict)
                    .and_then(|a| a.capture_day.clone())
            })
            .collect();
        target.first_day = days.first().cloned();
        target.last_day = days.last().cloned();
        entity.display_label = target.display_label.clone();
        entity.distinct_days = days.len();
        entity.source_subject_links.insert(Dependency {
            id: edited.assertion.clone(),
            revision: edited.assertion,
            kind: DependencyKind::UserCorrection,
        });
        entity.entity_revision = fingerprint(&(&entity.subject, &entity.source_subject_links))?;
        index.entities.insert(id.clone(), entity);
        projection
            .cards
            .retain(|card| card.subject.id != id && !extra_ids.contains(&card.subject.id));
        projection.cards.push(target);
    }
    projection.cards.sort_by(|a, b| {
        b.occurrences
            .len()
            .cmp(&a.occurrences.len())
            .then(a.subject.id.cmp(&b.subject.id))
    });
    index.revision = index.analytical_revision()?;
    Ok(())
}

fn observed_proof(index: &EvidenceIndex, ids: &BTreeSet<String>, source: &str) -> bool {
    fn observed_closure(
        index: &EvidenceIndex,
        id: &str,
        source_leaf: bool,
        active: &mut BTreeSet<String>,
        done: &mut BTreeSet<(String, bool)>,
    ) -> bool {
        if done.contains(&(id.into(), source_leaf)) {
            return true;
        }
        if active.len() >= 64 || !active.insert(id.into()) {
            return false;
        }
        let dependencies: BTreeSet<_> = if let Some(evidence) = index.evidence.get(id) {
            if evidence.binding != BindingReliability::SourceBound
                || !evidence
                    .root_sources
                    .iter()
                    .all(|s| index.sources.contains_key(s))
            {
                return false;
            }
            evidence.dependencies.clone()
        } else if let Some(entity) = index.entities.get(id) {
            entity
                .source_subject_links
                .iter()
                .chain(entity.aliases.iter().flat_map(|a| &a.dependencies))
                .cloned()
                .collect()
        } else if source_leaf && index.sources.contains_key(id) {
            // Geographic observations depend directly on immutable source
            // assets. Only an Observed edge can terminate at a real source.
            BTreeSet::new()
        } else {
            return false;
        };
        for dependency in dependencies {
            match dependency.kind {
                DependencyKind::Predicted => return false,
                DependencyKind::Observed | DependencyKind::Alias | DependencyKind::Entity => {
                    if !observed_closure(
                        index,
                        &dependency.id,
                        dependency.kind == DependencyKind::Observed
                            && index
                                .evidence
                                .get(id)
                                .is_some_and(|e| e.root_sources.contains(&dependency.id)),
                        active,
                        done,
                    ) {
                        return false;
                    }
                }
                DependencyKind::Membership
                | DependencyKind::Policy
                | DependencyKind::UserCorrection => {}
            }
        }
        active.remove(id);
        done.insert((id.into(), source_leaf));
        true
    }
    !ids.is_empty()
        && ids.iter().all(|id| {
            index.evidence.get(id).is_some_and(|e| {
                e.root_sources.contains(source)
                    && e.root_sources.iter().all(|s| index.sources.contains_key(s))
                    && e.binding == BindingReliability::SourceBound
                    && observed_closure(
                        index,
                        id,
                        false,
                        &mut BTreeSet::new(),
                        &mut BTreeSet::new(),
                    )
            })
        })
}

fn scene(index: &EvidenceIndex, a: &Appearance, detector_generation: &str) -> SceneStatus {
    scene_evidence(
        index,
        &a.observation_id,
        &a.source_id,
        &a.scene,
        detector_generation,
    )
}
fn scene_evidence(
    index: &EvidenceIndex,
    observation: &str,
    source: &str,
    scene: &identity::SceneEvidence,
    detector_generation: &str,
) -> SceneStatus {
    let expected = match scene.status {
        SceneStatus::Physical => "physical",
        SceneStatus::Depicted => "depicted",
        SceneStatus::Toy => "toy",
        SceneStatus::Unknown => return SceneStatus::Unknown,
    };
    if observed_proof(index,&scene.evidence_ids,source)
        && scene.evidence_ids.iter().any(|id|matches!(&index.evidence[id].feature,EvidenceFeature::LiteralField{field,normalized,subject,..} if field=="animal_scene_status" && normalized.as_deref()==Some(expected) && subject.kind==SubjectKind::Animal && subject.id==observation && subject.generation==detector_generation))
    { scene.status.clone() } else {SceneStatus::Unknown}
}

/// Asset CLI and automatic runners validate physical labels against the same
/// observed proof graph used by publication, before persisting memberships.
pub fn validate_scene_provenance(
    index: &EvidenceIndex,
    appearances: &mut [Appearance],
    detections: &[Detection],
) {
    let generations: BTreeMap<_, _> = detections.iter().map(|d| (&d.id, &d.generation)).collect();
    for appearance in appearances {
        appearance.scene.status = generations
            .get(&appearance.observation_id)
            .map(|generation| scene(index, appearance, generation))
            .unwrap_or(SceneStatus::Unknown);
        appearance.day = index
            .sources
            .get(&appearance.source_id)
            .filter(|s| !s.date_conflict)
            .and_then(|s| s.capture_day.clone());
    }
}

fn canonical_context(index: &EvidenceIndex, context: &ObservedContext) -> Option<ObservedContext> {
    let source = index.sources.get(&context.source_id)?;
    if source.date_conflict
        || source.capture_day.as_deref() != Some(&context.day)
        || !observed_proof(index, &context.evidence_ids, &context.source_id)
    {
        return None;
    }
    let proofs: Vec<_> = context
        .evidence_ids
        .iter()
        .filter_map(|id| index.evidence.get(id))
        .collect();
    if !proofs.iter().any(|e|matches!(&e.feature,EvidenceFeature::Context{feature:ContextFeature::AnimalInteraction,subjects,polarity:Polarity::Positive} if subjects.iter().any(|s|s.kind==SubjectKind::Animal && s.id==context.observation_id) && context.person_ids.iter().all(|id|subjects.iter().any(|s|s.kind==SubjectKind::Person && &s.id==id)) && context.place_id.as_ref().is_none_or(|id|subjects.iter().any(|s|s.kind==SubjectKind::Place && &s.id==id)))) {return None;}
    let mut result = context.clone();
    result.copy_units = proofs
        .iter()
        .flat_map(|e| e.copy_units.iter().cloned())
        .collect();
    result.episode_units = proofs
        .iter()
        .flat_map(|e| e.episode_units.iter().cloned())
        .collect();
    result.root_source_ids = proofs
        .iter()
        .flat_map(|e| e.root_sources.iter().cloned())
        .collect();
    if result.copy_units.is_empty() || !result.episode_units.contains(&context.episode_id) {
        return None;
    }
    Some(result)
}

pub fn project(
    detections: &[Detection],
    membership: Option<&Membership>,
    appearances: &[Appearance],
    contexts: &[ObservedContext],
    names: &BTreeMap<String, String>,
    index: &mut EvidenceIndex,
) -> Result<AnimalProjection> {
    project_with_scenes(
        detections,
        membership,
        appearances,
        contexts,
        names,
        &BTreeMap::new(),
        index,
    )
}
fn project_with_scenes(
    detections: &[Detection],
    membership: Option<&Membership>,
    appearances: &[Appearance],
    contexts: &[ObservedContext],
    names: &BTreeMap<String, String>,
    observed_scenes: &BTreeMap<String, identity::SceneEvidence>,
    index: &mut EvidenceIndex,
) -> Result<AnimalProjection> {
    ensure!(
        appearances
            .iter()
            .map(|a| &a.observation_id)
            .collect::<BTreeSet<_>>()
            .len()
            == appearances.len(),
        "Duplicate animal scene inputs"
    );
    let detected: BTreeMap<_, _> = detections
        .iter()
        .filter(|d| index.sources.contains_key(&d.source_id))
        .map(|d| (d.id.clone(), d))
        .collect();
    let mut scenes: BTreeMap<_, _> = appearances
        .iter()
        .filter(|a| {
            detected
                .get(&a.observation_id)
                .is_some_and(|d| d.source_id == a.source_id)
        })
        .map(|a| {
            (
                a.observation_id.clone(),
                scene(index, a, &detected[&a.observation_id].generation),
            )
        })
        .collect();
    for (id, observed) in observed_scenes {
        if let Some(detection) = detected.get(id) {
            scenes.insert(
                id.clone(),
                scene_evidence(
                    index,
                    id,
                    &detection.source_id,
                    observed,
                    &detection.generation,
                ),
            );
        }
    }
    let membership = membership
        .map(|membership| {
            let supported = appearances
                .iter()
                .filter(|a| {
                    a.generation == membership.generation
                        && detected
                            .get(&a.observation_id)
                            .is_some_and(|d| d.source_id == a.source_id)
                        && !observed_scenes
                            .get(&a.observation_id)
                            .unwrap_or(&a.scene)
                            .mirror_or_uncertain_reflection
                        && scenes.get(&a.observation_id) == Some(&SceneStatus::Physical)
                })
                .map(|a| a.observation_id.as_str())
                .collect();
            restrict_membership(membership, &supported)
        })
        .transpose()?;
    let membership = membership.as_ref();
    let mut projection = AnimalProjection {
        cards: Vec::new(),
        predictions: Vec::new(),
        providers: BTreeMap::new(),
    };
    let mut covered = BTreeSet::new();
    if let Some(membership) = membership {
        for group in &membership.groups {
            let state = if membership.production_ready && membership.policy.production_ready() {
                IdentityState::Accepted
            } else {
                IdentityState::Experimental
            };
            let rows: Vec<_> = group.members.iter().map(|id| detected[id]).collect();
            let subject = SubjectRef {
                kind: SubjectKind::Animal,
                id: group.id.clone(),
                generation: group.generation.clone(),
                membership_revision: Some(group.membership_revision.clone()),
            };
            let mut card = card(subject, state, &rows, &scenes, index);
            if let Some(name) = names.get(&group.id).filter(|s| !s.is_empty()) {
                card.display_label = name.clone();
            }
            card.uncertain_associations = membership
                .uncertain
                .iter()
                .filter(|a| group.members.contains(&a.left) || group.members.contains(&a.right))
                .cloned()
                .collect();
            card.predecessor_revisions = group.predecessors.clone();
            covered.extend(group.members.iter().cloned());
            projection.cards.push(card);
        }
    }
    for (id, detection) in &detected {
        if covered.contains(id) {
            continue;
        }
        projection.cards.push(card(
            SubjectRef {
                kind: SubjectKind::Animal,
                id: id.clone(),
                generation: detection.generation.clone(),
                membership_revision: None,
            },
            IdentityState::DetectionOnly,
            &[detection],
            &scenes,
            index,
        ));
    }
    for card in &mut projection.cards {
        for occurrence in &mut card.occurrences {
            occurrence.embedding_available = Some(appearances.iter().any(|a| {
                a.observation_id == occurrence.observation_id
                    && membership.is_none_or(|m| a.generation == m.generation)
            }));
            if occurrence.scene_status != SceneStatus::Unknown
                && let Some(proof) = observed_scenes.get(&occurrence.observation_id).or_else(|| {
                    appearances
                        .iter()
                        .find(|a| a.observation_id == occurrence.observation_id)
                        .map(|a| &a.scene)
                })
            {
                occurrence.scene_evidence_ids = proof.evidence_ids.clone();
            }
        }
        insert_card(index, card)?;
    }
    if let Some(membership) = membership {
        let verified: Vec<_> = appearances
            .iter()
            .filter(|a| scenes.get(&a.observation_id) == Some(&SceneStatus::Physical))
            .cloned()
            .collect();
        let contexts: Vec<_> = contexts
            .iter()
            .filter_map(|c| canonical_context(index, c))
            .collect();
        for association in household::associations(membership, &verified, &contexts)? {
            let Some(card) = projection
                .cards
                .iter_mut()
                .find(|c| c.subject.id == association.animal_id)
            else {
                continue;
            };
            let other = association
                .person_id
                .as_ref()
                .or(association.place_id.as_ref())
                .and_then(|id| index.entities.get(id))
                .map(|e| e.subject.clone());
            let Some(other) = other else {
                continue;
            };
            if !scope::allows_subjects(index, "animals", &[card.subject.clone(), other.clone()]) {
                continue;
            }
            if other.kind == SubjectKind::Person {
                card.associated_people.insert(other.id.clone());
            }
            if let Some(place) = &association.place_id {
                card.associated_places.insert(place.clone());
            }
            projection.predictions.push(association_prediction(
                index,
                &card.subject,
                &other,
                &association,
                card.identity_state == IdentityState::Accepted,
            )?);
        }
    }
    projection.cards.sort_by(|a, b| {
        b.occurrences
            .len()
            .cmp(&a.occurrences.len())
            .then(a.subject.id.cmp(&b.subject.id))
    });
    projection.providers.insert(
        "animal_detection".into(),
        ProviderState::Partial {
            version: animals::SCHEMA.into(),
            reason:
                "Detection observations projected; complete source coverage is reported separately"
                    .into(),
        },
    );
    projection.providers.insert(
        "animal_identity".into(),
        match membership {
            Some(m) if m.production_ready && m.policy.production_ready() => {
                ProviderState::Available {
                    version: m.generation.clone(),
                }
            }
            Some(m) => ProviderState::Partial {
                version: m.generation.clone(),
                reason:
                    "Embedding and grouping available; recurring-identity quality is uncalibrated"
                        .into(),
            },
            None => ProviderState::Unavailable {
                reason: "No recurring-animal embedding generation configured for this run".into(),
            },
        },
    );
    projection.providers.insert(
        "animal_identity_evaluation".into(),
        match membership {
            Some(m) if m.production_ready && m.policy.production_ready() => {
                ProviderState::Available {
                    version: m.policy_fingerprint.clone(),
                }
            }
            _ => ProviderState::Unavailable {
                reason: "Independent household-held-out identity acceptance has not passed".into(),
            },
        },
    );
    index.providers.extend(projection.providers.clone());
    index.revision = index.analytical_revision()?;
    Ok(projection)
}

fn card(
    subject: SubjectRef,
    state: IdentityState,
    rows: &[&Detection],
    scenes: &BTreeMap<String, SceneStatus>,
    index: &EvidenceIndex,
) -> AnimalCard {
    let days: BTreeSet<_> = rows
        .iter()
        .filter_map(|d| {
            index
                .sources
                .get(&d.source_id)
                .filter(|a| !a.date_conflict)
                .and_then(|a| a.capture_day.clone())
        })
        .collect();
    let mut species = BTreeMap::new();
    for row in rows {
        for candidate in &row.species_candidates {
            let score = species.entry(candidate.species.clone()).or_insert(0f64);
            *score = score.max(candidate.score);
        }
    }
    let species_candidates: Vec<_> = species
        .into_iter()
        .map(|(species, score)| SpeciesCandidate { species, score })
        .collect();
    let noun = match species_candidates.as_slice() {
        [c] => match c.species {
            animals::Species::Cat => "Cat",
            animals::Species::Dog => "Dog",
        },
        _ => "Animal",
    };
    AnimalCard {
        subject,
        display_label: if state == IdentityState::Experimental && days.len() >= 2 && relationships::diverse_examples(&index.evidence,&rows.iter().map(|r|r.source_id.clone()).collect(),2).len() >= 2 {
            format!("Possible recurring {}", noun.to_lowercase())
        } else {
            noun.into()
        },
        species_candidates,
        empirical_validation: DomainCoverage {
            state: if state == IdentityState::Accepted {
                CoverageState::Assessed
            } else {
                CoverageState::Unavailable
            },
            reason: if state == IdentityState::Accepted {
                "Calibrated identity generation"
            } else {
                "Identity accuracy has not been benchmarked; matches and household suggestions remain provisional"
            }
            .into(),
            examined_sources: rows.len(),
        },
        identity_state: state,
        occurrences: rows
            .iter()
            .map(|d| Occurrence {
                observation_id: d.id.clone(),
                source_id: d.source_id.clone(),
                scene_status: scenes.get(&d.id).cloned().unwrap_or(SceneStatus::Unknown),
                bbox: d.box_normalized,
                thumbnail: d.thumbnail.clone(),
                detector_generation: d.generation.clone(),
                scene_evidence_ids: BTreeSet::new(),
                participant_link: false,
                embedding_available: None,
            })
            .collect(),
        first_day: days.first().cloned(),
        last_day: days.last().cloned(),
        uncertain_associations: Vec::new(),
        predecessor_revisions: BTreeSet::new(),
        associated_people: BTreeSet::new(),
        associated_places: BTreeSet::new(),
    }
}

fn insert_card(index: &mut EvidenceIndex, card: &AnimalCard) -> Result<()> {
    let binding = if card.identity_state == IdentityState::Experimental {
        BindingReliability::ProposedMultisignal
    } else {
        BindingReliability::SourceBound
    };
    let mut dependencies = BTreeSet::new();
    for occurrence in &card.occurrences {
        let asset = &index.sources[&occurrence.source_id];
        let date = super::index::capture_date(asset);
        let copies: BTreeSet<_> = index
            .evidence
            .values()
            .filter(|e| e.root_sources.contains(&occurrence.source_id))
            .flat_map(|e| e.copy_units.iter().cloned())
            .collect();
        let episodes: BTreeSet<_> = index
            .evidence
            .values()
            .filter(|e| e.root_sources.contains(&occurrence.source_id))
            .flat_map(|e| e.episode_units.iter().cloned())
            .collect();
        let fields = [
            (
                "animal_species",
                card.species_candidates
                    .iter()
                    .map(|s| match s.species {
                        animals::Species::Cat => "cat",
                        animals::Species::Dog => "dog",
                    })
                    .collect::<Vec<_>>()
                    .join(" / "),
            ),
            (
                "animal_scene_status",
                match occurrence.scene_status {
                    SceneStatus::Physical => "physical",
                    SceneStatus::Depicted => "depicted",
                    SceneStatus::Toy => "toy",
                    SceneStatus::Unknown => "unknown",
                }
                .into(),
            ),
        ];
        for (field, literal) in fields {
            let mut proof = BTreeSet::from([Dependency {
                // A detection-only entity deliberately retains the observation
                // ID. Its native input is a separate dependency node; using the
                // bare ID here creates entity -> evidence -> entity recursion.
                id: format!("animal-detection:{}", occurrence.observation_id),
                revision: occurrence.detector_generation.clone(),
                kind: DependencyKind::Observed,
            }]);
            if field == "animal_scene_status" {
                proof.extend(occurrence.scene_evidence_ids.iter().map(|id| Dependency {
                    id: id.clone(),
                    revision: id.clone(),
                    kind: DependencyKind::Observed,
                }));
            }
            if let Some(revision) = &card.subject.membership_revision {
                proof.insert(Dependency {
                    id: card.subject.id.clone(),
                    revision: revision.clone(),
                    kind: DependencyKind::Membership,
                });
            }
            let id = index.insert(EvidenceRecord {
                id: String::new(),
                feature: EvidenceFeature::LiteralField {
                    field: field.into(),
                    literal: literal.clone(),
                    normalized: Some(literal),
                    subject: card.subject.clone(),
                    document_role: "animal_observation".into(),
                },
                producer_version: VERSION.into(),
                sources: vec![SourceRegion {
                    source_id: occurrence.source_id.clone(),
                    region_id: Some(occurrence.observation_id.clone()),
                    bbox: Some(occurrence.bbox),
                    utf8_span: None,
                }],
                root_sources: BTreeSet::from([occurrence.source_id.clone()]),
                copy_units: if copies.is_empty() {
                    BTreeSet::from([occurrence.source_id.clone()])
                } else {
                    copies.clone()
                },
                episode_units: if episodes.is_empty() {
                    BTreeSet::from([format!("source-episode-{}", occurrence.source_id)])
                } else {
                    episodes.clone()
                },
                dependencies: proof,
                binding,
                transcription: TranscriptionQuality::NotApplicable,
                observed: Period {
                    start: date.clone(),
                    end: date.clone(),
                },
            })?;
            dependencies.insert(Dependency {
                id: id.clone(),
                revision: id,
                kind: DependencyKind::Observed,
            });
        }
    }
    index.entities.insert(
        card.subject.id.clone(),
        DossierEntity {
            subject: card.subject.clone(),
            entity_revision: fingerprint(&(&card.subject, &dependencies))?,
            display_label: card.display_label.clone(),
            aliases: Vec::new(),
            origin: if card.identity_state == IdentityState::DetectionOnly {
                EntityOrigin::AnimalObservation
            } else {
                EntityOrigin::AnimalCluster
            },
            owner: false,
            source_subject_links: dependencies,
            thumbnail_source: card.occurrences.first().map(|o| o.source_id.clone()),
            distinct_days: card
                .occurrences
                .iter()
                .filter_map(|o| index.sources[&o.source_id].capture_day.as_ref())
                .collect::<BTreeSet<_>>()
                .len(),
            coverage: BTreeMap::from([("animals".into(), card.empirical_validation.clone())]),
        },
    );
    Ok(())
}

fn association_prediction(
    index: &mut EvidenceIndex,
    subject: &SubjectRef,
    other: &SubjectRef,
    association: &household::Association,
    accepted: bool,
) -> Result<Prediction> {
    let binding = if accepted {
        BindingReliability::SourceBound
    } else {
        BindingReliability::ProposedMultisignal
    };
    let mut support = BTreeSet::new();
    for source in &association.root_source_ids {
        let Some(asset) = index.sources.get(source) else {
            continue;
        };
        let date = super::index::capture_date(asset);
        let proofs: Vec<_> = association
            .evidence_ids
            .iter()
            .filter_map(|id| {
                index
                    .evidence
                    .get(id)
                    .filter(|e| e.root_sources.contains(source))
            })
            .collect();
        let episodes: BTreeSet<_> = proofs
            .iter()
            .flat_map(|e| e.episode_units.iter().cloned())
            .collect();
        let copies: BTreeSet<_> = proofs
            .iter()
            .flat_map(|e| e.copy_units.iter().cloned())
            .collect();
        let dependencies = proofs
            .iter()
            .map(|e| Dependency {
                id: e.id.clone(),
                revision: e.id.clone(),
                kind: DependencyKind::Observed,
            })
            .collect();
        let id = index.insert(EvidenceRecord {
            id: String::new(),
            feature: EvidenceFeature::Context {
                feature: ContextFeature::AnimalInteraction,
                subjects: vec![subject.clone(), other.clone()],
                polarity: Polarity::Positive,
            },
            producer_version: VERSION.into(),
            sources: vec![SourceRegion {
                source_id: source.clone(),
                region_id: None,
                bbox: None,
                utf8_span: None,
            }],
            root_sources: BTreeSet::from([source.clone()]),
            copy_units: copies,
            episode_units: if episodes.is_empty() {
                BTreeSet::from([format!("source-episode-{source}")])
            } else {
                episodes
            },
            dependencies,
            binding,
            transcription: TranscriptionQuality::NotApplicable,
            observed: Period {
                start: date.clone(),
                end: date,
            },
        })?;
        support.insert(id);
    }
    let mut candidates = Vec::new();
    for (predicate, status, assessment) in [
        (
            Predicate::AnimalAssociation,
            "recurring_association",
            Assessment::Supported,
        ),
        (
            Predicate::HouseholdAnimal,
            "household_pet",
            Assessment::Plausible,
        ),
        (
            Predicate::AnimalAssociation,
            "neighbor_or_visitor_animal",
            Assessment::Plausible,
        ),
        (
            Predicate::AnimalAssociation,
            "pet_sitting",
            Assessment::Plausible,
        ),
    ] {
        // Repeated visits to a park or other place do not alone nominate pet
        // ownership. Repeated physical interactions with a person may do so.
        if predicate == Predicate::HouseholdAnimal && other.kind != SubjectKind::Person {
            continue;
        }
        let opposition = index
            .evidence
            .values()
            .filter(|row| {
                negative_in_observed_period(index, row, association)
                    && observed_proof(
                        index,
                        &BTreeSet::from([row.id.clone()]),
                        row.root_sources.first().map(String::as_str).unwrap_or(""),
                    )
                    && match &row.feature {
                        EvidenceFeature::Statement {
                            predicate: p,
                            subject: s,
                            object,
                            polarity: Polarity::Negative,
                            ..
                        } => *p == predicate && s == subject && object.as_ref() == Some(other),
                        EvidenceFeature::Context {
                            feature: ContextFeature::AnimalInteraction,
                            subjects,
                            polarity: Polarity::Negative,
                        } => subjects.contains(subject) && subjects.contains(other),
                        _ => false,
                    }
            })
            .map(|row| row.id.clone())
            .collect();
        candidates.push(Candidate{id:format!("animal-candidate-{}",fingerprint(&(subject,other,status))?),predicate,subject:subject.clone(),object:Some(other.clone()),value:CandidateValue::Association{status:status.into()},role_group:"animal_association".into(),compatible_with:BTreeSet::new(),support:support.clone(),opposition,binding,assessment,assessment_method:"rules_fallback".into(),model_preference:None,assessment_reason:if accepted {"Repeated source-supported physical interaction; ownership alternatives remain open"} else {"Provisional appearance match plus repeated source-supported physical interaction; identity and household role remain uncertain"}.into(),evidence_tier:1,net_independent_support:0,leading:false});
    }
    let period = Period {
        start: association.days.first().and_then(|d| {
            index
                .sources
                .values()
                .find(|a| a.capture_day.as_ref() == Some(d))
                .and_then(super::index::capture_date)
        }),
        end: association.days.last().and_then(|d| {
            index
                .sources
                .values()
                .find(|a| a.capture_day.as_ref() == Some(d))
                .and_then(super::index::capture_date)
        }),
    };
    let detail = if other.kind == SubjectKind::Place {
        "A similar-looking physical animal appears at this place across independent days. It may be the same animal; similar animals or repeated visits remain possible. Place presence alone does not establish pet ownership."
    } else if accepted {
        "A physical animal recurs with this person. Household ownership, visits and pet-sitting remain alternatives."
    } else {
        "Similar-looking physical animals recur with this person across independent days. They may be the same animal and a household pet; a similar animal, visits or pet-sitting remain alternatives. Identity accuracy has not been benchmarked."
    };
    let mut result = Prediction {
        id: String::new(),
        revision: String::new(),
        domain: "animals".into(),
        semantic_slot: "physical_animal_association".into(),
        subjects: vec![subject.clone(), other.clone()],
        period: PeriodSegment {
            id: format!(
                "animal-period-{}",
                fingerprint(&(subject, other, &association.root_source_ids))?
            ),
            observed: period,
            effective: Period::default(),
            evidence_ids: support,
            source_ids: association.root_source_ids.clone(),
            predecessors: BTreeSet::new(),
        },
        candidates,
        derivation: Derivation {
            input_hash: fingerprint(&(association, accepted, VERSION))?,
            dependencies: BTreeSet::from([Dependency {
                id: subject.id.clone(),
                revision: subject.membership_revision.clone().unwrap_or_default(),
                kind: DependencyKind::Membership,
            }]),
            policy_version: VERSION.into(),
            model_version: subject.generation.clone(),
            prompt_version: "none".into(),
        },
        wording: String::new(),
        detail: detail.into(),
        source_examples: relationships::diverse_examples(
            &index.evidence,
            &association.root_source_ids,
            3,
        ),
    };
    result.id = result.semantic_id()?;
    super::relationships::rank(&mut result, &index.evidence)?;
    refresh_wording(index, std::slice::from_mut(&mut result))?;
    result.validate(&index.evidence)?;
    Ok(result)
}

fn negative_in_observed_period(
    index: &EvidenceIndex,
    row: &EvidenceRecord,
    association: &household::Association,
) -> bool {
    // Bound known capture observations to this recurrence interval. Undated
    // explicit contradictions remain unresolved opposition, never silent support.
    let days: Vec<_> = row
        .root_sources
        .iter()
        .filter_map(|source| index.sources.get(source))
        .filter(|source| !source.date_conflict)
        .filter_map(|source| source.capture_day.as_ref())
        .collect();
    days.is_empty()
        || days.iter().any(|day| {
            association.days.first().is_none_or(|start| *day >= start)
                && association.days.last().is_none_or(|end| *day <= end)
        })
}

/// Days a pet association must span, across `PET_MIN_OCCASIONS` separate
/// occasions, before "pet" leads over "recurring companion" without a home scene.
pub const PET_MIN_SPAN_DAYS: i64 = 90;
pub const PET_MIN_OCCASIONS: usize = 3;
/// Separate occasions with the animal in a home scene that make it a pet.
pub const PET_MIN_HOME_OCCASIONS: usize = 2;

/// Household evidence beyond two visits: sightings spread over months on
/// several separate occasions, or home scenes on at least two separate
/// occasions. A friend's dog seen on two visits, or once in their living room,
/// stays a recurring companion, not "your pet".
fn household_signal(index: &EvidenceIndex, candidate: &Candidate) -> bool {
    let rows: Vec<_> = candidate
        .support
        .iter()
        .filter_map(|id| index.evidence.get(id))
        .collect();
    let sources: BTreeSet<_> = rows.iter().flat_map(|row| &row.root_sources).collect();
    let days: BTreeSet<_> = sources
        .iter()
        .filter_map(|id| index.sources.get(*id))
        .filter(|asset| !asset.date_conflict)
        .filter_map(|asset| {
            chrono::NaiveDate::parse_from_str(asset.capture_day.as_deref()?, "%Y-%m-%d").ok()
        })
        .collect();
    let occasions: BTreeSet<_> = rows.iter().flat_map(|row| &row.episode_units).collect();
    let spread = match (days.first(), days.last()) {
        (Some(first), Some(last)) => (*last - *first).num_days() >= PET_MIN_SPAN_DAYS,
        _ => false,
    };
    let home_occasions: BTreeSet<_> = index
        .evidence
        .values()
        .filter(|row| {
            matches!(
                &row.feature,
                EvidenceFeature::Context {
                    feature: ContextFeature::DomesticScene,
                    polarity: Polarity::Positive,
                    ..
                }
            ) && row.root_sources.iter().any(|s| sources.contains(s))
        })
        .flat_map(|row| &row.episode_units)
        .collect();
    home_occasions.len() >= PET_MIN_HOME_OCCASIONS
        || (spread && occasions.len() >= PET_MIN_OCCASIONS)
}

/// Reapply domain wording after validated comparison ordinals. A comparison can
/// lower a suggestion, but cannot turn provisional identity into a factual pet.
pub fn refresh_wording(index: &EvidenceIndex, predictions: &mut [Prediction]) -> Result<()> {
    for prediction in predictions.iter_mut().filter(|p| {
        p.derivation.policy_version == VERSION
            && !p
                .derivation
                .dependencies
                .iter()
                .any(|d| d.kind == DependencyKind::UserCorrection)
    }) {
        for candidate in &mut prediction.candidates {
            let direct_negative = candidate
                .opposition
                .iter()
                .filter_map(|id| index.evidence.get(id))
                .any(|row| {
                    matches!(
                        &row.feature,
                        EvidenceFeature::Statement {
                            polarity: Polarity::Negative,
                            ..
                        }
                    )
                });
            let household = household_signal(index, candidate);
            candidate.leading = candidate.net_independent_support > 0
                && !matches!(
                    candidate.assessment,
                    Assessment::Unsupported | Assessment::Contradicted
                )
                && matches!(&candidate.value,CandidateValue::Association{status} if status=="recurring_association" || status=="household_pet" && !direct_negative && household);
        }
        let pet = prediction
            .candidates
            .iter()
            .any(|c| c.leading && c.predicate == Predicate::HouseholdAnimal);
        let recurring = prediction.candidates.iter().find(|c|c.leading && matches!(&c.value,CandidateValue::Association{status} if status=="recurring_association"));
        let other = prediction
            .subjects
            .iter()
            .find(|s| s.kind != SubjectKind::Animal)
            .and_then(|s| index.entities.get(&s.id));
        prediction.wording = if pet {
            if other.is_some_and(|e| e.owner) {
                "Possibly your pet".into()
            } else {
                "Possible household pet".into()
            }
        } else if recurring.is_some() {
            match other {
                Some(e) if e.subject.kind == SubjectKind::Place => {
                    format!("Seen repeatedly at {}", e.display_label)
                }
                _ => "Recurring animal companion".into(),
            }
        } else {
            String::new()
        };
        prediction.revision = prediction.analytical_revision()?;
    }
    Ok(())
}

/// What the owner's library shows about each animal: when, where and with
/// whom it is photographed. Works from detections, reviewed groups and photo
/// metadata alone, so pets photographed on their own (the usual case) and
/// animals never sent to the photo model still get a guess.
pub(crate) fn pet_basis(
    index: &EvidenceIndex,
    card: &AnimalCard,
    bases: &[super::routine::Base],
    units: &crate::evidence_units::EvidenceUnits,
    named: &BTreeSet<String>,
) -> household::PetBasis {
    let owner = index.scope.as_ref().and_then(|s| s.owner.as_ref());
    let empty = BTreeSet::new();
    let owner_photos = owner
        .and_then(|o| index.appearances.get(&o.id))
        .unwrap_or(&empty);
    let mut basis = household::PetBasis {
        named_by_user: card
            .occurrences
            .iter()
            .any(|o| named.contains(&o.observation_id)),
        ..household::PetBasis::default()
    };
    for occurrence in &card.occurrences {
        let Some(asset) = index.sources.get(&occurrence.source_id) else {
            continue;
        };
        if asset.date_conflict {
            continue;
        }
        let Some(day) = asset.capture_day.clone() else {
            continue;
        };
        basis.days.insert(day.clone());
        if owner_photos.contains(&asset.id) {
            basis.owner_days.insert(day.clone());
        }
        for (person, photos) in &index.appearances {
            if owner.is_some_and(|o| &o.id == person) || !photos.contains(&asset.id) {
                continue;
            }
            if index
                .entities
                .get(person)
                .is_some_and(|e| super::scope::eligible(index, &e.subject))
            {
                basis
                    .people_days
                    .entry(person.clone())
                    .or_default()
                    .insert(day.clone());
            }
        }
        let Some(point) = asset.gps.filter(|_| !asset.gps_conflict) else {
            continue;
        };
        // Located and not at the home is away from home, also when it is in
        // the home's town (a friend's house across town); without a known
        // home the photo says nothing either way. Only beyond the local area
        // is it far away (a trip, not a walk in a nearby park).
        let homes = super::routine::homes_on(bases, &day);
        let distance = homes
            .iter()
            .map(|home| crate::geography::distance_km(home.anchor, point))
            .min_by(f64::total_cmp);
        let Some(distance) = distance else {
            continue;
        };
        if distance <= HOME_RADIUS_KM {
            basis.home_days.insert(day);
        } else {
            basis.away_days.insert(day.clone());
            if distance <= super::routine::LOCAL_KM {
                continue;
            }
            basis.far_days.insert(day.clone());
            if let Some(place) = units
                .source_units
                .get(&asset.id)
                .and_then(|u| u.place_id.clone())
            {
                basis.away_place_days.entry(place).or_default().insert(day);
            }
        }
    }
    basis
}

/// "Never at your home" only when most of the pet's days are located;
/// without locations the library cannot tell where it was.
fn other_person_note(label: &str, days: usize, located: bool) -> String {
    if located {
        format!(
            "with {label} on {}, never at your home",
            plural(days, "day")
        )
    } else {
        format!(
            "mostly photographed with {label}, on {}",
            plural(days, "day")
        )
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// Relationship-style "possible pet" rows: a guess with its basis, never a
/// fact. One row per animal; several pets each get their own.
pub fn possible_pets(
    index: &mut EvidenceIndex,
    cards: &[AnimalCard],
    named: &BTreeSet<String>,
) -> Result<Vec<Prediction>> {
    let Some(owner) = index.scope.as_ref().and_then(|s| s.owner.clone()) else {
        return Ok(Vec::new());
    };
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
    let bases = super::routine::bases(&index.sources, &units);
    let mut out = Vec::new();
    for card in cards {
        if !scope::allows_subjects(index, "animals", &[card.subject.clone(), owner.clone()]) {
            continue;
        }
        let basis = pet_basis(index, card, &bases, &units, named);
        let Some(guess) = household::guess_pet(&basis) else {
            continue;
        };
        if let Some(prediction) = pet_prediction(index, card, &owner, &basis, &guess)? {
            out.push(prediction);
        }
    }
    Ok(out)
}

fn pet_prediction(
    index: &mut EvidenceIndex,
    card: &AnimalCard,
    owner: &SubjectRef,
    basis: &household::PetBasis,
    guess: &household::PetGuess,
) -> Result<Option<Prediction>> {
    use household::PetGuess;
    let animal = &card.subject;
    let span = basis.span_days().max(0) as usize;
    // Photo and day counts are added by publication; this states the rest.
    let mut notes = Vec::new();
    if !basis.home_days.is_empty() {
        notes.push(format!(
            "at your home on {}",
            plural(basis.home_days.len(), "day")
        ));
    }
    if !basis.owner_days.is_empty() {
        notes.push(format!(
            "in photos with you on {}",
            plural(basis.owner_days.len(), "day")
        ));
    }
    if basis.named_by_user {
        notes.push("named by you".into());
    }
    let said = |notes: &[String], end: &str| {
        let text = notes.join(", ");
        let mut chars = text.chars();
        match chars.next() {
            Some(first) => format!("{}{}. {end}", first.to_uppercase(), chars.as_str()),
            None => end.to_string(),
        }
    };
    let (other, predicate, status, wording, reason) = match guess {
        PetGuess::Owner { likely } => (
            owner.clone(),
            Predicate::HouseholdAnimal,
            "household_pet",
            if *likely {
                "Probably your pet"
            } else {
                "Possibly your pet"
            }
            .to_string(),
            if basis.home_days.is_empty() && basis.owner_days.is_empty() {
                // Say what the guess rests on: nothing but recurrence, or a
                // place near home, or places and people other than yours.
                let ground = if basis.away_days.is_empty() && basis.people_days.is_empty() {
                    "in your own photos, with no location or people to go by"
                } else if basis.far_days.is_empty() && basis.people_days.is_empty() {
                    "near your home but not at it"
                } else {
                    "but never at your home or with you"
                };
                said(
                    &notes,
                    &format!(
                        "Seen again and again over {} {ground}. Treat this as a rough guess.",
                        plural(span, "day")
                    ),
                )
            } else if *likely {
                said(&notes, "A likely reading from your photos, not confirmed.")
            } else {
                said(&notes, "Treat this as a rough guess.")
            },
        ),
        PetGuess::OtherPerson { person_id } => {
            let Some(person) = index.entities.get(person_id).map(|e| e.subject.clone()) else {
                return Ok(None);
            };
            let label = index.entities[person_id].display_label.clone();
            let with = basis.people_days.get(person_id).map_or(0, BTreeSet::len);
            notes.push(other_person_note(&label, with, basis.mostly_located()));
            (
                person,
                Predicate::AnimalAssociation,
                "other_household_pet",
                format!("Possibly {label}'s pet"),
                said(
                    &notes,
                    "Perhaps their pet rather than yours. Treat this as a rough guess.",
                ),
            )
        }
        PetGuess::RecurringAway { place_id } => {
            let at = basis.away_place_days.get(place_id).map_or(0, BTreeSet::len);
            notes.push(format!(
                "mostly at one place away from your home ({at} days)"
            ));
            (
                owner.clone(),
                Predicate::AnimalAssociation,
                "recurring_away_from_home",
                "Recurring animal away from home".to_string(),
                said(
                    &notes,
                    "Perhaps a relative's or friend's pet you visit. Treat this as a rough guess.",
                ),
            )
        }
    };
    let subjects = if other == *owner {
        vec![animal.clone(), owner.clone()]
    } else {
        vec![animal.clone(), owner.clone(), other.clone()]
    };
    if !scope::allows_subjects(index, "animals", &subjects) {
        return Ok(None);
    }
    // The sightings behind the guess: for another person's pet, the photos
    // with them; otherwise every dated sighting.
    let person_photos = index
        .appearances
        .get(&other.id)
        .cloned()
        .unwrap_or_default();
    let sources: BTreeSet<String> = card
        .occurrences
        .iter()
        .map(|o| o.source_id.clone())
        .filter(|s| {
            index
                .sources
                .get(s)
                .is_some_and(|a| !a.date_conflict && a.capture_day.is_some())
        })
        .filter(|s| other == *owner || person_photos.contains(s))
        .collect();
    let entity_links = index
        .entities
        .get(&animal.id)
        .map(|e| e.source_subject_links.clone())
        .unwrap_or_default();
    let mut support = BTreeSet::new();
    for source in &sources {
        let asset = &index.sources[source];
        let date = super::index::capture_date(asset);
        let proofs: Vec<&EvidenceRecord> = entity_links
            .iter()
            .filter_map(|d| index.evidence.get(&d.id))
            .filter(|e| e.root_sources.contains(source))
            .collect();
        let copies: BTreeSet<_> = proofs
            .iter()
            .flat_map(|e| e.copy_units.iter().cloned())
            .collect();
        let episodes: BTreeSet<_> = proofs
            .iter()
            .flat_map(|e| e.episode_units.iter().cloned())
            .collect();
        let dependencies = proofs
            .iter()
            .map(|e| Dependency {
                id: e.id.clone(),
                revision: e.id.clone(),
                kind: DependencyKind::Observed,
            })
            .collect();
        let id = index.insert(EvidenceRecord {
            id: String::new(),
            feature: EvidenceFeature::Context {
                feature: ContextFeature::AnimalInteraction,
                subjects: vec![animal.clone(), other.clone()],
                polarity: Polarity::Positive,
            },
            producer_version: PET_GUESS.into(),
            sources: vec![SourceRegion {
                source_id: source.clone(),
                region_id: None,
                bbox: None,
                utf8_span: None,
            }],
            root_sources: BTreeSet::from([source.clone()]),
            copy_units: if copies.is_empty() {
                BTreeSet::from([source.clone()])
            } else {
                copies
            },
            episode_units: if episodes.is_empty() {
                BTreeSet::from([format!("source-episode-{source}")])
            } else {
                episodes
            },
            dependencies,
            binding: BindingReliability::ProposedMultisignal,
            transcription: TranscriptionQuality::NotApplicable,
            observed: Period {
                start: date.clone(),
                end: date,
            },
        })?;
        support.insert(id);
    }
    if support.is_empty() {
        return Ok(None);
    }
    let first = sources
        .iter()
        .filter_map(|s| index.sources.get(s))
        .min_by(|a, b| a.capture_day.cmp(&b.capture_day))
        .and_then(super::index::capture_date);
    let last = sources
        .iter()
        .filter_map(|s| index.sources.get(s))
        .max_by(|a, b| a.capture_day.cmp(&b.capture_day))
        .and_then(super::index::capture_date);
    let candidate = Candidate {
        id: format!(
            "animal-candidate-{}",
            fingerprint(&(animal, &other, status, PET_GUESS))?
        ),
        predicate,
        subject: animal.clone(),
        object: Some(other.clone()),
        value: CandidateValue::Association {
            status: status.into(),
        },
        role_group: "animal_association".into(),
        compatible_with: BTreeSet::new(),
        support: support.clone(),
        opposition: BTreeSet::new(),
        binding: BindingReliability::ProposedMultisignal,
        assessment: Assessment::Plausible,
        assessment_method: PET_GUESS.into(),
        model_preference: None,
        assessment_reason: reason.clone(),
        evidence_tier: 1,
        net_independent_support: 0,
        leading: false,
    };
    let mut result = Prediction {
        id: String::new(),
        revision: String::new(),
        domain: "animals".into(),
        semantic_slot: "possible_pet".into(),
        subjects,
        period: PeriodSegment {
            id: format!(
                "animal-pet-period-{}",
                fingerprint(&(animal, &other, &sources))?
            ),
            observed: Period {
                start: first,
                end: last,
            },
            effective: Period::default(),
            evidence_ids: support,
            source_ids: sources.clone(),
            predecessors: BTreeSet::new(),
        },
        candidates: vec![candidate],
        derivation: Derivation {
            input_hash: fingerprint(&(&sources, status, &reason, PET_GUESS))?,
            dependencies: BTreeSet::from([Dependency {
                id: animal.id.clone(),
                revision: animal.membership_revision.clone().unwrap_or_default(),
                kind: DependencyKind::Membership,
            }]),
            policy_version: PET_GUESS.into(),
            model_version: animal.generation.clone(),
            prompt_version: "none".into(),
        },
        wording: wording.clone(),
        detail: reason,
        source_examples: relationships::diverse_examples(&index.evidence, &sources, 3),
    };
    super::relationships::rank(&mut result, &index.evidence)?;
    // A guess from the library's pattern leads on its own; the owner can
    // reject it in review like any other finding.
    for candidate in &mut result.candidates {
        candidate.leading = true;
    }
    result.wording = wording;
    result.id = result.semantic_id()?;
    result.revision = result.analytical_revision()?;
    result.validate(&index.evidence)?;
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_at_your_home_is_said_only_when_most_days_are_located() {
        assert_eq!(
            other_person_note("Sam Morgan", 3, true),
            "with Sam Morgan on 3 days, never at your home"
        );
        let unlocated = other_person_note("Sam Morgan", 3, false);
        assert_eq!(unlocated, "mostly photographed with Sam Morgan, on 3 days");
        assert!(!unlocated.contains("home"));
    }
}
