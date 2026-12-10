//! Observed animal/person/place co-occurrence; ownership remains a hypothesis.
use super::SceneStatus;
use super::identity::{Appearance, Membership};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedContext {
    pub observation_id: String,
    pub source_id: String,
    pub episode_id: String,
    pub episode_units: BTreeSet<String>,
    pub day: String,
    pub place_id: Option<String>,
    pub person_ids: BTreeSet<String>,
    pub root_source_ids: BTreeSet<String>,
    pub copy_units: BTreeSet<String>,
    pub evidence_ids: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Association {
    pub animal_id: String,
    pub generation: String,
    pub membership_revision: String,
    pub person_id: Option<String>,
    pub place_id: Option<String>,
    pub days: BTreeSet<String>,
    pub episodes: BTreeSet<String>,
    pub root_source_ids: BTreeSet<String>,
    pub copy_units: BTreeSet<String>,
    pub evidence_ids: BTreeSet<String>,
    pub alternatives: Vec<String>,
}

pub fn associations(
    membership: &Membership,
    appearances: &[Appearance],
    contexts: &[ObservedContext],
) -> Result<Vec<Association>> {
    // A valid provisional membership can nominate weak household suggestions.
    // Acceptance is an empirical-quality attribute, not an evidence gate.
    super::identity::validate_revision(membership)?;
    let appearance: BTreeMap<_, _> = appearances
        .iter()
        .map(|a| (a.observation_id.as_str(), a))
        .collect();
    let mut result = BTreeMap::new();
    let mut components =
        BTreeMap::<(String, Option<String>, Option<String>), Vec<BTreeSet<String>>>::new();
    for group in &membership.groups {
        for c in contexts
            .iter()
            .filter(|c| group.members.contains(&c.observation_id))
        {
            let Some(a) = appearance.get(c.observation_id.as_str()) else {
                continue;
            };
            ensure!(
                c.source_id == a.source_id
                    && c.root_source_ids.contains(&c.source_id)
                    && !c.evidence_ids.is_empty()
                    && !c.episode_id.is_empty()
                    && !c.day.is_empty(),
                "Animal association lacks observed source provenance"
            );
            ensure!(
                !c.copy_units.is_empty() && c.episode_units.contains(&c.episode_id),
                "Animal association lacks canonical copy/episode provenance"
            );
            ensure!(
                a.generation == group.generation
                    && a.scene.status == SceneStatus::Physical
                    && !a.scene.mirror_or_uncertain_reflection
                    && !a.scene.evidence_ids.is_empty(),
                "Animal household evidence must be physical and generation compatible"
            );
            let people = std::iter::once(None).chain(c.person_ids.iter().cloned().map(Some));
            for person in people {
                let key = (group.id.clone(), person.clone(), c.place_id.clone());
                let mut roots: BTreeSet<_> = c
                    .copy_units
                    .iter()
                    .map(|s| format!("copy/{s}"))
                    .chain(c.root_source_ids.iter().map(|s| format!("source/{s}")))
                    .collect();
                roots.extend(c.episode_units.iter().map(|s| format!("episode/{s}")));
                let connected = components.entry(key.clone()).or_default();
                let mut i = 0;
                while i < connected.len() {
                    if !roots.is_disjoint(&connected[i]) {
                        roots.extend(connected.remove(i));
                        i = 0;
                    } else {
                        i += 1;
                    }
                }
                connected.push(roots);
                let row = result.entry(key).or_insert_with(|| Association {
                    animal_id: group.id.clone(),
                    generation: group.generation.clone(),
                    membership_revision: group.membership_revision.clone(),
                    person_id: person,
                    place_id: c.place_id.clone(),
                    days: BTreeSet::new(),
                    episodes: BTreeSet::new(),
                    root_source_ids: BTreeSet::new(),
                    copy_units: BTreeSet::new(),
                    evidence_ids: BTreeSet::new(),
                    alternatives: vec![
                        "household_pet".into(),
                        "neighbor_or_visitor_animal".into(),
                        "pet_sitting".into(),
                        "shared_residence".into(),
                    ],
                });
                row.days.insert(c.day.clone());
                row.episodes.extend(c.episode_units.iter().cloned());
                row.copy_units.extend(c.copy_units.iter().cloned());
                row.root_source_ids
                    .extend(c.root_source_ids.iter().cloned());
                row.root_source_ids
                    .extend(a.scene.root_source_ids.iter().cloned());
                row.evidence_ids.extend(c.evidence_ids.iter().cloned());
                row.evidence_ids
                    .extend(a.scene.evidence_ids.iter().cloned());
            }
        }
    }
    // A burst, repeated poster, or one visit cannot become a recurring household feature.
    Ok(result
        .into_iter()
        .filter(|(key, r)| {
            r.days.len() >= 2 && components.get(key).is_some_and(|groups| groups.len() >= 2)
        })
        .map(|(_, row)| row)
        .collect())
}
