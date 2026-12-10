//! Exact animal display-name precedence across the two optional editors.
use super::*;
use crate::prediction::{SubjectKind, SubjectRef, animal_domain::restrict_membership, review};

pub(super) struct Names {
    entries: Vec<(SubjectRef, String, String)>,
    model: Option<Membership>,
    generation: Option<String>,
    native: BTreeMap<String, String>,
    pub revision: String,
}

pub(super) fn load(
    store: &Store,
    saved: &State,
    detections: &BTreeMap<String, Detection>,
    model: Option<&Membership>,
) -> Result<Names> {
    let history = review::history(store)?;
    let undone: BTreeSet<_> = history.iter().filter_map(|e| e.undo_target).collect();
    let superseded: BTreeSet<_> = saved
        .groups
        .iter()
        .flat_map(|g| &g.superseded_dossier_names)
        .collect();
    let entries: Vec<_> = history
        .iter()
        .filter(|e| {
            e.undo_target.is_none() && !undone.contains(&e.seq) && !superseded.contains(&e.id)
        })
        .filter_map(|event| {
            let review::Edit::Rename { entity, label } = &event.request.edit else {
                return None;
            };
            let [subject] = event.bindings.as_slice() else {
                return None;
            };
            (subject.kind == SubjectKind::Animal && subject.id == *entity)
                .then(|| (subject.clone(), label.clone(), event.id.clone()))
        })
        .collect();
    let revision = crate::prediction::fingerprint(&entries)?;
    let available = detections.keys().map(String::as_str).collect();
    Ok(Names {
        entries,
        model: model
            .map(|m| bridge(store, &restrict_membership(m, &available)?))
            .transpose()?,
        generation: saved.generation.clone(),
        native: detections
            .values()
            .map(|d| (d.id.clone(), d.generation.clone()))
            .collect(),
        revision,
    })
}

impl Names {
    fn subject(&self, group: &Group) -> Option<SubjectRef> {
        let visible: BTreeSet<_> = group
            .members
            .iter()
            .filter(|id| self.native.contains_key(*id))
            .cloned()
            .collect();
        if visible.is_empty() {
            return None;
        }
        let models: Vec<_> = self
            .model
            .iter()
            .flat_map(|m| &m.groups)
            .filter(|g| !g.members.is_disjoint(&visible))
            .collect();
        if group.identity_assertion.is_some() {
            let generation = self
                .generation
                .as_deref()
                .or_else(|| self.model.as_ref().map(|m| m.generation.as_str()))
                .unwrap_or("participant-animal-display-1");
            let id = format!("AU{}", hash(&(generation, &group.id)).ok()?);
            if models
                .iter()
                .any(|g| g.id != id || g.generation != generation)
            {
                return None;
            }
            return Some(SubjectRef {
                kind: SubjectKind::Animal,
                id,
                generation: generation.into(),
                membership_revision: None,
            });
        }
        if let Some(model) = models.iter().find(|g| visible.is_subset(&g.members)) {
            return Some(SubjectRef {
                kind: SubjectKind::Animal,
                id: model.id.clone(),
                generation: model.generation.clone(),
                membership_revision: Some(model.membership_revision.clone()),
            });
        }
        if visible.len() != 1 {
            return None;
        }
        let id = visible.into_iter().next()?;
        Some(SubjectRef {
            kind: SubjectKind::Animal,
            generation: self.native[&id].clone(),
            id,
            membership_revision: None,
        })
    }

    pub fn label(&self, group: &Group) -> Option<String> {
        let subject = self.subject(group)?;
        self.entries
            .iter()
            .rev()
            .find(|(bound, _, _)| bound.semantic_key() == subject.semantic_key())
            .map(|(_, label, _)| label.clone())
    }

    pub fn events(&self, group: &Group) -> BTreeSet<String> {
        let Some(subject) = self.subject(group) else {
            return BTreeSet::new();
        };
        self.entries
            .iter()
            .filter(|(bound, _, _)| bound.semantic_key() == subject.semantic_key())
            .map(|(_, _, id)| id.clone())
            .collect()
    }
}
