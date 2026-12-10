//! The participant chooses whose dossier is built and which connections matter.
//! Eligibility is not identity, relationship, residence or pet-ownership evidence.
use super::{
    animal_domain::{AnimalCard, restrict_membership},
    index::EvidenceIndex,
    *,
};
use crate::{scouting, store::Store};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "owner-named-dossier-v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DossierScope {
    pub version: String,
    pub owner: Option<SubjectRef>,
    pub named_subject_ids: BTreeSet<String>,
    pub status: String,
    /// Positive physical scene presence only; document capture GPS is not presence.
    pub owner_source_ids: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub owner_document_source_ids: BTreeSet<String>,
    pub relevant_source_ids: BTreeSet<String>,
}

pub fn subjects(feature: &EvidenceFeature) -> Vec<&SubjectRef> {
    match feature {
        EvidenceFeature::Statement {
            subject, object, ..
        }
        | EvidenceFeature::UserAssertion {
            subject, object, ..
        } => std::iter::once(subject).chain(object.iter()).collect(),
        EvidenceFeature::Context { subjects, .. } => subjects.iter().collect(),
        EvidenceFeature::PersonAppearance {
            subject,
            with_subject,
            ..
        } => std::iter::once(subject)
            .chain(with_subject.iter())
            .collect(),
        EvidenceFeature::LiteralField { subject, .. } => vec![subject],
        EvidenceFeature::Date { subject, .. } => subject.iter().collect(),
        EvidenceFeature::SourceText { .. } => vec![],
    }
}

struct AnimalIdentity {
    subject: SubjectRef,
    members: BTreeSet<String>,
}
#[derive(Default)]
struct NamedAnimals {
    labels: BTreeMap<String, String>,
    observations: BTreeSet<String>,
    sources: BTreeSet<String>,
}

/// Identity and display bridges use their persisted generations and members.
/// This catalog grants eligibility only, never physical presence or ownership.
fn named_animals(store: &Store, index: &EvidenceIndex) -> Result<NamedAnimals> {
    use crate::animals::{detections, feedback, identity};
    let detections: BTreeMap<_, _> = detections(store)?
        .into_iter()
        .filter(|d| index.sources.contains_key(&d.source_id))
        .map(|d| (d.id.clone(), d))
        .collect();
    let mut catalog: BTreeMap<_, _> = detections
        .values()
        .map(|d| {
            (
                d.id.clone(),
                AnimalIdentity {
                    subject: SubjectRef {
                        kind: SubjectKind::Animal,
                        id: d.id.clone(),
                        generation: d.generation.clone(),
                        membership_revision: None,
                    },
                    members: BTreeSet::from([d.id.clone()]),
                },
            )
        })
        .collect();
    let current = identity::current(store)?;
    let base: Option<identity::Membership> = store.get_json(feedback::MODEL_MEMBERSHIP)?;
    let available = detections.keys().map(String::as_str).collect();
    let membership = base
        .as_ref()
        .or(current.as_ref())
        .map(|m| feedback::bridge(store, &restrict_membership(m, &available)?))
        .transpose()?;
    let groups = membership.as_ref().map_or(&[][..], |m| &m.groups);
    let mut labels = feedback::observation_labels(store)?;
    if let Some(membership) = &membership {
        labels.extend(feedback::labels(store, membership)?);
    }
    for group in groups {
        catalog.insert(
            group.id.clone(),
            AnimalIdentity {
                subject: SubjectRef {
                    kind: SubjectKind::Animal,
                    id: group.id.clone(),
                    generation: group.generation.clone(),
                    membership_revision: Some(group.membership_revision.clone()),
                },
                members: group.members.clone(),
            },
        );
        if let Some(label) = store.get(&format!("animal_alias:{}", group.id))?
            && !label.trim().is_empty()
        {
            labels.insert(group.id.clone(), label);
        }
    }
    for edited in feedback::display_identities(store)? {
        let mut members: BTreeSet<_> = edited
            .members
            .iter()
            .filter(|id| detections.contains_key(*id))
            .cloned()
            .collect();
        if members.is_empty() {
            continue;
        }
        let models: Vec<_> = groups
            .iter()
            .filter(|g| !g.members.is_disjoint(&members))
            .collect();
        let generation = edited
            .generation
            .as_deref()
            .or_else(|| models.first().map(|g| g.generation.as_str()))
            .unwrap_or("participant-animal-display-1");
        let id = format!(
            "AU{}",
            crate::model::digest(&serde_json::to_vec(&(generation, &edited.id))?)
        );
        // Match the analytical bridge's cannot-link and generation guards.
        if models
            .iter()
            .any(|g| g.id != id || g.generation != generation)
        {
            continue;
        }
        // The physical identity may have gained valid members since preview.
        // Preserve those members along with explicitly linked unknown sightings.
        members.extend(
            models
                .iter()
                .flat_map(|group| group.members.iter().cloned()),
        );
        catalog.insert(
            id.clone(),
            AnimalIdentity {
                subject: SubjectRef {
                    kind: SubjectKind::Animal,
                    id: id.clone(),
                    generation: generation.into(),
                    membership_revision: None,
                },
                members,
            },
        );
        if let Some(label) = edited.label {
            labels.insert(id, label);
        }
    }
    for (subject, label) in review::declared_names(store)? {
        if subject.kind == SubjectKind::Animal
            && catalog
                .get(&subject.id)
                .is_some_and(|identity| identity.subject.semantic_key() == subject.semantic_key())
        {
            labels.insert(subject.id, label);
        }
    }
    labels.retain(|id, label| !label.trim().is_empty() && catalog.contains_key(id));
    let observations: BTreeSet<_> = labels
        .keys()
        .flat_map(|id| catalog[id].members.iter().cloned())
        .collect();
    let sources = observations
        .iter()
        .map(|id| detections[id].source_id.clone())
        .collect();
    Ok(NamedAnimals {
        labels,
        observations,
        sources,
    })
}

/// Read-only crop selection for dossier inference. Full identity preview remains
/// independent so every animal can still be discovered and optionally named.
pub fn named_animal_observation_ids(
    store: &Store,
    index: &EvidenceIndex,
) -> Result<BTreeSet<String>> {
    let owners: Vec<_> = index
        .entities
        .values()
        .filter(|e| e.owner && e.subject.kind == SubjectKind::Person)
        .collect();
    if owners.len() != 1
        || index.scope.as_ref().is_some_and(|s| {
            s.owner
                .as_ref()
                .is_none_or(|o| o.semantic_key() != owners[0].subject.semantic_key())
        })
    {
        return Ok(BTreeSet::new());
    }
    Ok(named_animals(store, index)?.observations)
}

fn owner_document_evidence(owner: &SubjectRef, row: &EvidenceRecord) -> bool {
    matches!(&row.feature, EvidenceFeature::LiteralField {field, subject, literal, ..}
        if subject.semantic_key() == owner.semantic_key()
            && domains::canonical_field(field, field) == "documentary_address"
            && !literal.trim().is_empty())
        && row.binding == BindingReliability::SourceBound
        && row.transcription != TranscriptionQuality::UncertainOcr
}

/// A different person's address in the same source is not an owner address.
pub fn owner_document_row(index: &EvidenceIndex, row: &EvidenceRecord) -> bool {
    index.scope.as_ref().is_none_or(|scope| {
        scope.owner.as_ref().is_some_and(|owner| {
            owner_document_evidence(owner, row)
                && row
                    .root_sources
                    .iter()
                    .any(|id| scope.owner_document_source_ids.contains(id))
        })
    })
}

// Retrieval is deliberately separate from identity normalization/linkage. Keep
// Unicode combining marks (including Indic vowel signs) inside their words.
fn retrieval_text(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| {
            if c != '_' && (c.is_alphanumeric() || unicode_ident::is_xid_continue(c)) {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn unsegmented_cjk(c: char) -> bool {
    // Han, kana and Hangul letters can abut other letters without spaces.
    // Restrict the exception to these scripts; Latin/Indic substrings retain
    // normal word boundaries. This is source retrieval, not name resolution.
    c.is_alphabetic()
        && matches!(c as u32,
            0x1100..=0x11ff | 0x3040..=0x30ff | 0x3130..=0x318f |
            0x31f0..=0x31ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff |
            0xa960..=0xa97f | 0xac00..=0xd7ff | 0xf900..=0xfaff |
            0xff66..=0xff9f | 0x20000..=0x2ffff | 0x30000..=0x3ffff)
}

fn contains_retrieval_name(text: &str, name: &str) -> bool {
    let Some(first) = name.chars().next() else {
        return false;
    };
    let last = name.chars().next_back().unwrap();
    let boundary = |neighbor: Option<char>, edge: char| {
        neighbor.is_none_or(|c| c.is_whitespace() || (unsegmented_cjk(c) && unsegmented_cjk(edge)))
    };
    text.match_indices(name).any(|(start, _)| {
        boundary(text[..start].chars().next_back(), first)
            && boundary(text[start + name.len()..].chars().next(), last)
    })
}

/// Configured only by production dossier entry points. A missing scope retains
/// historical low-level contract/evaluation behavior, never a production fallback.
pub fn configure(store: &Store, index: &mut EvidenceIndex, _animals: &[AnimalCard]) -> Result<()> {
    let owners: Vec<_> = index
        .entities
        .values()
        .filter(|e| e.owner && e.subject.kind == SubjectKind::Person)
        .map(|e| e.subject.clone())
        .collect();
    let owner = (owners.len() == 1).then(|| owners[0].clone());
    let mut named = review::named_entities(store, index)?;
    named.retain(|id| {
        index
            .entities
            .get(id)
            .is_some_and(|e| e.subject.kind != SubjectKind::Animal)
    });
    let people = scouting::people(store)?;
    let mut names = BTreeSet::new();
    for person in &people {
        if let Some(label) = person.label.as_ref().filter(|s| !s.trim().is_empty()) {
            named.insert(person.id.clone());
            names.insert(retrieval_text(label));
        }
    }
    for row in index.evidence.values() {
        if let EvidenceFeature::LiteralField {
            field,
            literal,
            subject,
            ..
        } = &row.feature
            && field == "name"
            && !literal.trim().is_empty()
            && row.binding == BindingReliability::SourceBound
            && row.transcription != TranscriptionQuality::UncertainOcr
            && index
                .entities
                .get(&subject.id)
                .is_some_and(|e| e.origin == EntityOrigin::Documentary)
        {
            named.insert(subject.id.clone());
        }
    }
    // Resolve animal names from persisted identities before projection. Cards are
    // presentation output and must not change eligibility or discovery inputs.
    let animal_names = named_animals(store, index)?;
    named.extend(animal_names.labels.keys().cloned());
    names.extend(
        animal_names
            .labels
            .values()
            .map(|label| retrieval_text(label)),
    );
    named.retain(|id| index.entities.contains_key(id) || animal_names.labels.contains_key(id));
    for id in &named {
        if let Some(entity) = index.entities.get(id)
            && entity.subject.kind != SubjectKind::Animal
        {
            names.insert(retrieval_text(&entity.display_label));
        }
    }
    let mut owner_sources = BTreeSet::new();
    let mut owner_documents = BTreeSet::new();
    let mut relevant = BTreeSet::new();
    if let Some(owner) = &owner {
        for person in &people {
            if person.id == owner.id || named.contains(&person.id) {
                relevant.extend(person.faces.iter().map(|f| f.asset.clone()));
            }
        }
        for row in index.evidence.values() {
            let references = subjects(&row.feature);
            if references.iter().any(|s| s.id == owner.id)
                && row.binding == BindingReliability::SourceBound
                && matches!(
                    &row.feature,
                    EvidenceFeature::Context {
                        feature: ContextFeature::ScenePresence,
                        polarity: Polarity::Positive,
                        ..
                    }
                )
            {
                owner_sources.extend(row.root_sources.iter().cloned());
            }
            if owner_document_evidence(owner, row) {
                owner_documents.extend(row.root_sources.iter().cloned());
            }
            if references
                .iter()
                .any(|s| s.id == owner.id || named.contains(&s.id))
            {
                relevant.extend(row.root_sources.iter().cloned());
            }
            if let EvidenceFeature::SourceText { literal, .. } = &row.feature {
                let text = retrieval_text(literal);
                if names
                    .iter()
                    .any(|name| contains_retrieval_name(&text, name))
                {
                    relevant.extend(row.root_sources.iter().cloned());
                }
            }
        }
        relevant.extend(animal_names.sources);
    }
    owner_sources.retain(|id| index.sources.contains_key(id));
    owner_documents.retain(|id| index.sources.contains_key(id));
    relevant.retain(|id| index.sources.contains_key(id));
    if let Some(owner) = &owner
        && !named.contains(&owner.id)
        && let Some(entity) = index.entities.get_mut(&owner.id)
    {
        entity.display_label = "You".into();
    }
    index.scope = Some(DossierScope {
        version: VERSION.into(),
        owner,
        named_subject_ids: named,
        status: match owners.len() {
            1 => "ready",
            0 => "owner_required",
            _ => "ambiguous_owner",
        }
        .into(),
        owner_source_ids: owner_sources,
        owner_document_source_ids: owner_documents,
        relevant_source_ids: relevant,
    });
    index.revision = index.analytical_revision()?;
    Ok(())
}

pub fn eligible(index: &EvidenceIndex, subject: &SubjectRef) -> bool {
    index.scope.as_ref().is_none_or(|scope| {
        scope.owner.as_ref().is_some_and(|owner| {
            owner.id == subject.id || scope.named_subject_ids.contains(&subject.id)
        })
    })
}
pub fn identity_revision(index: &EvidenceIndex) -> Result<Option<String>> {
    index
        .scope
        .as_ref()
        .map(|scope| {
            fingerprint(&(
                &scope.version,
                scope.owner.as_ref().map(SubjectRef::semantic_key),
                &scope.named_subject_ids,
            ))
        })
        .transpose()
}
pub fn allows_relationship(index: &EvidenceIndex, a: &SubjectRef, b: &SubjectRef) -> bool {
    index.scope.as_ref().is_none_or(|scope| {
        scope.owner.as_ref().is_some_and(|owner| {
            (a.id == owner.id || b.id == owner.id) && eligible(index, a) && eligible(index, b)
        })
    })
}
pub fn allows_subjects(index: &EvidenceIndex, domain: &str, subjects: &[SubjectRef]) -> bool {
    let Some(scope) = &index.scope else {
        return true;
    };
    let Some(owner) = &scope.owner else {
        return false;
    };
    if !subjects.iter().any(|s| s.id == owner.id) {
        return false;
    }
    if subjects.iter().any(|s| {
        matches!(
            s.kind,
            SubjectKind::Person | SubjectKind::DocumentSubject | SubjectKind::Animal
        ) && !eligible(index, s)
    }) {
        return false;
    }
    // Other people are connections in this dossier, not additional profiles.
    matches!(domain, "relationships" | "animals" | "identity")
        || !subjects.iter().any(|s| {
            matches!(s.kind, SubjectKind::Person | SubjectKind::DocumentSubject) && s.id != owner.id
        })
}
pub fn allows_prediction(index: &EvidenceIndex, prediction: &Prediction) -> bool {
    allows_subjects(index, &prediction.domain, &prediction.subjects)
}
pub fn allows_source(index: &EvidenceIndex, source: &str) -> bool {
    index
        .scope
        .as_ref()
        .is_none_or(|scope| scope.owner.is_some() && scope.relevant_source_ids.contains(source))
}
pub fn owner_source(index: &EvidenceIndex, source: &str) -> bool {
    index
        .scope
        .as_ref()
        .is_none_or(|scope| scope.owner.is_some() && scope.owner_source_ids.contains(source))
}

/// Keep proof entities reachable through dependency edges, including native
/// observations behind a user-merged named pet. They are evidence, never cards.
pub fn published_entities(
    index: &EvidenceIndex,
    predictions: &[Prediction],
    animals: &[AnimalCard],
) -> Vec<DossierEntity> {
    let Some(scope) = &index.scope else {
        return index.entities.values().cloned().collect();
    };
    let mut ids: BTreeSet<_> = scope
        .owner
        .iter()
        .map(|s| s.id.clone())
        .chain(
            predictions
                .iter()
                .flat_map(|p| p.subjects.iter().map(|s| s.id.clone())),
        )
        .chain(animals.iter().map(|a| a.subject.id.clone()))
        .collect();
    let alias_owners: BTreeMap<_, _> = index
        .entities
        .values()
        .flat_map(|entity| {
            entity.aliases.iter().filter_map(|alias| {
                alias
                    .id(&entity.subject)
                    .ok()
                    .map(|id| (id, entity.subject.id.clone()))
            })
        })
        .collect();
    let entity_for = |dependency: &Dependency| match dependency.kind {
        DependencyKind::Entity => Some(dependency.id.clone()),
        DependencyKind::Alias => alias_owners.get(&dependency.id).cloned(),
        _ => None,
    };
    // Full evidence remains source-addressable. Explicit dependency entities are
    // retained for validation, without adding predictions or public focus choices.
    ids.extend(
        index
            .evidence
            .values()
            .flat_map(|row| row.dependencies.iter())
            .chain(predictions.iter().flat_map(|p| &p.derivation.dependencies))
            .filter_map(entity_for),
    );
    loop {
        let old = ids.len();
        let more: Vec<_> = ids
            .iter()
            .filter_map(|id| index.entities.get(id))
            .flat_map(|e| {
                e.source_subject_links
                    .iter()
                    .chain(e.aliases.iter().flat_map(|a| &a.dependencies))
            })
            .filter_map(entity_for)
            .collect();
        ids.extend(more);
        if old == ids.len() {
            break;
        }
    }
    index
        .entities
        .iter()
        .filter(|(id, _)| ids.contains(*id))
        .map(|(_, e)| e.clone())
        .collect()
}
