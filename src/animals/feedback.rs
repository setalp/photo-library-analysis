//! Preview identity edits are participant assertions, never physical/ownership proof.
mod supplement;
use super::{
    Detection, SceneStatus, cli,
    identity::{self, Appearance, Membership, SceneEvidence},
    provider::{self, Crop, CropInput},
};
use crate::{model::digest, store::Store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub const VERSION: &str = "animal-review-1";
const PREVIEW_POLICY: &str = "animal-preview-candidates-2";
const STATE: &str = "animal-review-state-1";
pub(crate) const MODEL_MEMBERSHIP: &str = "animal_identity_model_current";
const MAX_REGIONS: usize = 512;
const MAX_SUGGESTIONS: usize = 8;
/// Strong hints per group: its own best match plus groups that rank it best.
const MAX_STRONG_SUGGESTIONS: usize = 3;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PreviewPolicy {
    version: String,
    matching: Option<identity::Policy>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct AppearancePair {
    left: String,
    right: String,
    cosine: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Group {
    id: String,
    members: BTreeSet<String>,
    label: Option<String>,
    predecessors: BTreeSet<String>,
    identity_assertion: Option<String>,
    label_assertion: Option<String>,
}
impl Group {
    /// The participant's statement that these sightings are one animal: an
    /// explicit merge, or a name given to a group of several sightings (the
    /// owner named what the review showed as one animal). A name on a single
    /// sighting links nothing.
    fn identity_link(&self) -> Option<&String> {
        self.identity_assertion.as_ref().or_else(|| {
            self.label_assertion
                .as_ref()
                .filter(|_| self.label.is_some() && self.members.len() > 1)
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
    version: String,
    generation: Option<String>,
    observations: BTreeSet<String>,
    ceiling_seconds: u64,
    ready: bool,
    reason: Option<String>,
    embedded: usize,
    groups: Vec<Group>,
    sequence: u64,
    undo: Vec<Vec<Group>>,
    // Absence retains the previous merge threshold and exact saved JSON shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grouping: Option<PreviewPolicy>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    appearance_neighbors: Vec<AppearancePair>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewSuggestion {
    pub id: String,
    /// A ranking score, never a match probability or accepted identity link.
    pub cosine: f64,
    pub basis: String,
    /// Rank-based review hint, absent for ordinary neighbours: `mutual_best`,
    /// `best` (this group's nearest compatible group across different photos)
    /// or `ranked_best_by_other` (the other group's nearest is this group).
    /// Real same-animal cosines overlap other animals, so this is never an
    /// automatic merge or an identity claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ThumbnailSource {
    source_id: String,
    observation_id: String,
}

pub(crate) fn review_thumbnails(store: &Store, sources: &[ThumbnailSource]) -> Result<Vec<String>> {
    ensure!(sources.len() <= 3, "Too many animal thumbnail requests");
    let mut detections = BTreeMap::new();
    let mut thumbnails = Vec::with_capacity(sources.len());
    for source in sources {
        if !detections.contains_key(&source.source_id) {
            detections.insert(
                &source.source_id,
                super::source_detections(store, &source.source_id, 64 * 32 * 1024)?,
            );
        }
        let thumbnail = detections[&source.source_id]
            .iter()
            .find(|row| row.id == source.observation_id)
            .map_or("", |row| row.thumbnail.as_str());
        thumbnails.push(thumbnail.to_owned());
    }
    Ok(thumbnails)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewGroup {
    pub id: String,
    pub label: Option<String>,
    pub species: String,
    pub sightings: usize,
    pub distinct_days: usize,
    pub thumbnails: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) thumbnail_sources: Vec<ThumbnailSource>,
    pub members: BTreeSet<String>,
    pub predecessors: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggested_groups: Vec<ReviewSuggestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grouping_basis: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Review {
    pub schema_version: String,
    pub revision: String,
    pub ready: bool,
    pub reason: Option<String>,
    pub groups: Vec<ReviewGroup>,
    pub can_undo: bool,
    /// Frozen preview counters, independent of subsequent optional review.
    pub embedded: usize,
    pub total: usize,
    /// Visible detections discovered outside the original preview allowance.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub supplemental_observations: usize,
}
fn is_zero(value: &usize) -> bool {
    *value == 0
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Feedback {
    Edit {
        keep: String,
        #[serde(default)]
        merging: Vec<String>,
        label: Option<String>,
        expected_revision: String,
    },
    Undo {
        expected_revision: String,
    },
}
fn hash<T: Serialize>(value: &T) -> Result<String> {
    Ok(digest(&serde_json::to_vec(value)?))
}
fn state(store: &Store) -> Result<Option<State>> {
    let value: Option<State> = store.get_json(STATE)?;
    if let Some(s) = &value {
        ensure!(s.version == VERSION, "Unsupported animal feedback state");
        ensure!(
            s.grouping
                .as_ref()
                .is_none_or(|g| g.version == PREVIEW_POLICY),
            "Unsupported animal preview policy"
        );
    }
    Ok(value)
}
fn species(d: &Detection) -> String {
    d.species_candidates
        .iter()
        .max_by(|a, b| a.score.total_cmp(&b.score).then(a.species.cmp(&b.species)))
        .map(|s| match s.species {
            super::Species::Cat => "cat",
            super::Species::Dog => "dog",
        })
        .unwrap_or("animal")
        .into()
}
fn overlap(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let area = ((a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0])).max(0.)
        * ((a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1])).max(0.);
    area / (a[2] * a[3] + b[2] * b[3] - area)
}
fn compatible(a: &Detection, b: &Detection, duplicate_iou: f64) -> bool {
    species(a) == species(b)
        && (a.source_id != b.source_id
            || overlap(&a.box_normalized, &b.box_normalized) >= duplicate_iou)
}
fn duplicate_iou(store: &Store, saved: &State) -> Result<f64> {
    Ok(if let Some(grouping) = &saved.grouping {
        grouping
            .matching
            .as_ref()
            .map_or(0.8, |p| p.duplicate_box_iou)
    } else {
        cli::configuration(store)?
            .and_then(|c| c.policy)
            .map_or(0.8, |p| p.duplicate_box_iou)
    })
}
fn preview_groups(
    detections: &[Detection],
    rows: &[Appearance],
    policy: Option<&identity::Policy>,
    preview_policy: &str,
) -> Result<(Vec<Group>, Vec<AppearancePair>)> {
    let detected: BTreeMap<_, _> = detections.iter().map(|d| (d.id.clone(), d)).collect();
    let mut sets: Vec<BTreeSet<String>> = detected
        .keys()
        .map(|id| BTreeSet::from([id.clone()]))
        .collect();
    let mut neighbors = Vec::new();
    if let Some(policy) = policy {
        policy.validate()?;
        let threshold = if preview_policy == PREVIEW_POLICY {
            policy.uncertain_cosine
        } else {
            policy.merge_cosine
        };
        let rows: Vec<_> = rows
            .iter()
            .filter(|r| {
                r.generation == policy.generation && detected.contains_key(&r.observation_id)
            })
            .collect();
        let mut scores = BTreeMap::new();
        let mut edges = Vec::new();
        for (i, a) in rows.iter().enumerate() {
            for b in rows.iter().skip(i + 1) {
                if !compatible(
                    detected[&a.observation_id],
                    detected[&b.observation_id],
                    policy.duplicate_box_iou,
                ) {
                    continue;
                }
                if a.vector.len() != policy.dimensions || b.vector.len() != policy.dimensions {
                    continue;
                }
                let norm = |v: &[f64]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
                let score = a
                    .vector
                    .iter()
                    .zip(&b.vector)
                    .map(|(a, b)| a * b)
                    .sum::<f64>()
                    / (norm(&a.vector) * norm(&b.vector));
                if !score.is_finite() {
                    continue;
                }
                let key = if a.observation_id < b.observation_id {
                    (a.observation_id.clone(), b.observation_id.clone())
                } else {
                    (b.observation_id.clone(), a.observation_id.clone())
                };
                scores.insert(key.clone(), score);
                if score >= threshold {
                    edges.push((key, score));
                }
            }
        }
        edges.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        for ((a, b), _) in edges {
            let left = sets.iter().position(|g| g.contains(&a)).unwrap();
            let right = sets.iter().position(|g| g.contains(&b)).unwrap();
            if left == right {
                continue;
            }
            if sets[left].iter().all(|a| {
                sets[right].iter().all(|b| {
                    let key = if a < b {
                        (a.clone(), b.clone())
                    } else {
                        (b.clone(), a.clone())
                    };
                    compatible(detected[a], detected[b], policy.duplicate_box_iou)
                        && scores.get(&key).is_some_and(|s| *s >= threshold)
                })
            }) {
                let other = std::mem::take(&mut sets[right]);
                sets[left].extend(other);
            }
        }
        if preview_policy == PREVIEW_POLICY {
            // Internal sightings must not consume the external suggestion budget.
            // Keep each observation's nearest distinct preview groups, then rank
            // their active descendants when the user names, merges or undoes.
            let owners: BTreeMap<_, _> = sets
                .iter()
                .enumerate()
                .flat_map(|(i, g)| g.iter().map(move |id| (id, i)))
                .collect();
            let mut pairs: Vec<_> = scores
                .iter()
                .filter(|((a, b), score)| **score > 0. && owners[a] != owners[b])
                .collect();
            pairs.sort_by(|a, b| b.1.total_cmp(a.1).then(a.0.cmp(b.0)));
            let mut choices = BTreeMap::<String, BTreeSet<usize>>::new();
            for ((left, right), cosine) in pairs {
                let left_choices = choices.entry(left.clone()).or_default();
                let keep_left =
                    left_choices.len() < MAX_SUGGESTIONS && left_choices.insert(owners[right]);
                let right_choices = choices.entry(right.clone()).or_default();
                let keep_right =
                    right_choices.len() < MAX_SUGGESTIONS && right_choices.insert(owners[left]);
                if keep_left || keep_right {
                    neighbors.push(AppearancePair {
                        left: left.clone(),
                        right: right.clone(),
                        cosine: *cosine,
                    });
                }
            }
        }
    }
    let groups = sets
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(|members| {
            Ok(Group {
                id: format!("AR{}", hash(&(preview_policy, &members))?),
                members,
                label: None,
                predecessors: BTreeSet::new(),
                identity_assertion: None,
                label_assertion: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((groups, neighbors))
}

fn add_suggestions(
    groups: &mut [ReviewGroup],
    state: &State,
    detections: &BTreeMap<String, Detection>,
) {
    let owners: BTreeMap<_, _> = groups
        .iter()
        .enumerate()
        .flat_map(|(i, g)| g.members.iter().map(move |m| (m, i)))
        .collect();
    // (ranking score over any saved pair, score over pairs from different photos)
    let mut scores = BTreeMap::<(usize, usize), (f64, Option<f64>)>::new();
    for pair in &state.appearance_neighbors {
        let (Some(&left), Some(&right)) = (owners.get(&pair.left), owners.get(&pair.right)) else {
            continue;
        };
        if left == right || !pair.cosine.is_finite() {
            continue;
        }
        let cross_photo = match (detections.get(&pair.left), detections.get(&pair.right)) {
            (Some(a), Some(b)) => a.source_id != b.source_id,
            _ => false,
        };
        let key = (left.min(right), left.max(right));
        let entry = scores.entry(key).or_insert((pair.cosine, None));
        entry.0 = entry.0.max(pair.cosine);
        if cross_photo {
            entry.1 = Some(entry.1.map_or(pair.cosine, |s| s.max(pair.cosine)));
        }
    }
    let duplicate_iou = state
        .grouping
        .as_ref()
        .and_then(|g| g.matching.as_ref())
        .map_or(0.8, |p| p.duplicate_box_iou);
    let mut suggestions = vec![Vec::new(); groups.len()];
    // Best compatible cross-photo neighbour per group, ties broken by group ID.
    let mut best = vec![None::<(f64, usize)>; groups.len()];
    for ((left, right), (cosine, cross)) in scores {
        if !groups[left].members.iter().all(|a| {
            groups[right]
                .members
                .iter()
                .all(|b| compatible(&detections[a], &detections[b], duplicate_iou))
        }) {
            continue;
        }
        for (from, to) in [(left, right), (right, left)] {
            suggestions[from].push(ReviewSuggestion {
                id: groups[to].id.clone(),
                cosine,
                basis: "appearance_ranking_not_identity".into(),
                hint: None,
            });
            if let Some(cross) = cross.filter(|c| *c > 0.) {
                let better = best[from].is_none_or(|(score, current)| {
                    cross
                        .total_cmp(&score)
                        .then_with(|| groups[current].id.cmp(&groups[to].id))
                        .is_gt()
                });
                if better {
                    best[from] = Some((cross, to));
                }
            }
        }
    }
    let index: BTreeMap<_, _> = groups
        .iter()
        .enumerate()
        .map(|(i, g)| (g.id.clone(), i))
        .collect();
    for (from, ranked) in suggestions.iter_mut().enumerate() {
        let own = best[from].map(|(_, to)| to);
        let mut chosen_by = 0;
        // Reverse hints are bounded so one large group cannot flag everything.
        ranked.sort_by(|a, b| b.cosine.total_cmp(&a.cosine).then(a.id.cmp(&b.id)));
        for suggestion in ranked.iter_mut() {
            let to = index[&suggestion.id];
            let reverse = best[to].is_some_and(|(_, back)| back == from);
            suggestion.hint = match (own == Some(to), reverse) {
                (true, true) => Some("mutual_best".into()),
                (true, false) => Some("best".into()),
                (false, true) if chosen_by + 1 < MAX_STRONG_SUGGESTIONS => {
                    chosen_by += 1;
                    Some("ranked_best_by_other".into())
                }
                _ => None,
            };
        }
    }
    for (group, mut ranked) in groups.iter_mut().zip(suggestions) {
        // Strong hints first, then the remaining neighbours by similarity.
        ranked.sort_by(|a, b| {
            b.hint
                .is_some()
                .cmp(&a.hint.is_some())
                .then(b.cosine.total_cmp(&a.cosine))
                .then(a.id.cmp(&b.id))
        });
        ranked.truncate(MAX_SUGGESTIONS);
        group.suggested_groups = ranked;
    }
}

/// One frozen preview allowance, charged to the existing native visual ledger.
/// This never invokes image/text inference and never creates physical membership.
pub fn prepare(store: &Store, native: &Path, preview_limit_seconds: u64) -> Result<Value> {
    prepare_summary(store, native, preview_limit_seconds)?;
    Ok(serde_json::to_value(review(store)?)?)
}

pub(crate) fn prepare_summary(
    store: &Store,
    native: &Path,
    preview_limit_seconds: u64,
) -> Result<Value> {
    if let Some(saved) = state(store)?.filter(|s| s.ready) {
        return Ok(preview_summary(&saved));
    }
    let all = super::detections_for_review(store, 0)?;
    let config = cli::configuration(store)?;
    let mut saved = match state(store)? {
        Some(s) => s,
        None => {
            let elapsed = crate::visual::elapsed_seconds(store)?.floor() as u64;
            let ceiling = elapsed.saturating_add(preview_limit_seconds.min(90));
            let ceiling = crate::visual::configured_time_limit(store)?
                .map_or(ceiling, |limit| limit.min(ceiling));
            let s = State {
                version: VERSION.into(),
                generation: config.as_ref().map(|c| c.generation.clone()),
                observations: all.iter().take(MAX_REGIONS).map(|d| d.id.clone()).collect(),
                ceiling_seconds: ceiling,
                ready: false,
                reason: (all.len() > MAX_REGIONS).then(|| format!("Preview includes the first {MAX_REGIONS} detected animal regions; remaining regions stay available during analysis")),
                embedded: 0,
                groups: vec![],
                sequence: 0,
                undo: vec![],
                grouping: Some(PreviewPolicy {version:PREVIEW_POLICY.into(),matching:config.as_ref().and_then(|c|c.policy.clone())}),
                appearance_neighbors: vec![],
            };
            store.write(|tx| tx.set(STATE, &serde_json::to_string(&s)?))?;
            s
        }
    };
    ensure!(
        saved.generation == config.as_ref().map(|c| c.generation.clone()),
        "Animal preview generation changed after its allowance was frozen"
    );
    let detections: Vec<_> = all
        .into_iter()
        .filter(|d| saved.observations.contains(&d.id))
        .collect();
    let mut rows = Vec::new();
    let mut policy = None;
    if let Some(config) = config {
        let result = (|| -> Result<()> {
            ensure!(
                config.crop == Crop::Body,
                "Animal preview requires a body model"
            );
            let prepared = provider::prepare(&config.manifest)?;
            ensure!(
                prepared.generation == config.generation,
                "Animal preview asset changed"
            );
            policy = saved
                .grouping
                .as_ref()
                .map_or(config.policy, |g| g.matching.clone());
            ensure!(
                policy
                    .as_ref()
                    .is_none_or(|p| p.generation == prepared.generation
                        && p.dimensions == prepared.manifest.dimensions),
                "Frozen animal preview policy does not describe the prepared generation"
            );
            let inputs: Vec<_> = detections
                .iter()
                .map(|d| CropInput {
                    observation_id: d.id.clone(),
                    box_normalized: d.box_normalized,
                    crop: Crop::Body,
                    crop_evidence_ids: BTreeSet::new(),
                    scene: SceneEvidence {
                        status: SceneStatus::Unknown,
                        evidence_ids: BTreeSet::new(),
                        root_source_ids: BTreeSet::from([d.source_id.clone()]),
                        mirror_or_uncertain_reflection: false,
                    },
                })
                .collect();
            for _ in 0..2 {
                rows = provider::run_preview(
                    store,
                    native,
                    &prepared,
                    &inputs,
                    saved.ceiling_seconds,
                )?;
                if rows.len() == inputs.len() {
                    break;
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            saved.reason = Some(format!(
                "Preview grouping unavailable; detected animals can still be named or merged: {error:#}"
            ));
        }
    } else {
        saved.reason = Some(
            "No animal embedding asset prepared; detected animals can still be named or merged"
                .into(),
        );
    }
    let (groups, neighbors) = preview_groups(
        &detections,
        &rows,
        policy.as_ref(),
        saved
            .grouping
            .as_ref()
            .map_or(VERSION, |g| g.version.as_str()),
    )?;
    saved.groups = groups;
    saved.appearance_neighbors = neighbors;
    saved.embedded = rows.len();
    if saved.reason.is_none() && rows.len() < detections.len() {
        saved.reason=Some("Some preview embeddings were unavailable within the frozen allowance; detection thumbnails remain reviewable".into());
    }
    saved.ready = true;
    store.write(|tx| tx.set(STATE, &serde_json::to_string(&saved)?))?;
    Ok(preview_summary(&saved))
}

fn preview_summary(saved: &State) -> Value {
    json!({
        "schema_version": VERSION,
        "ready": saved.ready,
        "reason": saved.reason,
        "can_undo": !saved.undo.is_empty(),
        "embedded": saved.embedded,
        "total": saved.observations.len(),
    })
}

pub fn review(store: &Store) -> Result<Review> {
    let _snapshot = store.snapshot()?;
    let Some(saved) = state(store)? else {
        return Ok(Review {
            schema_version: VERSION.into(),
            revision: hash(&VERSION)?,
            ready: false,
            reason: Some("Animal preview has not been prepared".into()),
            groups: vec![],
            can_undo: false,
            embedded: 0,
            total: 0,
            supplemental_observations: 0,
        });
    };
    let detections: BTreeMap<_, _> = super::detections_for_review(store, 6 * 1024 * 1024)?
        .into_iter()
        .map(|d| (d.id.clone(), d))
        .collect();
    let inventory = store.inventory()?;
    let supplemental = supplement::view(store, &saved, &detections)?;
    let days: BTreeMap<_, _> = inventory
        .assets
        .iter()
        .filter(|a| !a.date_conflict)
        .filter_map(|a| a.capture_day.as_ref().map(|d| (a.id.clone(), d)))
        .collect();
    let mut groups = Vec::new();
    for group in saved.groups.iter().chain(&supplemental.groups) {
        let rows: Vec<_> = group
            .members
            .iter()
            .filter_map(|id| detections.get(id))
            .collect();
        if rows.is_empty() {
            continue;
        }
        let thumbnails: Vec<_> = rows
            .iter()
            .filter(|d| !d.thumbnail.is_empty())
            .take(6)
            .map(|d| d.thumbnail.clone())
            .collect();
        let thumbnail_sources = if thumbnails.is_empty() {
            rows.iter()
                .take(3)
                .map(|d| ThumbnailSource {
                    source_id: d.source_id.clone(),
                    observation_id: d.id.clone(),
                })
                .collect()
        } else {
            vec![]
        };
        groups.push(ReviewGroup {
            id: group.id.clone(),
            label: group.label.clone(),
            species: species(rows[0]),
            sightings: rows
                .iter()
                .map(|r| &r.source_id)
                .collect::<BTreeSet<_>>()
                .len(),
            distinct_days: rows
                .iter()
                .filter_map(|r| days.get(&r.source_id))
                .collect::<BTreeSet<_>>()
                .len(),
            thumbnails,
            thumbnail_sources,
            members: rows.iter().map(|d| d.id.clone()).collect(),
            predecessors: group.predecessors.clone(),
            suggested_groups: vec![],
            grouping_basis: (saved.grouping.is_some()
                || supplemental.groups.iter().any(|g| g.id == group.id))
            .then(|| {
                if group.identity_assertion.is_some() {
                    "participant_assertion"
                } else if group.members.len() > 1 {
                    "appearance_candidate"
                } else {
                    "detected_region"
                }
                .into()
            }),
        });
    }
    add_suggestions(&mut groups, &saved, &detections);
    groups.sort_by(|a, b| b.sightings.cmp(&a.sightings).then(a.id.cmp(&b.id)));
    Ok(Review {
        schema_version: VERSION.into(),
        revision: hash(&(&saved, &groups, &supplemental.revision))?,
        ready: saved.ready,
        reason: saved.reason,
        groups,
        can_undo: !saved.undo.is_empty(),
        embedded: saved.embedded,
        total: saved.observations.len(),
        supplemental_observations: supplemental.observations,
    })
}

pub fn apply(store: &Store, request: &Feedback) -> Result<Review> {
    store.write(|tx| {
        crate::workflow::pipeline::ensure_identity_review_open(store)?;
        let current=review(store)?;
        let expected=match request {Feedback::Edit{expected_revision,..}|Feedback::Undo{expected_revision}=>expected_revision};
        ensure!(current.ready && &current.revision==expected,"Animal review changed; reload before editing");
        let mut saved=state(store)?.context("Animal preview missing")?;
        ensure!(saved.sequence<512 || matches!(request,Feedback::Undo{..}),"Animal feedback history limit reached");
        let event=format!("animal-feedback-{}",hash(&(saved.sequence+1,&current.revision,request))?);
        match request {
            Feedback::Undo{..}=>saved.groups=saved.undo.pop().context("No animal feedback to undo")?,
            Feedback::Edit{keep,merging,label,..}=> {
                ensure!(!merging.is_empty() || label.is_some(),"Provide a name or select animals to merge");
                ensure!(merging.len()<=MAX_REGIONS && !merging.contains(keep),"Invalid animal merge selection");
                let mut ids:BTreeSet<_>=merging.iter().cloned().collect();
                ensure!(ids.len()==merging.len(),"Repeated animal merge group");ids.insert(keep.clone());
                ensure!(ids.iter().all(|id|current.groups.iter().any(|g|&g.id==id)),"Unknown or excluded animal review group");
                if let Some(label)=label {ensure!(label.chars().count()<=120 && !label.chars().any(char::is_control),"Animal name must be at most 120 ordinary characters");}
                let detections:BTreeMap<_,_>=super::detections(store)?.into_iter().map(|d|(d.id.clone(),d)).collect();
                let supplemental = supplement::view(store, &saved, &detections)?;
                let before = saved.groups.clone();
                // Materialize only explicitly selected late groups. Keep full
                // saved memberships (including temporarily excluded sources),
                // not the visible subset returned by review().
                saved.groups.extend(supplemental.groups.into_iter().filter(|g| ids.contains(&g.id)));
                let members:BTreeSet<_>=saved.groups.iter().filter(|g|ids.contains(&g.id)).flat_map(|g|g.members.iter().cloned()).collect();
                ensure!(!supplemental.cannot_links.iter().any(|(a,b)|members.contains(a)&&members.contains(b)),"Animal merge violates a physical cannot-link");
                let visible:Vec<_>=members.iter().filter_map(|id|detections.get(id)).collect();
                let duplicate_iou=duplicate_iou(store,&saved)?;
                ensure!(visible.iter().enumerate().all(|(i,a)|visible.iter().skip(i+1).all(|b|compatible(a,b,duplicate_iou))),"Distinct animals in one source or different species cannot be merged");
                saved.undo.push(before);
                let mut result=saved.groups.iter().find(|g|&g.id==keep).unwrap().clone();
                result.members=members;
                result.label=current.groups.iter().find(|g| &g.id==keep).and_then(|g|g.label.clone());
                if !merging.is_empty() {result.predecessors.extend(merging.iter().cloned());result.identity_assertion=Some(event.clone());}
                if let Some(label)=label {result.label=(!label.trim().is_empty()).then(||label.trim().into());result.label_assertion=Some(event.clone());}
                saved.groups.retain(|g|!ids.contains(&g.id));saved.groups.push(result);
            }
        }
        saved.sequence+=1;
        let serialized=serde_json::to_string(&saved)?;
        tx.set(&event,&json!({"schema_version":"animal-feedback-event-1","request":request,"before_revision":current.revision,"state":saved}).to_string())?;
        tx.set(STATE,&serialized)?;
        Ok(())
    })?;
    review(store)
}

/// Apply review to already physical model groups. An automatic group cannot
/// collapse separate reviewed identities; only explicit merges may join groups.
/// Review cannot add observations or defeat a physical cannot-link.
pub fn bridge(store: &Store, base: &Membership) -> Result<Membership> {
    let Some(saved) = state(store)? else {
        return Ok(base.clone());
    };
    if saved
        .generation
        .as_ref()
        .is_some_and(|g| g != &base.generation)
    {
        return Ok(base.clone());
    }
    let mut result = base.clone();
    let reviewed: BTreeMap<_, _> = saved
        .groups
        .iter()
        .filter(|group| group.identity_assertion.is_some() || group.label.is_some())
        .flat_map(|group| group.members.iter().map(|member| (member, &group.id)))
        .collect();
    result.groups.clear();
    for group in &base.groups {
        let mut parts: BTreeMap<Option<&String>, BTreeSet<String>> = BTreeMap::new();
        for member in &group.members {
            parts
                .entry(reviewed.get(member).copied())
                .or_default()
                .insert(member.clone());
        }
        if parts.keys().filter(|review| review.is_some()).count() < 2 {
            result.groups.push(group.clone());
            continue;
        }
        // Leave unreviewed sightings unassigned to either competing identity.
        // The unedited model membership remains available if feedback is undone.
        for members in parts.into_values() {
            let id = format!(
                "AI{}",
                hash(&("review-partition-v1", &base.generation, &group.id, &members))?
            );
            result.groups.push(identity::Group {
                membership_revision: hash(&(&base.generation, &id, &members))?,
                id,
                generation: base.generation.clone(),
                members,
                predecessors: BTreeSet::from([group.membership_revision.clone()]),
            });
        }
    }
    for edited in saved.groups.iter().filter(|g| g.identity_link().is_some()) {
        let matches: Vec<_> = result
            .groups
            .iter()
            .filter(|g| !g.members.is_disjoint(&edited.members))
            .cloned()
            .collect();
        if matches.is_empty() {
            continue;
        }
        let members: BTreeSet<_> = matches
            .iter()
            .flat_map(|g| g.members.iter().cloned())
            .collect();
        if result
            .cannot_links
            .iter()
            .any(|(a, b)| members.contains(a) && members.contains(b))
        {
            continue;
        }
        let id = format!("AU{}", hash(&(&base.generation, &edited.id))?);
        let revision = hash(&(&base.generation, &id, &members))?;
        let predecessors = matches
            .iter()
            .filter(|g| g.membership_revision != revision)
            .map(|g| g.membership_revision.clone())
            .collect();
        result.groups.retain(|g| g.members.is_disjoint(&members));
        result.groups.push(identity::Group {
            id,
            generation: base.generation.clone(),
            membership_revision: revision,
            members,
            predecessors,
        });
    }
    result.groups.sort_by(|a, b| a.id.cmp(&b.id));
    identity::validate_revision(&result)?;
    Ok(result)
}

pub fn labels(store: &Store, membership: &Membership) -> Result<BTreeMap<String, String>> {
    let Some(saved) = state(store)? else {
        return Ok(BTreeMap::new());
    };
    let mut labels = BTreeMap::new();
    for edited in saved.groups.iter().filter(|g| g.label.is_some()) {
        if let Some(group) = membership
            .groups
            .iter()
            .filter(|g| !g.members.is_disjoint(&edited.members))
            .max_by(|a, b| {
                a.members
                    .intersection(&edited.members)
                    .count()
                    .cmp(&b.members.intersection(&edited.members).count())
                    .then(b.id.cmp(&a.id))
            })
        {
            labels.insert(group.id.clone(), edited.label.clone().unwrap());
        }
    }
    Ok(labels)
}

pub fn observation_labels(store: &Store) -> Result<BTreeMap<String, String>> {
    Ok(state(store)?
        .into_iter()
        .flat_map(|s| s.groups)
        .filter_map(|g| g.label.map(|label| (g.members, label)))
        .flat_map(|(members, label)| {
            members
                .into_iter()
                .map(move |member| (member, label.clone()))
        })
        .collect())
}

/// Explicit participant identity links for presentation. This reads only saved
/// feedback; it never loads thumbnails or supplies physical-scene evidence.
pub(crate) struct DisplayIdentity {
    pub id: String,
    pub generation: Option<String>,
    pub members: BTreeSet<String>,
    pub label: Option<String>,
    pub assertion: String,
}

pub(crate) fn display_identities(store: &Store) -> Result<Vec<DisplayIdentity>> {
    let Some(saved) = state(store)? else {
        return Ok(Vec::new());
    };
    Ok(saved
        .groups
        .into_iter()
        .filter_map(|group| {
            group
                .identity_link()
                .cloned()
                .map(|assertion| DisplayIdentity {
                    id: group.id,
                    generation: saved.generation.clone(),
                    members: group.members,
                    label: group.label,
                    assertion,
                })
        })
        .collect())
}

/// Explicit merges, and names given to a group of several sightings, are the
/// positive participant identity assertions.
pub fn assertions(store: &Store, members: &BTreeSet<String>) -> Result<BTreeSet<String>> {
    Ok(state(store)?
        .into_iter()
        .flat_map(|s| s.groups)
        .filter(|g| !g.members.is_disjoint(members))
        .filter_map(|g| g.identity_link().cloned())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animals::{IndividualIdentity, Species, SpeciesCandidate};

    fn fixture(id: &str, source: &str, vector: Vec<f64>) -> (Detection, Appearance) {
        let detection = Detection {
            id: id.into(),
            source_id: source.into(),
            generation: "fixture-detector".into(),
            species_candidates: vec![SpeciesCandidate {
                species: Species::Dog,
                score: 0.9,
            }],
            box_normalized: [0., 0., 0.4, 0.4],
            detection_confidence: 0.9,
            scene_status: SceneStatus::Unknown,
            individual_identity: IndividualIdentity::Unavailable,
            thumbnail: String::new(),
        };
        let appearance = Appearance {
            observation_id: id.into(),
            source_id: source.into(),
            species: Species::Dog,
            day: Some(format!("2024-01-0{}", if id == "a" { 1 } else { 2 })),
            generation: crate::analysis_assets::SUPPORTED_ANIMAL_GENERATION.into(),
            box_normalized: detection.box_normalized,
            detection_confidence: 0.9,
            scene: SceneEvidence {
                status: SceneStatus::Unknown,
                evidence_ids: BTreeSet::new(),
                root_source_ids: BTreeSet::from([source.into()]),
                mirror_or_uncertain_reflection: false,
            },
            vector,
        };
        (detection, appearance)
    }
    fn policy(dimensions: usize) -> identity::Policy {
        crate::analysis_assets::provisional_policy(
            crate::analysis_assets::SUPPORTED_ANIMAL_GENERATION,
            dimensions,
        )
        .unwrap()
    }

    #[test]
    fn candidate_preview_changes_neither_legacy_grouping_nor_physical_identity_policy() {
        let (a, ra) = fixture("a", "one", vec![1., 0.]);
        let (b, rb) = fixture("b", "two", vec![0.8, 0.6]);
        let detections = [a, b];
        let rows = [ra, rb];
        let policy = policy(2);
        let old = preview_groups(&detections, &rows, Some(&policy), VERSION).unwrap();
        assert_eq!(old.0.len(), 2);
        assert!(old.1.is_empty());
        let new = preview_groups(&detections, &rows, Some(&policy), PREVIEW_POLICY).unwrap();
        assert_eq!(new.0.len(), 1);
        assert!(
            identity::group(&rows, &policy, None)
                .unwrap()
                .groups
                .is_empty()
        );
        let physical = rows.map(|mut r| {
            r.scene.status = SceneStatus::Physical;
            r.scene.evidence_ids.insert("fixture-proof".into());
            r
        });
        assert_eq!(
            identity::group(&physical, &policy, None)
                .unwrap()
                .groups
                .len(),
            2
        );
        assert_eq!(policy.merge_cosine, 0.85);
    }

    #[test]
    fn ranked_candidates_preserve_species_generation_and_same_frame_constraints() {
        let (a, ra) = fixture("a", "one", vec![1., 0., 0.]);
        let (b, rb) = fixture("b", "two", vec![0.7, 0.51f64.sqrt(), 0.]);
        let (c, rc) = fixture("c", "three", vec![0.3, 0., 0.91f64.sqrt()]);
        let (mut d, mut rd) = fixture("d", "one", vec![1., 0., 0.]);
        d.box_normalized = [0.6, 0.6, 0.4, 0.4];
        rd.box_normalized = d.box_normalized;
        let (mut e, mut re) = fixture("e", "four", vec![1., 0., 0.]);
        e.species_candidates[0].species = Species::Cat;
        re.species = Species::Cat;
        let (f, mut rf) = fixture("f", "five", vec![1., 0., 0.]);
        rf.generation = "other-generation".into();
        let detections = [a, b, c, d, e, f];
        let rows = [ra, rb, rc, rd, re, rf];
        let policy = policy(3);
        let (groups, neighbors) =
            preview_groups(&detections, &rows, Some(&policy), PREVIEW_POLICY).unwrap();
        assert_eq!(groups.len(), 6);
        let saved = State {
            version: VERSION.into(),
            generation: Some(policy.generation.clone()),
            observations: BTreeSet::new(),
            ceiling_seconds: 90,
            ready: true,
            reason: None,
            embedded: 6,
            groups: groups.clone(),
            sequence: 0,
            undo: vec![],
            grouping: Some(PreviewPolicy {
                version: PREVIEW_POLICY.into(),
                matching: Some(policy),
            }),
            appearance_neighbors: neighbors,
        };
        let mut review: Vec<_> = groups
            .iter()
            .map(|g| ReviewGroup {
                id: g.id.clone(),
                label: None,
                species: "dog".into(),
                sightings: 1,
                distinct_days: 1,
                thumbnails: vec![],
                thumbnail_sources: vec![],
                members: g.members.clone(),
                predecessors: BTreeSet::new(),
                suggested_groups: vec![],
                grouping_basis: Some("detected_region".into()),
            })
            .collect();
        add_suggestions(
            &mut review,
            &saved,
            &detections.into_iter().map(|d| (d.id.clone(), d)).collect(),
        );
        let group = |id: &str| review.iter().find(|g| g.members.contains(id)).unwrap();
        let suggestions = &group("a").suggested_groups;
        assert_eq!(
            suggestions.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            [group("b").id.clone(), group("c").id.clone()]
        );
        assert!(suggestions[0].cosine > suggestions[1].cosine);
        assert!(
            suggestions
                .iter()
                .all(|s| s.basis == "appearance_ranking_not_identity")
        );
        assert!(group("e").suggested_groups.is_empty());
        assert!(group("f").suggested_groups.is_empty());
        assert_eq!(
            suggestions
                .iter()
                .map(|s| s.hint.as_deref())
                .collect::<Vec<_>>(),
            [Some("mutual_best"), Some("ranked_best_by_other")]
        );
        assert_eq!(
            group("b").suggested_groups[0].hint.as_deref(),
            Some("mutual_best")
        );
        assert_eq!(group("c").suggested_groups[0].hint.as_deref(), Some("best"));
        // Same-photo regions are never compatible here, so no hint pairs them.
        assert!(
            group("a")
                .suggested_groups
                .iter()
                .all(|s| s.id != group("d").id)
        );
    }

    fn review_groups(groups: &[Group]) -> Vec<ReviewGroup> {
        groups
            .iter()
            .map(|g| ReviewGroup {
                id: g.id.clone(),
                label: None,
                species: "dog".into(),
                sightings: g.members.len(),
                distinct_days: 1,
                thumbnails: vec![],
                thumbnail_sources: vec![],
                members: g.members.clone(),
                predecessors: BTreeSet::new(),
                suggested_groups: vec![],
                grouping_basis: Some("detected_region".into()),
            })
            .collect()
    }

    #[test]
    fn strong_hints_are_rank_based_and_bounded_for_popular_groups() {
        // Low absolute cosines, as seen for one real animal across days: the
        // nearest compatible group is still hinted, everything else is ranked.
        let axis = |cosine: f64, i: usize| {
            let mut v = vec![0.; 7];
            v[0] = cosine;
            v[i + 1] = (1. - cosine * cosine).sqrt();
            v
        };
        let mut hub = vec![0.; 7];
        hub[0] = 1.;
        let mut fixtures = vec![fixture("hub", "s-hub", hub)];
        for (i, c) in [0.45, 0.4, 0.35, 0.3, -0.2].into_iter().enumerate() {
            fixtures.push(fixture(&format!("m{i}"), &format!("s{i}"), axis(c, i)));
        }
        let (detections, rows): (Vec<_>, Vec<_>) = fixtures.into_iter().unzip();
        let policy = policy(7);
        let (groups, neighbors) =
            preview_groups(&detections, &rows, Some(&policy), PREVIEW_POLICY).unwrap();
        assert_eq!(groups.len(), 6, "low similarity never merges automatically");
        let saved = State {
            version: VERSION.into(),
            generation: Some(policy.generation.clone()),
            observations: BTreeSet::new(),
            ceiling_seconds: 90,
            ready: true,
            reason: None,
            embedded: 6,
            groups: groups.clone(),
            sequence: 0,
            undo: vec![],
            grouping: Some(PreviewPolicy {
                version: PREVIEW_POLICY.into(),
                matching: Some(policy),
            }),
            appearance_neighbors: neighbors,
        };
        let mut review = review_groups(&groups);
        add_suggestions(
            &mut review,
            &saved,
            &detections.into_iter().map(|d| (d.id.clone(), d)).collect(),
        );
        let group = |id: &str| review.iter().find(|g| g.members.contains(id)).unwrap();
        let hub = &group("hub").suggested_groups;
        let strong: Vec<_> = hub.iter().filter(|s| s.hint.is_some()).collect();
        assert_eq!(strong.len(), MAX_STRONG_SUGGESTIONS);
        assert_eq!(strong[0].id, group("m0").id);
        assert_eq!(strong[0].hint.as_deref(), Some("mutual_best"));
        assert!(
            strong[1..]
                .iter()
                .all(|s| s.hint.as_deref() == Some("ranked_best_by_other"))
        );
        assert!(hub.len() > strong.len(), "weaker neighbours stay ranked");
        assert!(hub[strong.len()..].iter().all(|s| s.hint.is_none()));
        for id in ["m1", "m2", "m3"] {
            let first = &group(id).suggested_groups[0];
            assert_eq!(first.id, group("hub").id);
            assert!(first.hint.is_some());
        }
    }

    #[test]
    fn preview_complete_link_prevents_transitive_background_bridges() {
        let points = [("a", 0f64), ("b", 0.6), ("c", 1.2)];
        let (detections, rows): (Vec<_>, Vec<_>) = points
            .into_iter()
            .map(|(id, angle)| fixture(id, id, vec![angle.cos(), angle.sin()]))
            .unzip();
        let (groups, _) =
            preview_groups(&detections, &rows, Some(&policy(2)), PREVIEW_POLICY).unwrap();
        assert_eq!(groups.len(), 2);
        assert!(groups.iter().all(|g| g.members.len() <= 2));
        let mut reversed = rows.clone();
        reversed.reverse();
        let (again, _) =
            preview_groups(&detections, &reversed, Some(&policy(2)), PREVIEW_POLICY).unwrap();
        assert_eq!(
            serde_json::to_value(groups).unwrap(),
            serde_json::to_value(again).unwrap()
        );
    }

    #[test]
    fn large_preview_groups_keep_bounded_external_neighbors() {
        let (detections, rows): (Vec<_>, Vec<_>) = (0..36)
            .map(|i| {
                fixture(
                    &format!("n{i:02}"),
                    &format!("s{i:02}"),
                    if i < 18 {
                        vec![1., 0.]
                    } else {
                        vec![0.7, 0.51f64.sqrt()]
                    },
                )
            })
            .unzip();
        let (groups, pairs) =
            preview_groups(&detections, &rows, Some(&policy(2)), PREVIEW_POLICY).unwrap();
        assert_eq!(groups.len(), 2);
        assert!(pairs.len() <= rows.len() * MAX_SUGGESTIONS);
        assert!(pairs.iter().all(|p| {
            groups
                .iter()
                .all(|g| !(g.members.contains(&p.left) && g.members.contains(&p.right)))
        }));
        assert_eq!(
            pairs
                .iter()
                .map(|p| (&p.left, &p.right))
                .collect::<BTreeSet<_>>()
                .len(),
            pairs.len()
        );
        for row in rows {
            assert!(
                pairs
                    .iter()
                    .filter(|p| p.left == row.observation_id || p.right == row.observation_id)
                    .count()
                    >= 1
            );
        }
    }
}
