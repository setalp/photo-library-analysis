//! Appearance-only recurring identity. Inferred household roles are never inputs.
use super::{SceneStatus, Species, valid_box};
use crate::{model::digest, store::Store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "animal-membership-1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SceneEvidence {
    pub status: SceneStatus,
    /// Observed region/source statement IDs, never a predicted home/partner claim.
    pub evidence_ids: BTreeSet<String>,
    pub root_source_ids: BTreeSet<String>,
    pub mirror_or_uncertain_reflection: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
    pub observation_id: String,
    pub source_id: String,
    pub species: Species,
    pub day: Option<String>,
    pub generation: String,
    pub box_normalized: [f64; 4],
    pub detection_confidence: f64,
    pub scene: SceneEvidence,
    pub vector: Vec<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EvaluationScope {
    Engineering,
    HouseholdHeldOut,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Acceptance {
    pub generation: String,
    pub decision_fingerprint: String,
    pub scope: EvaluationScope,
    pub development_manifest: String,
    pub acceptance_manifest: String,
    pub development_households: BTreeSet<String>,
    pub acceptance_households: BTreeSet<String>,
    pub independent_identities: usize,
    pub accepted_links: usize,
    pub pairwise_merge_precision: f64,
    pub cross_day_attachment_recall: f64,
    pub constraint_violations: usize,
    pub background_false_links: usize,
}

impl Acceptance {
    pub fn quality_passed(&self) -> bool {
        self.scope == EvaluationScope::HouseholdHeldOut
            && !self.development_manifest.is_empty()
            && !self.acceptance_manifest.is_empty()
            && self.development_manifest != self.acceptance_manifest
            && !self.development_households.is_empty()
            && !self.acceptance_households.is_empty()
            && self
                .development_households
                .is_disjoint(&self.acceptance_households)
            && self.independent_identities > 0
            && self.accepted_links > 0
            && (0.99..=1.).contains(&self.pairwise_merge_precision)
            && (0.8..=1.).contains(&self.cross_day_attachment_recall)
            && self.constraint_violations == 0
            && self.background_false_links == 0
    }
}

/// Every threshold is supplied by a frozen development policy; there is no default.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub generation: String,
    pub dimensions: usize,
    pub merge_cosine: f64,
    pub uncertain_cosine: f64,
    pub duplicate_box_iou: f64,
    pub acceptance: Acceptance,
}

impl Policy {
    pub fn decision_fingerprint(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(
            &serde_json::json!({"version":"animal-matching-policy-1","generation":self.generation,"dimensions":self.dimensions,"merge_cosine":self.merge_cosine,"uncertain_cosine":self.uncertain_cosine,"duplicate_box_iou":self.duplicate_box_iou}),
        )?))
    }
    pub fn production_ready(&self) -> bool {
        self.acceptance.generation == self.generation
            && self
                .decision_fingerprint()
                .is_ok_and(|id| id == self.acceptance.decision_fingerprint)
            && self.acceptance.quality_passed()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.generation.is_empty() && self.dimensions > 0 && self.dimensions <= 8192,
            "Invalid animal embedding generation"
        );
        ensure!(
            (-1. ..=1.).contains(&self.uncertain_cosine)
                && (-1. ..=1.).contains(&self.merge_cosine)
                && self.uncertain_cosine <= self.merge_cosine,
            "Invalid animal matching thresholds"
        );
        ensure!(
            (0. ..=1.).contains(&self.duplicate_box_iou) && self.duplicate_box_iou > 0.,
            "Invalid duplicate-box policy"
        );
        Ok(())
    }
    pub fn fingerprint(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(self)?))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: String,
    pub generation: String,
    pub membership_revision: String,
    pub members: BTreeSet<String>,
    pub predecessors: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Association {
    pub left: String,
    pub right: String,
    pub cosine: f64,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Membership {
    pub version: String,
    pub generation: String,
    pub policy_fingerprint: String,
    pub policy: Policy,
    pub production_ready: bool,
    pub groups: Vec<Group>,
    pub uncertain: Vec<Association>,
    pub cannot_links: BTreeSet<(String, String)>,
    pub duplicate_of: BTreeMap<String, String>,
    pub excluded: BTreeMap<String, String>,
}

fn pair(a: &str, b: &str) -> (String, String) {
    if a < b {
        (a.into(), b.into())
    } else {
        (b.into(), a.into())
    }
}

fn iou(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let width = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let height = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    let intersection = width.max(0.) * height.max(0.);
    intersection / (a[2] * a[3] + b[2] * b[3] - intersection)
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let dot: f64 = a.iter().zip(b).map(|(a, b)| a * b).sum();
    let norm = |v: &[f64]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    (dot / (norm(a) * norm(b))).clamp(-1., 1.)
}

/// Complete-link grouping avoids transitive bridges through a common background.
/// Engineering policies publish provisional matches; empirical acceptance is
/// tracked separately and never inferred from these appearance similarities.
pub fn group(
    rows: &[Appearance],
    policy: &Policy,
    previous: Option<&Membership>,
) -> Result<Membership> {
    policy.validate()?;
    ensure!(
        rows.len() <= 512,
        "Animal appearance revision exceeds frozen 512-observation bound"
    );
    let mut result = Membership {
        version: VERSION.into(),
        generation: policy.generation.clone(),
        policy_fingerprint: policy.fingerprint()?,
        policy: policy.clone(),
        production_ready: policy.production_ready(),
        groups: vec![],
        uncertain: vec![],
        cannot_links: BTreeSet::new(),
        duplicate_of: BTreeMap::new(),
        excluded: BTreeMap::new(),
    };
    let mut seen = BTreeSet::new();
    let mut eligible = Vec::new();
    for row in rows {
        ensure!(
            seen.insert(&row.observation_id),
            "Duplicate animal observation ID"
        );
        ensure!(
            valid_box(&row.box_normalized) && (0. ..=1.).contains(&row.detection_confidence),
            "Invalid animal appearance region"
        );
        let reason = if row.generation != policy.generation {
            Some("incompatible_embedding_generation")
        } else if row.scene.status != SceneStatus::Physical {
            Some("not_source_supported_physical_animal")
        } else if row.scene.mirror_or_uncertain_reflection {
            Some("reflection_not_distinct_physical_instance")
        } else if row.scene.evidence_ids.is_empty()
            || !row.scene.root_source_ids.contains(&row.source_id)
        {
            Some("missing_physical_source_provenance")
        } else {
            None
        };
        if let Some(reason) = reason {
            result
                .excluded
                .insert(row.observation_id.clone(), reason.into());
            continue;
        }
        ensure!(
            row.vector.len() == policy.dimensions
                && row.vector.iter().all(|x| x.is_finite())
                && row.vector.iter().map(|x| x * x).sum::<f64>() > 1e-12,
            "Invalid animal embedding vector"
        );
        eligible.push(row);
    }
    eligible.sort_by(|a, b| {
        b.detection_confidence
            .total_cmp(&a.detection_confidence)
            .then(a.observation_id.cmp(&b.observation_id))
    });
    let mut unique: Vec<&Appearance> = Vec::new();
    for row in eligible {
        if let Some(other) = unique.iter().find(|other| {
            row.source_id == other.source_id
                && row.species == other.species
                && iou(&row.box_normalized, &other.box_normalized) >= policy.duplicate_box_iou
        }) {
            result
                .duplicate_of
                .insert(row.observation_id.clone(), other.observation_id.clone());
        } else {
            unique.push(row);
        }
    }
    unique.sort_by_key(|a| &a.observation_id);
    let by_id: BTreeMap<_, _> = unique
        .iter()
        .map(|r| (r.observation_id.clone(), *r))
        .collect();
    let mut scores = BTreeMap::new();
    let mut edges = Vec::new();
    for (i, a) in unique.iter().enumerate() {
        for b in unique.iter().skip(i + 1) {
            let key = pair(&a.observation_id, &b.observation_id);
            if a.source_id == b.source_id {
                result.cannot_links.insert(key);
                continue;
            }
            if a.species != b.species {
                continue;
            }
            let score = cosine(&a.vector, &b.vector);
            scores.insert(key.clone(), score);
            if score >= policy.uncertain_cosine {
                edges.push((key, score));
            }
        }
    }
    edges.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut groups: Vec<BTreeSet<String>> = unique
        .iter()
        .map(|r| BTreeSet::from([r.observation_id.clone()]))
        .collect();
    for ((a, b), score) in edges {
        let left = groups.iter().position(|g| g.contains(&a)).unwrap();
        let right = groups.iter().position(|g| g.contains(&b)).unwrap();
        if left == right {
            continue;
        }
        let cross_day = by_id[&a]
            .day
            .as_ref()
            .zip(by_id[&b].day.as_ref())
            .is_some_and(|(a, b)| a != b);
        let compatible = groups[left].iter().all(|a| {
            groups[right].iter().all(|b| {
                !result.cannot_links.contains(&pair(a, b))
                    && scores
                        .get(&pair(a, b))
                        .is_some_and(|s| *s >= policy.merge_cosine)
            })
        });
        if score >= policy.merge_cosine && cross_day && compatible {
            let moved = std::mem::take(&mut groups[right]);
            groups[left].extend(moved);
        } else {
            result.uncertain.push(Association {
                left: a,
                right: b,
                cosine: score,
                reason: if !compatible {
                    "complete_link_or_physical_constraint"
                } else if !cross_day {
                    "needs_independent_day"
                } else {
                    "below_frozen_merge_threshold"
                }
                .into(),
            });
        }
    }
    groups.retain(|g| !g.is_empty());
    groups.sort();
    let old = previous.filter(|p| p.generation == policy.generation);
    // A split preserves one old identity (largest overlap, deterministic tie); a
    // merge preserves one predecessor and records all contributing revisions.
    let mut inherited = BTreeMap::<usize, Vec<&Group>>::new();
    if let Some(old) = old {
        for prior in &old.groups {
            let best = groups
                .iter()
                .enumerate()
                .filter_map(|(i, g)| {
                    let overlap = g.intersection(&prior.members).count();
                    (overlap > 0).then_some((overlap, i))
                })
                .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
            if let Some((_, i)) = best {
                inherited.entry(i).or_default().push(prior);
            }
        }
    }
    for (i, members) in groups.into_iter().enumerate() {
        let mut predecessors: BTreeSet<String> = old
            .into_iter()
            .flat_map(|o| &o.groups)
            .filter(|g| !g.members.is_disjoint(&members))
            .map(|g| g.membership_revision.clone())
            .collect();
        let id = inherited
            .get(&i)
            .and_then(|g| g.iter().map(|g| &g.id).min())
            .cloned()
            .unwrap_or_else(|| {
                format!(
                    "AI{}",
                    digest(
                        &serde_json::to_vec(&(&policy.generation, &members, &predecessors))
                            .unwrap()
                    )
                )
            });
        let membership_revision =
            digest(&serde_json::to_vec(&(&policy.generation, &id, &members))?);
        if let Some(unchanged) = old
            .into_iter()
            .flat_map(|o| &o.groups)
            .find(|g| g.id == id && g.members == members)
        {
            predecessors = unchanged.predecessors.clone();
        }
        result.groups.push(Group {
            id,
            generation: policy.generation.clone(),
            membership_revision,
            members,
            predecessors,
        });
    }
    Ok(result)
}

pub fn current(store: &Store) -> Result<Option<Membership>> {
    let saved: Option<Membership> = store.get_json("animal_identity_current")?;
    if let Some(value) = &saved {
        validate_revision(value)?;
    }
    Ok(saved)
}

pub(crate) fn validate_revision(value: &Membership) -> Result<()> {
    value.policy.validate()?;
    ensure!(
        value.version == VERSION
            && value.generation == value.policy.generation
            && value.policy_fingerprint == value.policy.fingerprint()?
            && value.production_ready == value.policy.production_ready(),
        "Invalid animal identity policy receipt"
    );
    let mut ids = BTreeSet::new();
    let mut members = BTreeSet::new();
    for group in &value.groups {
        ensure!(
            ids.insert(&group.id)
                && group.generation == value.generation
                && !group.members.is_empty(),
            "Invalid animal group identity"
        );
        ensure!(
            group.members.iter().all(|id| members.insert(id)),
            "Animal occurrence belongs to multiple groups"
        );
        ensure!(
            group.membership_revision
                == digest(&serde_json::to_vec(&(
                    &group.generation,
                    &group.id,
                    &group.members
                ))?),
            "Animal membership revision mismatch"
        );
        ensure!(
            value
                .cannot_links
                .iter()
                .all(|(a, b)| !(group.members.contains(a) && group.members.contains(b))),
            "Animal group violates physical cannot-link"
        );
    }
    Ok(())
}

/// Immutable revision records and the active pointer are committed together.
pub fn persist(store: &Store, value: &Membership) -> Result<String> {
    validate_revision(value)?;
    let body = serde_json::to_string(value)?;
    let revision = digest(body.as_bytes());
    store.write(|tx| {
        tx.set(&format!("animal_identity_revision:{revision}"), &body)?;
        tx.set("animal_identity_current", &body)
    })?;
    Ok(revision)
}

pub fn set_name(store: &Store, id: &str, name: &str) -> Result<()> {
    ensure!(
        name.chars().count() <= 120 && !name.chars().any(char::is_control),
        "Invalid animal name"
    );
    ensure!(
        current(store)?
            .context("No animal identity revision")?
            .groups
            .iter()
            .any(|g| g.id == id),
        "Unknown animal identity"
    );
    store.write(|tx| tx.set(&format!("animal_alias:{id}"), name))
}
