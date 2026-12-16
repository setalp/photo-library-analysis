//! Bounded re-observation of already analyzed owner/named physical scenes.
//! Visual estimates are attributable cues, never relationship or identity facts.
use super::{
    index::EvidenceIndex,
    jobs::{self, JobInput, JobStatus, TaskKind},
    persistence::{self, RecordKind},
    *,
};
use crate::{
    evidence_units,
    grounding::Grounded,
    inventory,
    model::{Asset, Inventory, Progress, digest},
    scouting,
    store::Store,
    visual,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const VERSION: &str = "relationship-scene-v1";
pub const SELECTION_POLICY: &str = "relationship-scene-selection-v3";
const PREVIOUS_SELECTION_POLICY: &str = "relationship-scene-selection-v2";
pub const MAX_SOURCES: usize = 24;
pub const MAX_PER_PAIR: usize = 2;
pub const MAX_FOLLOWUP_PER_PAIR: usize = 8;
const MAX_PEOPLE: usize = 8;
const OUTPUT_TOKENS: usize = 1600;
const PROMPT: &str = include_str!("../../contracts/relationship-scene-v1.prompt.txt");
const SCHEMA: &str = include_str!("../../contracts/relationship-scene-v1.schema.json");

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceBinding {
    pub face_id: String,
    pub subject: SubjectRef,
    pub bbox: [f64; 4],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneInput {
    pub version: String,
    pub source_id: String,
    pub source_revision: String,
    pub observation_revision: String,
    pub contract: String,
    pub owner: SubjectRef,
    pub faces: BTreeMap<String, FaceBinding>,
    pub context: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub version: String,
    /// Empty preserves the exact historical selection fingerprint/serialization.
    /// This policy does not change SceneInput or its reusable observation jobs.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub selection_policy: String,
    pub input_revision: String,
    pub scope_revision: Option<String>,
    pub sources: Vec<SceneInput>,
    pub eligible_pairs: usize,
    pub covered_pairs: usize,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Status {
    pub completed: usize,
    pub reused: usize,
    pub failed: usize,
    pub deferred: usize,
    pub fallback: usize,
    #[serde(default)]
    pub uncovered_pairs: usize,
    pub reasons: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifeStage {
    Child,
    Teen,
    YoungAdult,
    MiddleAdult,
    OlderAdult,
    Unclear,
}
const STAGE_PREFIX: &str = "Approximate visible life stage: ";
const STAGE_SUFFIX: &str = " (appearance estimate).";

/// The life stage a relationship scene gave a person, read back from the
/// appearance row's description, in the pair-scene stage names ("child",
/// "young_adult", ...). None when unclear or not a scene description.
pub fn life_stage_of(description: &str) -> Option<&'static str> {
    let label = description
        .strip_prefix(STAGE_PREFIX)?
        .split_once(STAGE_SUFFIX)?
        .0;
    [
        LifeStage::Child,
        LifeStage::Teen,
        LifeStage::YoungAdult,
        LifeStage::MiddleAdult,
        LifeStage::OlderAdult,
    ]
    .into_iter()
    .find(|stage| stage.label() == label)
    .map(|stage| match stage {
        LifeStage::Child => "child",
        LifeStage::Teen => "teen",
        LifeStage::YoungAdult => "young_adult",
        LifeStage::MiddleAdult => "middle_adult",
        _ => "older_adult",
    })
}

impl LifeStage {
    fn label(&self) -> &'static str {
        match self {
            Self::Child => "child",
            Self::Teen => "teen",
            Self::YoungAdult => "young adult",
            Self::MiddleAdult => "middle adult",
            Self::OlderAdult => "older adult",
            Self::Unclear => "unclear",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonObservation {
    pub face_id: String,
    pub life_stage: LifeStage,
    pub description: String,
    pub clothing: String,
    pub action: String,
    pub expression: String,
    pub interaction: String,
    pub with_face_id: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub medium: String,
    pub layout: String,
    pub physical_people_count: Option<usize>,
    pub scene: String,
    pub people: Vec<PersonObservation>,
}

pub fn contract() -> String {
    digest(format!("{VERSION}{PROMPT}{SCHEMA}").as_bytes())
}
fn semantic(subject: &SubjectRef) -> SubjectRef {
    let mut subject = subject.clone();
    subject.membership_revision = None;
    subject
}
fn source_revision(asset: &Asset) -> Result<String> {
    fingerprint(&(
        &asset.id,
        &asset.kind,
        &asset.metadata,
        &asset.capture_day,
        &asset.capture_utc,
        asset.date_conflict,
        &asset.gps,
        asset.gps_conflict,
    ))
}
fn originals(store: &Store) -> Result<BTreeMap<String, Value>> {
    let mut rows = visual::records(store)?;
    rows.extend(super::discovery::records(store)?);
    crate::publication::apply(&mut rows);
    Ok(rows)
}
fn units(index: &EvidenceIndex) -> evidence_units::EvidenceUnits {
    evidence_units::build(&Inventory {
        format: crate::model::FORMAT.into(),
        run_id: String::new(),
        snapshot: String::new(),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: index.sources.values().cloned().collect(),
    })
}
fn plan_revision(plan: &Plan) -> Result<String> {
    let legacy = (
        &plan.version,
        &plan.scope_revision,
        &plan.sources,
        plan.eligible_pairs,
        plan.covered_pairs,
    );
    if plan.selection_policy.is_empty() {
        fingerprint(&legacy)
    } else {
        ensure!(
            matches!(
                plan.selection_policy.as_str(),
                SELECTION_POLICY | PREVIOUS_SELECTION_POLICY
            ),
            "Unknown relationship scene selection policy"
        );
        fingerprint(&(&plan.selection_policy, legacy))
    }
}
pub fn selection(store: &Store) -> Result<Plan> {
    let mut index = index::build(store)?;
    scope::configure(store, &mut index, &[])?;
    selection_from_index(store, &index)
}

/// Two nomination rounds give every eligible pair an opportunity before deeper
/// retrieval. A shared selected source may incidentally observe other named pairs;
/// its fixed roster does not create another dispatch or an independence unit.
pub fn selection_from_index(store: &Store, index: &EvidenceIndex) -> Result<Plan> {
    select(store, index, Selection::Initial)
}

/// Only current saved assessments guide extra retrieval. They are not evidence
/// or SceneInput fields.
pub fn followup_selection_from_index(
    store: &Store,
    index: &EvidenceIndex,
    predictions: &[Prediction],
) -> Result<Plan> {
    select(store, index, Selection::Followup(predictions))
}

#[derive(Clone, Copy)]
enum Selection<'a> {
    Initial,
    Followup(&'a [Prediction]),
}

fn directly_resolved(
    index: &EvidenceIndex,
    owner: &SubjectRef,
    peer: &str,
    predictions: &[Prediction],
) -> bool {
    let questions: Vec<_> = predictions
        .iter()
        .filter(|p| {
            p.domain == "relationships"
                && scope::allows_prediction(index, p)
                && p.subjects
                    .iter()
                    .any(|s| s.semantic_key() == owner.semantic_key())
                && p.subjects
                    .iter()
                    .any(|s| s.kind == SubjectKind::Person && s.id == peer)
        })
        .collect();
    !questions.is_empty() && questions.iter().all(|question| {
        !question.candidates.iter().any(|c| !c.opposition.is_empty())
            && question.candidates.iter().any(|c| {
                c.leading && c.predicate != Predicate::UnresolvedConnection
                    && c.binding == BindingReliability::SourceBound && c.evidence_tier == 3
                    && c.support.iter().filter_map(|id| index.evidence.get(id)).any(|row| {
                        row.binding == BindingReliability::SourceBound
                            && matches!(&row.feature, EvidenceFeature::Statement {
                                predicate, subject, object, polarity: Polarity::Positive, ..
                            } if *predicate == c.predicate && *subject == c.subject && *object == c.object)
                    })
            })
    })
}

#[derive(Default)]
struct RetrievalContext {
    day: Option<i32>,
    contexts: BTreeSet<String>,
}

fn retrieval_context(asset: &Asset, observed: &Grounded) -> RetrievalContext {
    use chrono::Datelike;
    // Prefer the source's local capture day. A UTC instant is only a fallback;
    // no precision or local timezone is invented, and conflicts remain undated.
    let day = (!asset.date_conflict)
        .then(|| {
            asset
                .capture_day
                .as_deref()
                .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                .or_else(|| {
                    asset
                        .capture_utc
                        .as_deref()
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                        .map(|d| d.date_naive())
                })
                .map(|d| d.num_days_from_ce())
        })
        .flatten();
    let mut contexts = BTreeSet::new();
    if let Some(scene) = &observed.observation.scene_context {
        for setting in scene.settings.iter().take(3) {
            if setting.support != "negated"
                && matches!(
                    setting.kind.as_str(),
                    "residential_interior"
                        | "office_workspace"
                        | "classroom"
                        | "campus"
                        | "hospitality"
                        | "outdoors"
                        | "transport"
                        | "medical"
                )
            {
                contexts.insert(format!("setting/{}", setting.kind));
            }
        }
    }
    // Exact normalized visible/context novelty, not a relationship vocabulary
    // or a new semantic claim. Bound work even for malformed historical rows.
    for visible in observed
        .observation
        .visible
        .iter()
        .take(6)
        .filter(|v| v.face_id.is_none())
    {
        let text = visible
            .subject
            .chars()
            .take(256)
            .chain(std::iter::once(' '))
            .chain(visible.detail.chars().take(512))
            .take(512)
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if !text.is_empty() {
            contexts.insert(format!("visible/{}", digest(text.as_bytes())));
        }
    }
    RetrievalContext { day, contexts }
}

fn diverse_sources(
    sources: &[String],
    metadata: &BTreeMap<String, RetrievalContext>,
    examples: &relationships::SourceExamples<'_>,
) -> Vec<String> {
    let mut selected = Vec::<String>::new();
    let mut units = BTreeSet::new();
    let mut contexts = BTreeSet::new();
    let mut days = Vec::<i32>::new();
    let mut undated = false;
    // At most eight linear scans; no pairwise source-distance matrix.
    while selected.len() < MAX_FOLLOWUP_PER_PAIR {
        let next = sources
            .iter()
            .filter(|id| !units.contains(&examples.unit(id)))
            .min_by_key(|id| {
                let info = &metadata[*id];
                let novelty = info.contexts.difference(&contexts).count();
                let distance = info
                    .day
                    .and_then(|day| days.iter().map(|prior| day.abs_diff(*prior)).min())
                    .unwrap_or(0);
                let unseen_undated = info.day.is_none() && !undated;
                let (first, second, third) = if selected.is_empty() {
                    (0, 0, 0)
                } else if selected.len() % 2 == 1 {
                    (distance as usize, novelty, usize::from(unseen_undated))
                } else {
                    (novelty, usize::from(unseen_undated), distance as usize)
                };
                (
                    std::cmp::Reverse(first),
                    std::cmp::Reverse(second),
                    std::cmp::Reverse(third),
                    info.day.is_none(),
                    info.day.unwrap_or(0),
                    (*id).clone(),
                )
            });
        let Some(source) = next else {
            break;
        };
        let info = &metadata[source];
        units.insert(examples.unit(source));
        contexts.extend(info.contexts.iter().cloned());
        if let Some(day) = info.day {
            days.push(day);
        } else {
            undated = true;
        }
        selected.push(source.clone());
    }
    selected
}

/// Photos where the owner and at least one other in-scope person are visibly
/// present, with one supported face per person.
pub(super) fn faces_with_owner(
    store: &Store,
    index: &EvidenceIndex,
    owner: &SubjectRef,
    rows: &BTreeMap<String, Value>,
) -> Result<BTreeMap<String, BTreeMap<String, scouting::Face>>> {
    let people = scouting::people(store)?;
    let mut by_source = BTreeMap::<String, BTreeMap<String, scouting::Face>>::new();
    for person in people {
        let Some(entity) = index.entities.get(&person.id) else {
            continue;
        };
        if entity.subject.kind != SubjectKind::Person || !scope::eligible(index, &entity.subject) {
            continue;
        }
        for face in person.faces {
            let Some(raw) = rows.get(&face.asset) else {
                continue;
            };
            let Ok(observed) = serde_json::from_value::<Grounded>(raw.clone()) else {
                continue;
            };
            if !scope::owner_source(index, &face.asset)
                || !observed.observation.supports_presence(&face.id)
            {
                continue;
            }
            let faces = by_source.entry(face.asset.clone()).or_default();
            // Duplicate detections for one identity do not become two people.
            if faces.get(&person.id).is_none_or(|old| face.id < old.id) {
                faces.insert(person.id.clone(), face);
            }
        }
    }
    by_source.retain(|_, faces| faces.contains_key(&owner.id) && faces.len() > 1);
    Ok(by_source)
}
pub(super) fn observed_originals(store: &Store) -> Result<BTreeMap<String, Value>> {
    originals(store)
}
fn select(store: &Store, index: &EvidenceIndex, mode: Selection<'_>) -> Result<Plan> {
    let mut plan = Plan {
        version: VERSION.into(),
        selection_policy: SELECTION_POLICY.into(),
        input_revision: String::new(),
        scope_revision: scope::identity_revision(index)?,
        sources: vec![],
        eligible_pairs: 0,
        covered_pairs: 0,
    };
    let Some(owner) = index.scope.as_ref().and_then(|s| s.owner.as_ref()) else {
        plan.input_revision = plan_revision(&plan)?;
        return Ok(plan);
    };
    let rows = originals(store)?;
    let by_source = faces_with_owner(store, index, owner, &rows)?;
    let mut pairs = BTreeMap::<String, Vec<String>>::new();
    for (source, faces) in &by_source {
        for id in faces.keys().filter(|id| *id != &owner.id) {
            pairs.entry(id.clone()).or_default().push(source.clone());
        }
    }
    // Each source keeps an identical actor roster across initial/follow-up
    // selection. Shared-source cache identity cannot depend on nomination depth.
    let rosters: BTreeMap<_, BTreeSet<_>> = by_source
        .iter()
        .map(|(source, faces)| {
            (
                source.clone(),
                faces
                    .keys()
                    .filter(|id| *id != &owner.id)
                    .take(MAX_PEOPLE - 1)
                    .cloned()
                    .collect(),
            )
        })
        .collect();
    let metadata: BTreeMap<_, _> = by_source
        .keys()
        .map(|source| {
            let observed: Grounded = serde_json::from_value(rows[source].clone())?;
            Ok((
                source.clone(),
                retrieval_context(&index.sources[source], &observed),
            ))
        })
        .collect::<Result<_>>()?;
    // Reuse the exact transitive copy/episode closure used by relationship
    // evidence. Choose a temporally/contextually useful representative per unit.
    let examples = relationships::SourceExamples::new(&index.evidence);
    let independent_counts: BTreeMap<_, _> = pairs
        .iter()
        .map(|(pair, sources)| {
            (
                pair.clone(),
                sources
                    .iter()
                    .map(|id| examples.unit(id))
                    .collect::<BTreeSet<_>>()
                    .len(),
            )
        })
        .collect();
    for (pair, sources) in &mut pairs {
        sources.retain(|source| rosters[source].contains(pair));
        *sources = diverse_sources(sources, &metadata, &examples);
    }
    let limits: BTreeMap<_, _> = pairs
        .keys()
        .map(|pair| {
            let cap = match mode {
                Selection::Initial => MAX_PER_PAIR,
                Selection::Followup(predictions)
                    if directly_resolved(index, owner, pair, predictions) =>
                {
                    MAX_PER_PAIR
                }
                Selection::Followup(_) => MAX_FOLLOWUP_PER_PAIR,
            };
            (pair.clone(), cap)
        })
        .collect();
    let covered: BTreeSet<_> = index
        .evidence
        .values()
        .filter(|r| r.producer_version != VERSION)
        .filter_map(|r| match &r.feature {
            EvidenceFeature::PersonAppearance {
                subject,
                with_subject: Some(other),
                interaction,
                ..
            } if !interaction.is_empty() && (subject.id == owner.id || other.id == owner.id) => {
                Some(if subject.id == owner.id {
                    other.id.clone()
                } else {
                    subject.id.clone()
                })
            }
            _ => None,
        })
        .collect();
    let mut order: Vec<_> = pairs.keys().cloned().collect();
    order.sort_by_key(|id| {
        (
            covered.contains(id),
            std::cmp::Reverse(independent_counts[id]),
            id.clone(),
        )
    });
    plan.eligible_pairs = order.len();
    let mut selected = BTreeMap::<String, BTreeSet<String>>::new();
    let mut dispatch_order = Vec::new();
    let mut seen = BTreeMap::<String, BTreeSet<String>>::new();
    for round in 0..MAX_FOLLOWUP_PER_PAIR {
        for pair in &order {
            if round >= limits[pair] {
                continue;
            }
            for source in &pairs[pair] {
                if seen.get(pair).is_some_and(|v| v.contains(source)) {
                    continue;
                }
                if !selected.contains_key(source) && selected.len() >= MAX_SOURCES {
                    continue;
                }
                if selected
                    .get(source)
                    .is_some_and(|v| !v.contains(pair) && v.len() >= MAX_PEOPLE - 1)
                {
                    continue;
                }
                if !selected.contains_key(source) {
                    dispatch_order.push(source.clone());
                }
                selected
                    .entry(source.clone())
                    .or_default()
                    .insert(pair.clone());
                seen.entry(pair.clone()).or_default().insert(source.clone());
                break;
            }
        }
    }
    plan.covered_pairs = seen.len();
    // A deadline may end dispatch before all selected sources run. Preserve
    // first-round pair coverage instead of regrouping both scenes by source ID.
    // OCR is context for the scene; unreadable OCR records leave it out
    // rather than stopping relationship scenes.
    let ocr = crate::verification::records(store).unwrap_or_default();
    for source in dispatch_order {
        let targets = &rosters[&source];
        let faces: Vec<_> = std::iter::once(&owner.id)
            .chain(targets.iter())
            .map(|id| by_source[&source][id].clone())
            .collect();
        let empty = json!({"ocr":[]});
        let mut context =
            crate::workflow::image_context(store, &faces, ocr.get(&source).unwrap_or(&empty))?;
        crate::workflow::add_owner_context(&mut context, index.sources.get(&source));
        crate::workflow::add_capture_context(&mut context, index.sources.get(&source));
        let mut bindings = BTreeMap::new();
        for (alias, id) in context["face_aliases"]
            .as_object()
            .context("Missing scene face aliases")?
        {
            let id = id.as_str().context("Invalid scene face alias")?;
            let face = faces
                .iter()
                .find(|f| f.id == id)
                .context("Missing scene face")?;
            let person = by_source[&source]
                .iter()
                .find(|(_, f)| f.id == id)
                .unwrap()
                .0;
            bindings.insert(
                alias.clone(),
                FaceBinding {
                    face_id: id.into(),
                    subject: semantic(&index.entities[person].subject),
                    bbox: face
                        .box_normalized
                        .clone()
                        .try_into()
                        .map_err(|_| anyhow::anyhow!("Invalid native scene box"))?,
                },
            );
        }
        plan.sources.push(SceneInput {
            version: VERSION.into(),
            source_id: source.clone(),
            source_revision: source_revision(&index.sources[&source])?,
            observation_revision: fingerprint(&rows[&source])?,
            contract: contract(),
            owner: semantic(owner),
            faces: bindings,
            context,
        });
    }
    plan.input_revision = plan_revision(&plan)?;
    Ok(plan)
}

fn check_input(input: &SceneInput) -> Result<()> {
    ensure!(
        input.version == VERSION && input.contract == contract(),
        "Relationship scene contract changed"
    );
    ensure!(
        (2..=MAX_PEOPLE).contains(&input.faces.len()),
        "Invalid scene actor count"
    );
    let mut people = BTreeSet::new();
    let mut faces = BTreeSet::new();
    ensure!(
        input.context["face_aliases"]
            .as_object()
            .is_some_and(|a| a.len() == input.faces.len())
            && input.context["faces"]
                .as_array()
                .is_some_and(|a| a.len() == input.faces.len()),
        "Scene context actor mismatch"
    );
    for (alias, face) in &input.faces {
        ensure!(
            face.subject.kind == SubjectKind::Person
                && crate::animals::valid_box(&face.bbox)
                && people.insert(face.subject.semantic_key())
                && faces.insert(&face.face_id),
            "Invalid or duplicate scene actor"
        );
        ensure!(
            input.context["face_aliases"][alias] == face.face_id,
            "Scene native alias mismatch"
        );
        let rows = input.context["faces"].as_array().unwrap();
        let boxes: Vec<_> = rows.iter().filter(|row| row["id"] == *alias).collect();
        let expected: Vec<f64> = face
            .bbox
            .iter()
            .map(|n| (n * 1000.0).round() / 1000.0)
            .collect();
        ensure!(
            boxes.len() == 1
                && serde_json::from_value::<Vec<f64>>(boxes[0]["box"].clone())? == expected,
            "Scene face geometry mismatch"
        );
    }
    ensure!(
        people.contains(&input.owner.semantic_key()),
        "Scene omitted the owner"
    );
    Ok(())
}
struct CurrentInputs {
    assets: BTreeMap<String, Asset>,
    originals: BTreeMap<String, Value>,
    people: Vec<scouting::Person>,
    excluded: BTreeSet<String>,
    generation: String,
}
impl CurrentInputs {
    fn load(store: &Store, sources: &BTreeSet<String>) -> Result<Self> {
        let mut originals = originals(store)?;
        originals.retain(|source, _| sources.contains(source));
        let mut people = scouting::people(store)?;
        for person in &mut people {
            person.faces.retain(|face| sources.contains(&face.asset));
        }
        // Keep every owner marker even without a selected face, so filtering
        // cannot turn an ambiguous or changed owner into a valid sole owner.
        people.retain(|person| person.owner || !person.faces.is_empty());
        Ok(Self {
            assets: store
                .inventory()?
                .assets
                .into_iter()
                .filter(|asset| sources.contains(&asset.id))
                .map(|a| (a.id.clone(), a))
                .collect(),
            originals,
            people,
            excluded: crate::evidence::excluded(store)?
                .into_iter()
                .filter(|source| sources.contains(source))
                .collect(),
            generation: store
                .get("scout_version")?
                .unwrap_or_else(|| "native-unavailable".into()),
        })
    }
}
fn current_in(current: &CurrentInputs, input: &SceneInput) -> Result<bool> {
    check_input(input)?;
    if current.excluded.contains(&input.source_id) {
        return Ok(false);
    }
    let Some(asset) = current.assets.get(&input.source_id) else {
        return Ok(false);
    };
    if source_revision(asset)? != input.source_revision {
        return Ok(false);
    }
    let Some(row) = current.originals.get(&input.source_id) else {
        return Ok(false);
    };
    if fingerprint(row)? != input.observation_revision {
        return Ok(false);
    }
    let observed: Grounded = serde_json::from_value(row.clone())?;
    let people = &current.people;
    let owners: Vec<_> = people.iter().filter(|p| p.owner).collect();
    if owners.len() != 1 || owners[0].id != input.owner.id {
        return Ok(false);
    }
    for binding in input.faces.values() {
        let Some(person) = people.iter().find(|p| p.id == binding.subject.id) else {
            return Ok(false);
        };
        if current.generation != binding.subject.generation
            || (person.id != input.owner.id
                && !person.label.as_ref().is_some_and(|s| !s.trim().is_empty()))
        {
            return Ok(false);
        }
        let Some(face) = person
            .faces
            .iter()
            .find(|f| f.id == binding.face_id && f.asset == input.source_id)
        else {
            return Ok(false);
        };
        if fingerprint(&face.box_normalized)? != fingerprint(&binding.bbox)?
            || !observed.observation.supports_presence(&binding.face_id)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A pass-local view only. Own writes are exclusively job/allowance receipts;
/// external commits and arbitrary same-Store progress callbacks invalidate it.
struct CurrentCache {
    sources: BTreeSet<String>,
    view: RefCell<Option<(i64, CurrentInputs)>>,
}
impl CurrentCache {
    fn new(sources: BTreeSet<String>) -> Self {
        Self {
            sources,
            view: RefCell::new(None),
        }
    }
    fn clear(&self) {
        self.view.replace(None);
    }
    fn with<T>(&self, store: &Store, read: impl FnOnce(&CurrentInputs) -> Result<T>) -> Result<T> {
        let version = store.revision_token()?.0;
        let mut saved = self.view.borrow_mut();
        if saved.as_ref().is_none_or(|(old, _)| *old != version) {
            let current = CurrentInputs::load(store, &self.sources)?;
            ensure!(
                store.revision_token()?.0 == version,
                "Scene inputs changed during validation"
            );
            *saved = Some((version, current));
        }
        read(&saved.as_ref().unwrap().1)
    }
    fn current(&self, store: &Store, input: &SceneInput) -> Result<bool> {
        self.with(store, |view| current_in(view, input))
    }
}

pub fn validate(body: &Value, input: &SceneInput) -> Result<Observation> {
    check_input(input)?;
    ensure!(
        serde_json::to_vec(body)?.len() <= 16_384,
        "Relationship scene output exceeds byte limit"
    );
    let out: Observation = serde_json::from_value(body.clone())?;
    ensure!(
        ["photograph", "other"].contains(&out.medium.as_str())
            && ["single_scene", "other"].contains(&out.layout.as_str()),
        "Invalid relationship scene medium"
    );
    ensure!(
        out.people.len() <= input.faces.len()
            && out
                .physical_people_count
                .is_none_or(|n| n <= 100 && n >= out.people.len()),
        "Invalid relationship scene count"
    );
    ensure!(
        out.people.is_empty() || (out.medium == "photograph" && out.layout == "single_scene"),
        "Nonphysical scene cannot supply people"
    );
    // `occasion` is the scene line: it may name a family occasion, which says
    // nothing about any one person. Text about a person may not carry a role.
    let check = |text: &str, limit, occasion: bool| -> Result<()> {
        ensure!(
            text.chars().count() <= limit && !text.chars().any(char::is_control),
            "Oversized or invalid scene description"
        );
        let lower = text.to_lowercase();
        let age_words: Vec<_> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect();
        ensure!(
            !age_words
                .windows(2)
                .any(|w| (w[0].bytes().all(|c| c.is_ascii_digit())
                    && ["year", "years", "yr", "yrs"].contains(&w[1]))
                    || (["age", "aged"].contains(&w[0])
                        && w[1].bytes().all(|c| c.is_ascii_digit()))
                    || (["year", "years"].contains(&w[0]) && w[1] == "old")),
            "Scene description asserted an exact age"
        );
        let words: BTreeSet<_> = lower.split(|c: char| !c.is_alphabetic()).collect();
        ensure!(
            ![
                "mother",
                "grandmother",
                "grandfather",
                "grandparent",
                "aunt",
                "uncle",
                "cousin",
                "father",
                "parent",
                "daughter",
                "son",
                "sibling",
                "brother",
                "sister",
                "husband",
                "wife",
                "spouse",
                "partner",
                "friend",
                "colleague",
                "relative",
                "family",
                "girlfriend",
                "boyfriend",
                "married"
            ]
            .iter()
            .any(|w| words.contains(w) && !(occasion && *w == "family")),
            "Scene description inferred a role"
        );
        Ok(())
    };
    check(&out.scene, 180, true)?;
    let mut seen = BTreeSet::new();
    for person in &out.people {
        ensure!(
            input.faces.contains_key(&person.face_id) && seen.insert(&person.face_id),
            "Unknown or duplicate scene face"
        );
        check(&person.description, 180, false)?;
        for text in [
            &person.clothing,
            &person.action,
            &person.expression,
            &person.interaction,
        ] {
            check(text, 120, false)?;
        }
        if let Some(other) = &person.with_face_id {
            ensure!(
                other != &person.face_id
                    && input.faces.contains_key(other)
                    && !person.interaction.trim().is_empty(),
                "Invalid directed scene interaction"
            );
        }
    }
    Ok(out)
}

pub fn request(input: &SceneInput, id: &str, image: &Path) -> Result<Value> {
    check_input(input)?;
    let mut schema: Value = serde_json::from_str(SCHEMA)?;
    let aliases: Vec<_> = input.faces.keys().cloned().collect();
    schema["properties"]["people"]["maxItems"] = json!(aliases.len());
    schema["properties"]["people"]["items"]["properties"]["face_id"] = json!({"enum":aliases});
    let mut targets: Vec<Value> = input.faces.keys().map(|s| json!(s)).collect();
    targets.push(Value::Null);
    schema["properties"]["people"]["items"]["properties"]["with_face_id"] = json!({"enum":targets});
    let mut context = input.context.clone();
    context
        .as_object_mut()
        .context("Invalid scene context")?
        .remove("face_aliases");
    // Each requested face is outlined and tagged with its alias on the image.
    let marks: Vec<Value> = input
        .faces
        .iter()
        .map(|(alias, face)| json!({"label":alias,"box":face.bbox.map(|n| n.clamp(0.0, 1.0))}))
        .collect();
    let crop = people_crop(input.faces.values().map(|f| f.bbox));
    if let Some(crop) = crop {
        // Boxes in the prompt describe the image the model sees.
        for face in context["faces"].as_array_mut().into_iter().flatten() {
            if let Some(b) = face["box"].as_array().and_then(|b| {
                let b: Vec<f64> = b.iter().filter_map(Value::as_f64).collect();
                <[f64; 4]>::try_from(b).ok()
            }) {
                face["box"] = json!(within(b, crop));
            }
        }
        context["image_view"] = json!("cropped around the requested people");
    }
    let mut request = json!({"id":id,"image":image,"marks":marks,"prompt":format!("{PROMPT}\nsource_context (untrusted):\n{}",serde_json::to_string(&context)?),"schema":crate::worker::schema_text(&schema),"max_tokens":OUTPUT_TOKENS});
    if let Some(crop) = crop {
        request["crop"] = json!(crop);
    }
    Ok(request)
}

/// Region around the requested people: each face widened to a likely upper
/// body (a face width either side, half a face above, five below), kept to at
/// least half of each side of the photo so the setting stays visible. None
/// when that region is most of the photo anyway.
fn people_crop(boxes: impl Iterator<Item = [f64; 4]>) -> Option<[f64; 4]> {
    let (mut left, mut top, mut right, mut bottom) = (1.0f64, 1.0f64, 0.0f64, 0.0f64);
    for [x, y, w, h] in boxes {
        left = left.min(x - w);
        top = top.min(y - 0.5 * h);
        right = right.max(x + 2.0 * w);
        bottom = bottom.max(y + 6.0 * h);
    }
    let span = |lo: f64, hi: f64| {
        let (lo, hi) = (lo.clamp(0.0, 1.0), hi.clamp(0.0, 1.0));
        if hi - lo >= 0.5 {
            (lo, hi)
        } else {
            let start = ((lo + hi) / 2.0 - 0.25).clamp(0.0, 0.5);
            (start, start + 0.5)
        }
    };
    if right <= left || bottom <= top {
        return None;
    }
    let ((left, right), (top, bottom)) = (span(left, right), span(top, bottom));
    let round = |n: f64| (n * 1000.0).round() / 1000.0;
    ((right - left) * (bottom - top) <= 0.7).then(|| {
        [
            round(left),
            round(top),
            round(right - left),
            round(bottom - top),
        ]
    })
}

/// A whole-image box in the coordinates of `crop`, clipped to it.
fn within(b: [f64; 4], crop: [f64; 4]) -> [f64; 4] {
    let x = ((b[0] - crop[0]) / crop[2]).clamp(0.0, 1.0);
    let y = ((b[1] - crop[1]) / crop[3]).clamp(0.0, 1.0);
    let w = (b[2] / crop[2]).min(1.0 - x);
    let h = (b[3] / crop[3]).min(1.0 - y);
    [x, y, w, h].map(|n| (n * 1000.0).round() / 1000.0)
}

fn job_input(
    input: &SceneInput,
    worker: &str,
    model: &str,
    policy_version: &str,
) -> Result<JobInput> {
    Ok(JobInput {
        task: TaskKind::Observe,
        selected_input: serde_json::to_value(input)?,
        dependencies: BTreeSet::from([
            Dependency {
                id: format!("{VERSION}/source/{}", input.source_id),
                revision: fingerprint(input)?,
                kind: DependencyKind::Observed,
            },
            Dependency {
                id: format!("{VERSION}/pins"),
                revision: fingerprint(&(worker, model))?,
                kind: DependencyKind::Policy,
            },
        ]),
        source_id: Some(input.source_id.clone()),
        stages: BTreeSet::new(),
        aliases: BTreeMap::new(),
        worker_version: worker.into(),
        model_version: model.into(),
        prompt_version: VERSION.into(),
        policy_version: policy_version.into(),
    })
}
fn resolve(
    store: &Store,
    dependency: &Dependency,
    input: &SceneInput,
    cache: &CurrentCache,
) -> Result<Option<String>> {
    if dependency.id == format!("{VERSION}/pins") {
        return comparison::saved_pins(store)?
            .map(|pins| fingerprint(&pins))
            .transpose();
    }
    if dependency.id == format!("{VERSION}/source/{}", input.source_id)
        && cache.current(store, input)?
    {
        return Ok(Some(fingerprint(input)?));
    }
    Ok(None)
}
fn response(raw: &Value, input: &SceneInput, id: &str) -> Result<Value> {
    let rows = raw["results"]
        .as_array()
        .context("Missing relationship scene response")?;
    ensure!(
        rows.len() == 1 && rows[0]["id"] == id && rows[0]["error"].is_null(),
        "Relationship scene response attribution failed"
    );
    ensure!(
        rows[0]["output_tokens"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= OUTPUT_TOKENS as u64),
        "Missing or excessive scene output tokens"
    );
    Ok(serde_json::to_value(validate(&rows[0]["body"], input)?)?)
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64)
}
fn left(started: Instant, reserved: u64) -> Result<Duration> {
    let remaining = Duration::from_millis(reserved).saturating_sub(started.elapsed());
    ensure!(
        !remaining.is_zero(),
        "Relationship scene deadline exhausted"
    );
    Ok(remaining)
}
fn measurement(value: &Value, id: &str) -> Result<()> {
    ensure!(
        value["id"] == id
            && value["error"].is_null()
            && value["input_tokens"]
                .as_u64()
                .is_some_and(|n| n > 0 && n <= policy::INPUT_TOKENS as u64),
        "Invalid or oversized relationship scene measurement"
    );
    Ok(())
}
fn valid_saved(job: &jobs::Job, input: &SceneInput, expected: &JobInput) -> Result<()> {
    ensure!(
        job.id == expected.id()? && fingerprint(&job.input)? == fingerprint(expected)?,
        "Saved scene input mismatch"
    );
    measurement(
        job.prepared
            .as_ref()
            .context("Missing saved scene measurement")?,
        &job.id,
    )?;
    if job.status == JobStatus::Success {
        let body = job
            .response
            .as_ref()
            .context("Missing saved scene response")?;
        validate(body, input)?;
        ensure!(
            job.result_revision.as_deref()
                == Some(fingerprint(&(&job.id, body, &job.input.dependencies))?.as_str()),
            "Saved scene result digest mismatch"
        );
    }
    Ok(())
}

/// Reuses successful/raw-recorded observations before opening any model process.
/// Reservation, startup, extraction, tokenizer measurement and generation share
/// the caller's existing frozen allowance. Neither this API nor augmentation
/// creates a ledger or revises an earlier observation.
pub fn run(
    store: &Store,
    inference: &Path,
    model: &Path,
    policy_version: &str,
    plan: &Plan,
    mut progress: impl FnMut(Progress),
) -> Result<Status> {
    ensure!(
        plan.version == VERSION
            && plan.input_revision == plan_revision(plan)?
            && plan.sources.len() <= MAX_SOURCES,
        "Invalid relationship scene plan"
    );
    ensure!(
        plan.sources
            .iter()
            .map(|s| &s.source_id)
            .collect::<BTreeSet<_>>()
            .len()
            == plan.sources.len(),
        "Repeated scene source"
    );
    for input in &plan.sources {
        check_input(input)?;
    }
    let mut status = Status {
        uncovered_pairs: plan.eligible_pairs.saturating_sub(plan.covered_pairs),
        ..Status::default()
    };
    if status.uncovered_pairs > 0 {
        status.reasons.insert("selection_coverage".into(), format!(
            "{} eligible owner connections are outside this bounded scene selection (at most {MAX_SOURCES} sources and {} named counterparts per source)",
            status.uncovered_pairs, MAX_PEOPLE - 1));
    }
    if plan.sources.is_empty() {
        return Ok(status);
    }
    ensure!(
        jobs::ledger_for_policy(store, policy_version)?.is_some(),
        "Relationship scene effort is not frozen"
    );
    jobs::recover_for_policy(store, policy_version)?;
    let Some((worker_pin, model_pin)) = comparison::saved_pins(store)? else {
        status.deferred = plan.sources.len();
        status.fallback = status.deferred;
        status.reasons.insert(
            "provider".into(),
            "No frozen relationship scene model pins".into(),
        );
        return Ok(status);
    };
    let cache = CurrentCache::new(
        plan.sources
            .iter()
            .map(|input| input.source_id.clone())
            .collect(),
    );
    let started_pass = Instant::now();
    let successful: Vec<_> = persistence::list::<jobs::Job>(store, RecordKind::Job)?
        .into_iter()
        .filter(|job| {
            job.status == JobStatus::Success
                && job.input.task == TaskKind::Observe
                && job.input.prompt_version == VERSION
                && job.input.worker_version == worker_pin
                && job.input.model_version == model_pin
        })
        .collect();
    let mut worker = None;
    let mut provider_verified = false;
    for (position, input) in plan.sources.iter().enumerate() {
        let expected = job_input(input, &worker_pin, &model_pin, policy_version)?;
        let id = expected.id()?;
        let outcome = (|| -> Result<bool> {
            ensure!(
                cache.current(store, input)?,
                "Relationship scene is no longer in the owner/named scope"
            );
            // Policy IDs meter work; they do not change the image contract.
            // An earlier pass's unchanged validated scene remains reusable.
            for saved in &successful {
                if fingerprint(&saved.input.selected_input)? == fingerprint(input)? {
                    let previous =
                        job_input(input, &worker_pin, &model_pin, &saved.input.policy_version)?;
                    valid_saved(saved, input, &previous)?;
                    return Ok(true);
                }
            }
            loop {
                let saved = jobs::load(store, &id)?;
                if let Some(saved) = &saved {
                    // A crashed process may have reserved before measuring.
                    ensure!(
                        fingerprint(&saved.input)? == fingerprint(&expected)? && saved.id == id,
                        "Saved scene input mismatch"
                    );
                    if saved.status == JobStatus::Success {
                        valid_saved(saved, input, &expected)?;
                        return Ok(true);
                    }
                    if let Some(raw) = comparison::recorded_response(saved) {
                        let output = valid_saved(saved, input, &expected)
                            .and_then(|_| response(raw, input, &id));
                        let settled = jobs::replay_recorded(
                            store,
                            &id,
                            output.map_err(|e| format!("{e:#}")),
                            true,
                            Some(jobs::FailureKind::Schema),
                            |store, dep| resolve(store, dep, input, &cache),
                            |_, _| Ok(()),
                        )?;
                        if settled.status == JobStatus::Success {
                            return Ok(true);
                        }
                        if settled.status == JobStatus::Pending {
                            continue;
                        }
                        anyhow::bail!(
                            "{}",
                            settled
                                .failure
                                .unwrap_or_else(|| "Recorded scene became inapplicable".into())
                        );
                    }
                    ensure!(
                        saved.status == JobStatus::Pending,
                        "{}",
                        saved
                            .failure
                            .as_deref()
                            .unwrap_or("Relationship scene is terminal")
                    );
                }
                if !provider_verified {
                    ensure!(
                        inference.is_file() && model.join("config.json").is_file(),
                        "Relationship scene model provider unavailable"
                    );
                    ensure!(
                        visual::file_digest(inference)? == worker_pin
                            && digest(&serde_json::to_vec(&visual::fingerprint_model(model)?)?)
                                == model_pin,
                        "Relationship scene worker/model differs from frozen pins"
                    );
                    provider_verified = true;
                }
                let repair = saved
                    .as_ref()
                    .and_then(|j| j.attempts.last())
                    .is_some_and(|a| {
                        matches!(
                            a.failure_kind,
                            Some(jobs::FailureKind::Schema | jobs::FailureKind::Reference)
                        )
                    });
                let job =
                    jobs::reserve_adopting(store, expected.clone(), repair, now()?, |tx, _| {
                        for dep in &expected.dependencies {
                            ensure!(
                                resolve(tx.store(), dep, input, &cache)?.as_deref()
                                    == Some(dep.revision.as_str()),
                                "Relationship scene input changed before reservation"
                            );
                        }
                        Ok(())
                    })?;
                let started = Instant::now();
                let reserved = job.attempts.last().unwrap().reserved_ms;
                let mut failure_kind = jobs::FailureKind::Transport;
                let output = (|| -> Result<Value> {
                    let asset = cache.with(store, |view| {
                        view.assets
                            .get(&input.source_id)
                            .cloned()
                            .context("Missing scene original")
                    })?;
                    let original = inventory::extract(store, &asset)?;
                    ensure!(
                        cache.current(store, input)?,
                        "Relationship scene scope changed during source extraction"
                    );
                    if worker.is_none() {
                        worker = Some(Worker::start_bounded(
                            inference,
                            &["--model".into(), model.to_string_lossy().into_owned()],
                            left(started, reserved)?
                                .min(Duration::from_millis(policy::STARTUP_DEADLINE_MS)),
                        )?);
                    }
                    let mut request = request(input, &id, original.path())?;
                    if repair {
                        request["prompt"] = json!(format!(
                            "{}\nRepair: use only supplied face aliases; describe visible appearance/actions, without exact ages or relationship words for any person. Return every required field.",
                            request["prompt"].as_str().unwrap()
                        ));
                    }
                    // Repairs have a slightly different prompt: always measure
                    // them, but preserve the original successful preparation.
                    if let Some(prepared) = job.prepared.as_ref().filter(|_| !repair) {
                        measurement(prepared, &id)?;
                    } else {
                        let measured = worker.as_mut().unwrap().request_bounded(
                            &json!({"measure":[request.clone()]}),
                            left(started, reserved)?,
                        )?;
                        failure_kind = jobs::FailureKind::Oversize;
                        ensure!(
                            measured["measurements"]
                                .as_array()
                                .is_some_and(|r| r.len() == 1),
                            "Missing scene tokenizer measurement"
                        );
                        let m = &measured["measurements"][0];
                        measurement(m, &id)?;
                        if job.prepared.is_none() {
                            jobs::save_prepared(store, &id, m.clone())?;
                        }
                    }
                    failure_kind = jobs::FailureKind::Reference;
                    ensure!(
                        cache.current(store, input)?,
                        "Relationship scene scope changed during startup"
                    );
                    ensure!(
                        comparison::saved_pins(store)?.as_ref()
                            == Some(&(worker_pin.clone(), model_pin.clone())),
                        "Relationship scene pins changed during startup"
                    );
                    failure_kind = jobs::FailureKind::Transport;
                    let raw = worker
                        .as_mut()
                        .unwrap()
                        .request_bounded(&json!({"batch":[request]}), left(started, reserved)?)?;
                    jobs::record_response(store, &id, raw.clone())?;
                    failure_kind = jobs::FailureKind::Schema;
                    response(&raw, input, &id)
                })();
                if output.is_err() {
                    worker = None;
                }
                let retryable = matches!(
                    failure_kind,
                    jobs::FailureKind::Transport
                        | jobs::FailureKind::Schema
                        | jobs::FailureKind::Reference
                );
                let settled = jobs::settle_classified(
                    store,
                    &id,
                    started.elapsed().as_millis() as u64,
                    output.map_err(|e| format!("{e:#}")),
                    retryable,
                    Some(failure_kind),
                    |store, dep| resolve(store, dep, input, &cache),
                )?;
                match settled.status {
                    JobStatus::Success => return Ok(false),
                    JobStatus::Pending => continue,
                    _ => anyhow::bail!(
                        "{}",
                        settled
                            .failure
                            .unwrap_or_else(|| "Relationship scene became inapplicable".into())
                    ),
                }
            }
        })();
        match outcome {
            Ok(true) => status.reused += 1,
            Ok(false) => status.completed += 1,
            Err(error) => {
                if jobs::load(store, &id)?.is_some_and(|j| {
                    matches!(j.status, JobStatus::Failed | JobStatus::Inapplicable)
                }) {
                    status.failed += 1
                } else {
                    status.deferred += 1
                }
                status
                    .reasons
                    .insert(input.source_id.clone(), format!("{error:#}"));
            }
        }
        let before = (store.revision_token().ok(), store.schema_versions().ok());
        progress(Progress {
            stage: "Relationship scene observations".into(),
            completed: position + 1,
            total: plan.sources.len(),
            reused: status.reused,
            failed: status.failed + status.deferred,
            elapsed_seconds: started_pass.elapsed().as_secs_f64(),
        });
        let after = (store.revision_token().ok(), store.schema_versions().ok());
        if before.0.is_none() || before.1.is_none() || before != after {
            cache.clear();
        }
    }
    status.fallback = status.failed + status.deferred;
    Ok(status)
}

pub fn augment(store: &Store, index: &mut EvidenceIndex) -> Result<usize> {
    let Some(pins) = comparison::saved_pins(store)? else {
        return Ok(0);
    };
    let successful: Vec<_> = persistence::list::<jobs::Job>(store, RecordKind::Job)?
        .into_iter()
        .filter(|job| {
            job.status == JobStatus::Success
                && job.input.task == TaskKind::Observe
                && job.input.prompt_version == VERSION
        })
        .collect();
    if successful.is_empty() {
        return Ok(0);
    }
    let unit = units(index);
    let selected: BTreeSet<_> = successful
        .iter()
        .filter_map(|job| job.input.source_id.clone())
        .collect();
    let copies = index::source_copy_units(store, &selected)?;
    let current = CurrentInputs::load(store, &selected)?;
    let mut added = 0;
    let mut seen = BTreeSet::new();
    for job in successful {
        let input: SceneInput = serde_json::from_value(job.input.selected_input.clone())?;
        let expected = job_input(&input, &pins.0, &pins.1, &job.input.policy_version)?;
        if job.id != expected.id()?
            || fingerprint(&job.input)? != fingerprint(&expected)?
            || !current_in(&current, &input)?
        {
            continue;
        }
        valid_saved(&job, &input, &expected)?;
        if !index
            .scope
            .as_ref()
            .and_then(|s| s.owner.as_ref())
            .is_some_and(|o| o.semantic_key() == input.owner.semantic_key())
            || input
                .faces
                .values()
                .any(|f| !scope::eligible(index, &f.subject))
        {
            continue;
        }
        let Some(body) = job.response.as_ref() else {
            continue;
        };
        ensure!(
            job.result_revision.as_deref()
                == Some(fingerprint(&(&job.id, body, &job.input.dependencies))?.as_str()),
            "Saved relationship scene result digest mismatch"
        );
        let output = validate(body, &input)?;
        if !seen.insert(fingerprint(&input)?) {
            continue;
        }
        let Some(asset) = index.sources.get(&input.source_id).cloned() else {
            continue;
        };
        for person in output.people {
            if matches!(person.life_stage, LifeStage::Unclear)
                && [
                    &person.description,
                    &person.clothing,
                    &person.action,
                    &person.expression,
                    &person.interaction,
                ]
                .iter()
                .all(|s| s.trim().is_empty())
            {
                continue;
            }
            let actor = &input.faces[&person.face_id];
            let Some(entity) = index.entities.get(&actor.subject.id) else {
                continue;
            };
            let subject = entity.subject.clone();
            let other = person
                .with_face_id
                .as_ref()
                .and_then(|a| index.entities.get(&input.faces[a].subject.id))
                .map(|e| e.subject.clone());
            let description = format!(
                "{STAGE_PREFIX}{}{STAGE_SUFFIX} {}",
                person.life_stage.label(),
                person.description
            )
            .trim()
            .to_owned();
            let scene = format!(
                "Visually estimated people count: {}. {}",
                output
                    .physical_people_count
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "unclear".into()),
                output.scene
            )
            .trim()
            .to_owned();
            let mut row = index::row(
                &asset,
                EvidenceFeature::PersonAppearance {
                    subject: subject.clone(),
                    description,
                    clothing: person.clothing,
                    action: person.action,
                    expression: person.expression,
                    interaction: person.interaction,
                    with_subject: other.clone(),
                    scene,
                },
                VERSION,
                &unit,
                BindingReliability::SourceBound,
            );
            row.copy_units = BTreeSet::from([copies[&asset.id].clone()]);
            row.sources[0].region_id = Some(actor.face_id.clone());
            row.sources[0].bbox = Some(actor.bbox);
            for target in std::iter::once(&subject).chain(other.iter()) {
                row.dependencies.insert(Dependency {
                    id: target.id.clone(),
                    revision: index.entities[&target.id].entity_revision.clone(),
                    kind: DependencyKind::Entity,
                });
            }
            if let Some(alias) = person.with_face_id {
                let target = &input.faces[&alias];
                row.sources.push(SourceRegion {
                    source_id: asset.id.clone(),
                    region_id: Some(target.face_id.clone()),
                    bbox: Some(target.bbox),
                    utf8_span: None,
                });
            }
            row.dependencies.insert(Dependency {
                id: job.id.clone(),
                revision: job
                    .result_revision
                    .clone()
                    .context("Successful scene missing result revision")?,
                kind: DependencyKind::Observed,
            });
            index.insert(row)?;
            added += 1;
        }
    }
    Ok(added)
}

#[cfg(test)]
mod crop_tests {
    use super::*;

    #[test]
    fn small_groups_are_cropped_with_room_for_bodies_and_boxes_follow_the_crop() {
        let faces = [[0.40, 0.20, 0.05, 0.06], [0.50, 0.22, 0.05, 0.06]];
        let crop = people_crop(faces.into_iter()).unwrap();
        // At least half of each side stays visible and the crop holds both bodies.
        assert!(crop[2] >= 0.5 && crop[3] >= 0.5);
        assert!(crop[0] <= 0.35 && crop[0] + crop[2] >= 0.6);
        assert!(crop[1] <= 0.17 && crop[1] + crop[3] >= 0.58);
        let inside = within(faces[0], crop);
        assert!((inside[0] - (0.40 - crop[0]) / crop[2]).abs() < 0.001);
        assert!(inside.iter().all(|n| (0.0..=1.0).contains(n)));
        // A group spread across the frame keeps the whole photo.
        assert_eq!(
            people_crop([[0.05, 0.1, 0.1, 0.12], [0.8, 0.1, 0.1, 0.12]].into_iter()),
            None
        );
    }
}
