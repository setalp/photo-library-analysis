//! Question-directed retrieval over saved signals. Selection never invokes a
//! model; every dispatched probe/observation shares the frozen run allowance.
use super::{
    index::EvidenceIndex,
    jobs::{self, JobInput, JobStatus, TaskKind, Tranche},
    persistence::{self, RecordKind},
    *,
};
use crate::{
    evidence, evidence_units, inventory,
    model::{Progress, digest},
    scouting,
    store::Store,
    visual,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const VERSION: &str = "question-discovery-v1";
const SELECTION_POLICY: &str = "question-selection-v2";
#[cfg(test)]
mod tests;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Question {
    pub prediction_id: String,
    pub revision: String,
    pub domain: String,
    pub subjects: BTreeSet<String>,
    pub evidence_sources: BTreeSet<String>,
    pub competing_roles: Vec<Predicate>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub selection_policy: String,
    pub id: String,
    pub input_revision: String,
    pub tranche: Tranche,
    pub questions: Vec<Question>,
    pub reasons: BTreeMap<String, Vec<String>>,
    pub independent_before: BTreeSet<String>,
    pub state: String,
    pub completed_sources: BTreeSet<String>,
    pub failures: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_revision: Option<String>,
}

pub fn records(store: &Store) -> Result<BTreeMap<String, Value>> {
    let excluded = evidence::excluded(store)?;
    let mut out = BTreeMap::new();
    for job in persistence::list::<jobs::Job>(store, RecordKind::Job)? {
        if job.input.task == TaskKind::Observe
            && job.input.prompt_version == VERSION
            && job.status == JobStatus::Success
            && let (Some(source), Some(response)) = (job.input.source_id, job.response)
            && !excluded.contains(&source)
        {
            ensure!(
                out.insert(source, response).is_none(),
                "Multiple active dossier observations for one source"
            );
        }
    }
    Ok(out)
}
/// Durable gaps survive a later invocation that dispatches no new tranche.
pub fn provider_state(store: &Store) -> Result<ProviderState> {
    let plans = persistence::list::<Plan>(store, RecordKind::Followup)?;
    let gaps: usize = plans.iter().map(|p| p.failures.len()).sum();
    let unfinished = plans.iter().filter(|p| p.state == "pending").count();
    Ok(if gaps > 0 || unfinished > 0 {
        ProviderState::Partial {
            version: VERSION.into(),
            reason: format!("{gaps} saved follow-up gaps; {unfinished} unfinished tranches"),
        }
    } else {
        ProviderState::Available {
            version: VERSION.into(),
        }
    })
}
pub fn independent_signals(store: &Store, index: &EvidenceIndex) -> Result<BTreeSet<String>> {
    if index
        .scope
        .as_ref()
        .is_some_and(|scope| scope.owner.is_none())
    {
        return Ok(BTreeSet::new());
    }
    let inventory = crate::model::Inventory {
        format: crate::model::FORMAT.into(),
        run_id: String::new(),
        snapshot: String::new(),
        complete: true,
        coverage: Default::default(),
        assets: index.sources.values().cloned().collect(),
        issues: vec![],
    };
    let units = evidence_units::build(&inventory);
    let copies = super::index::source_copy_units(store, &index.sources.keys().cloned().collect())?;
    let mut roots = super::roots::Roots::default();
    for source in index.sources.keys() {
        let episode = units
            .source_units
            .get(source)
            .map(|u| u.episode_id.clone())
            .unwrap_or_else(|| format!("source-{source}"));
        roots.join(
            &format!("source/{source}"),
            &format!("copy/{}", copies[source]),
        );
        roots.join(&format!("source/{source}"), &format!("episode/{episode}"));
    }
    let components: BTreeMap<_, _> = index
        .sources
        .keys()
        .map(|s| (s.clone(), roots.label(&format!("source/{s}"))))
        .collect();
    let mut periods = BTreeMap::<String, BTreeSet<String>>::new();
    for asset in index
        .sources
        .values()
        .filter(|a| !a.date_conflict && scope::allows_source(index, &a.id))
    {
        if let Some(day) = &asset.capture_day {
            periods
                .entry(components[&asset.id].clone())
                .or_default()
                .insert(day.clone());
        }
    }
    let mut out = BTreeSet::new();
    for row in index.evidence.values() {
        // Group membership is a library count, not something seen in a photo.
        if matches!(
            row.feature,
            EvidenceFeature::Context {
                feature: ContextFeature::LibraryCircle,
                ..
            }
        ) {
            continue;
        }
        if !row
            .root_sources
            .iter()
            .any(|source| scope::allows_source(index, source))
        {
            continue;
        }
        let personal = |subject: &&SubjectRef| {
            matches!(
                subject.kind,
                SubjectKind::Person | SubjectKind::DocumentSubject | SubjectKind::Animal
            )
        };
        if !matches!(row.feature, EvidenceFeature::Context { .. })
            && scope::subjects(&row.feature)
                .into_iter()
                .filter(personal)
                .any(|subject| !scope::eligible(index, subject))
        {
            continue;
        }
        let feature = match &row.feature {
            EvidenceFeature::Context {
                feature,
                subjects,
                polarity,
            } => {
                let eligible: Vec<_> = subjects
                    .iter()
                    .filter(|subject| !personal(subject) || scope::eligible(index, subject))
                    .collect();
                if eligible.is_empty()
                    || (subjects.iter().any(|subject| personal(&subject))
                        && !eligible.iter().any(personal))
                    || (index.scope.is_some()
                        && eligible.len() < 2
                        && matches!(
                            feature,
                            ContextFeature::Copresence
                                | ContextFeature::DomesticRoutine
                                | ContextFeature::PairedTravel
                                | ContextFeature::Celebration
                                | ContextFeature::ProfessionalInteraction
                                | ContextFeature::EducationalInteraction
                                | ContextFeature::SocialInteraction
                                | ContextFeature::Caregiving
                                | ContextFeature::IdentityCorroboration
                                | ContextFeature::AnimalInteraction
                        ))
                {
                    continue;
                }
                json!([
                    feature,
                    polarity,
                    eligible
                        .into_iter()
                        .map(SubjectRef::semantic_key)
                        .collect::<Vec<_>>()
                ])
            }
            EvidenceFeature::Statement {
                predicate,
                subject,
                object,
                polarity,
                literal,
                speaker,
            } => json!([
                predicate,
                subject.semantic_key(),
                object.as_ref().map(SubjectRef::semantic_key),
                polarity,
                literal,
                speaker.as_ref().map(SubjectRef::semantic_key)
            ]),
            EvidenceFeature::LiteralField {
                field,
                literal,
                normalized,
                subject,
                document_role,
            } => json!([
                "literal",
                field,
                literal,
                normalized,
                subject.semantic_key(),
                document_role
            ]),
            EvidenceFeature::Date {
                role,
                value,
                subject,
            } => json!([
                "date",
                role,
                value,
                subject.as_ref().map(SubjectRef::semantic_key)
            ]),
            EvidenceFeature::PersonAppearance { .. } => serde_json::to_value(&row.feature)?,
            EvidenceFeature::SourceText { .. } | EvidenceFeature::UserAssertion { .. } => continue,
        };
        for component in row
            .root_sources
            .iter()
            .filter(|source| scope::allows_source(index, source))
            .filter_map(|s| components.get(s))
            .collect::<BTreeSet<_>>()
        {
            let dates = periods.get(component);
            out.insert(fingerprint(&(
                component,
                dates.and_then(BTreeSet::first),
                dates.and_then(BTreeSet::last),
                &feature,
            ))?);
        }
    }
    Ok(out)
}
/// Deterministic, bounded retrieval over the frozen eligible set. Broad slots
/// prefer unrepresented episodes; targeted slots include contrary/new settings.
pub fn select(
    store: &Store,
    index: &EvidenceIndex,
    predictions: &[Prediction],
) -> Result<Option<Plan>> {
    let mut budget = jobs::ledger(store)?.context("Missing dossier effort")?;
    let scope_revision = scope::identity_revision(index)?;
    if let Some(active) = &budget.active_tranche {
        let mut plan: Plan = persistence::read(store, RecordKind::Followup, &active.id)?
            .context("Missing active discovery selection")?;
        if plan.scope_revision == scope_revision {
            return Ok(Some(plan));
        }
        plan.state = "superseded_scope".into();
        store.write(|tx| persistence::runtime(tx, RecordKind::Followup, &plan.id, &plan))?;
        budget = jobs::checkpoint(store, &plan.id, &index.revision, true, Some(false))?;
    }
    if index.scope.as_ref().is_some_and(|s| s.owner.is_none()) {
        return Ok(None);
    }
    if !budget.initial_complete
        || budget.round >= budget.policy.discovery_rounds
        || budget.no_gain_rounds >= 2
        || budget.followup_charged_ms >= budget.policy.followup_runtime_ms
        || budget.visual_sources.len() >= budget.policy.additional_sources
    {
        return Ok(None);
    }
    let questions: Vec<_> = predictions
        .iter()
        .filter(|p| scope::allows_prediction(index, p))
        .filter(|p| {
            p.candidates.iter().any(|c| !c.opposition.is_empty())
                || p.candidates.iter().filter(|c| c.leading).count() != 1
                || p.candidates
                    .iter()
                    .filter(|c| c.leading)
                    .any(|c| c.evidence_tier < 3 || c.binding != BindingReliability::SourceBound)
        })
        .map(|p| Question {
            prediction_id: p.id.clone(),
            revision: p.revision.clone(),
            domain: p.domain.clone(),
            subjects: p.subjects.iter().map(|s| s.id.clone()).collect(),
            evidence_sources: p.period.source_ids.clone(),
            competing_roles: p.candidates.iter().map(|c| c.predicate).collect(),
        })
        .take(96)
        .collect();
    let inventory = evidence::active_inventory(store)?;
    let units = evidence_units::build(&inventory);
    let mut observed = visual::records(store)?;
    observed.extend(records(store)?);
    let mut people = BTreeMap::<String, BTreeSet<String>>::new();
    let groups = scouting::people(store)?;
    // A Google Photos people tag matching a group's review name (or the name its
    // own tags suggest) also counts as membership, for retrieval only: tags
    // cover photos that face scouting never scanned.
    let suggested = scouting::tag_suggestions(store, &groups)?;
    let mut by_name = BTreeMap::<String, BTreeSet<String>>::new();
    for person in &groups {
        for name in person.label.iter().chain(suggested.get(&person.id)) {
            let key = name.trim().to_lowercase();
            if !key.is_empty() {
                by_name.entry(key).or_default().insert(person.id.clone());
            }
        }
    }
    for asset in &inventory.assets {
        for value in asset
            .metadata
            .values
            .iter()
            .filter(|v| v.field == "people_tag")
        {
            if let Some(ids) = value
                .value
                .as_str()
                .and_then(|name| by_name.get(&name.trim().to_lowercase()))
            {
                people
                    .entry(asset.id.clone())
                    .or_default()
                    .extend(ids.iter().cloned());
            }
        }
    }
    for person in groups {
        for face in person.faces {
            people
                .entry(face.asset)
                .or_default()
                .insert(person.id.clone());
        }
    }
    let owner = index
        .scope
        .as_ref()
        .and_then(|s| s.owner.as_ref())
        .map(|s| s.id.as_str());
    // With no broad reserve (a focused sample), the first pass already holds
    // each named person's best photos with the owner. A follow-up then only
    // fetches photos of the owner with a named person in an open relationship
    // question who still has fewer analysed photos with the owner than the
    // first pass gives each person (some failed, were excluded, or the share
    // ran out); otherwise discovery ends without a round.
    let gaps: Option<BTreeSet<String>> = (budget.policy.broad_reserve == 0).then(|| {
        owner.map_or_else(BTreeSet::new, |owner| {
            pair_gaps(
                &questions,
                observed.keys(),
                &people,
                owner,
                &pair_ranks(index, owner),
            )
        })
    });
    let represented: BTreeSet<_> = observed
        .keys()
        .filter_map(|s| units.source_units.get(s).map(|u| u.episode_id.clone()))
        .collect();
    let ocr = scouting::records(store, "ocr")?;
    let animals: BTreeSet<_> = crate::animals::detections(store)?
        .into_iter()
        .map(|a| a.source_id)
        .collect();
    let mut ranked = Vec::new();
    for asset in index.sources.values().filter(|a| {
        budget.policy.eligible_sources.contains(&a.id)
            && scope::allows_source(index, &a.id)
            && !budget.visual_sources.contains(&a.id)
            && !observed.contains_key(&a.id)
            && gaps.as_ref().is_none_or(|gaps| {
                people.get(&a.id).is_some_and(|present| {
                    owner.is_some_and(|o| present.contains(o)) && !present.is_disjoint(gaps)
                })
            })
    }) {
        let mut reasons = Vec::new();
        let episode = units
            .source_units
            .get(&asset.id)
            .map(|u| u.episode_id.clone())
            .unwrap_or_else(|| asset.id.clone());
        let uncovered = !represented.contains(&episode);
        if uncovered {
            reasons.push("Uncovered episode or period; competing/broad coverage".into());
        }
        let matched: usize = questions
            .iter()
            .map(|q| question_match(q, people.get(&asset.id), owner))
            .sum();
        if matched > 0 {
            reasons.push(format!(
                "Existing subject membership has retrieval priority {matched} for unresolved questions; paired relationship subjects rank before counterpart-only sources"
            ));
        }
        let text = ocr
            .get(&asset.id)
            .is_some_and(|v| v["ocr"].as_array().is_some_and(|a| !a.is_empty()));
        if text {
            reasons
                .push("Saved text may distinguish attribution, dates or organization roles".into());
        }
        if animals.contains(&asset.id) {
            reasons
                .push("Animal appearance provides a competing household/visiting context".into());
        }
        if reasons.is_empty() {
            reasons.push("Broad metadata coverage beyond current hypotheses".into());
        }
        // Source ID is a deterministic tie-breaker, not a confidence measurement.
        let score = matched.min(8) * 8
            + usize::from(uncovered) * 5
            + usize::from(text) * 3
            + usize::from(animals.contains(&asset.id)) * 3;
        ranked.push((asset.id.clone(), episode, uncovered, score, reasons));
    }
    if ranked.is_empty() {
        return Ok(None);
    }
    let count = policy::TRANCHE
        .min(budget.policy.additional_sources - budget.visual_sources.len())
        .min(ranked.len());
    let broad_needed = budget
        .policy
        .broad_reserve
        .saturating_sub(budget.broad_sources.len())
        .min(count);
    let mut sources = BTreeSet::new();
    let mut broad = BTreeSet::new();
    let mut reasons = BTreeMap::new();
    let mut episodes = BTreeSet::new();
    ranked.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0)));
    for diverse in [true, false] {
        for (source, episode, _, _, why) in &ranked {
            if broad.len() >= broad_needed {
                break;
            }
            if sources.contains(source) || (diverse && episodes.contains(episode)) {
                continue;
            }
            sources.insert(source.clone());
            broad.insert(source.clone());
            episodes.insert(episode.clone());
            reasons.insert(source.clone(), why.clone());
        }
    }
    ranked.sort_by(|a, b| b.3.cmp(&a.3).then(a.0.cmp(&b.0)));
    for diverse in [true, false] {
        for (source, episode, _, _, why) in &ranked {
            if sources.len() >= count {
                break;
            }
            if sources.contains(source) || (diverse && episodes.contains(episode)) {
                continue;
            }
            sources.insert(source.clone());
            episodes.insert(episode.clone());
            reasons.insert(source.clone(), why.clone());
        }
    }
    let id = format!("dossier-tranche-{}", budget.round + 1);
    let tranche = Tranche {
        id: id.clone(),
        sources,
        broad_sources: broad,
        broad_exhausted: false,
    };
    let plan = Plan {
        schema_version: VERSION.into(),
        selection_policy: SELECTION_POLICY.into(),
        id: id.clone(),
        input_revision: index.revision.clone(),
        tranche: tranche.clone(),
        questions,
        reasons,
        independent_before: independent_signals(store, index)?,
        state: "pending".into(),
        completed_sources: BTreeSet::new(),
        failures: BTreeMap::new(),
        scope_revision,
    };
    // Saving the plan first is safe: no dispatch is permitted until authorization.
    store.write(|tx| persistence::runtime(tx, RecordKind::Followup, &id, &plan))?;
    jobs::authorize_tranche(store, tranche)?;
    Ok(Some(plan))
}
/// Named people by photos shared with the owner across the scanned library,
/// most first: the order the first pass and the pair-photo guess use.
fn pair_ranks(index: &EvidenceIndex, owner: &str) -> Vec<String> {
    let empty = BTreeSet::new();
    let own = index.appearances.get(owner).unwrap_or(&empty);
    let mut ranked: Vec<_> = index
        .scope
        .iter()
        .flat_map(|scope| &scope.named_subject_ids)
        .filter(|id| id.as_str() != owner)
        .map(|id| {
            let shared = index
                .appearances
                .get(id)
                .map_or(0, |photos| photos.intersection(own).count());
            (std::cmp::Reverse(shared), id.clone())
        })
        .collect();
    ranked.sort();
    ranked.into_iter().map(|(_, id)| id).collect()
}
/// Named people in an open relationship question with the owner who have
/// fewer analysed photos with the owner than a focused first pass gives
/// someone of their rank (`ranks`, most photographed first): the only people
/// a focused sample's follow-up fetches photos of.
fn pair_gaps<'a>(
    questions: &[Question],
    observed: impl Iterator<Item = &'a String>,
    people: &BTreeMap<String, BTreeSet<String>>,
    owner: &str,
    ranks: &[String],
) -> BTreeSet<String> {
    let mut analysed = BTreeMap::<&str, usize>::new();
    for present in observed
        .filter_map(|source| people.get(source))
        .filter(|present| present.contains(owner))
    {
        for id in present {
            *analysed.entry(id.as_str()).or_default() += 1;
        }
    }
    let quota = |id: &str| {
        ranks
            .iter()
            .position(|r| r == id)
            .map_or(crate::sampling::PAIR_TAIL, crate::sampling::pair_quota)
    };
    questions
        .iter()
        .filter(|q| q.domain == "relationships" && q.subjects.contains(owner))
        .flat_map(|q| &q.subjects)
        .filter(|id| {
            id.as_str() != owner && analysed.get(id.as_str()).copied().unwrap_or(0) < quota(id)
        })
        .cloned()
        .collect()
}
/// Retrieval only: a native membership is not evidence of a relationship or
/// physical presence. Owner-only photos must not match every named connection.
fn question_match(
    question: &Question,
    present: Option<&BTreeSet<String>>,
    owner: Option<&str>,
) -> usize {
    let Some(present) = present else {
        return 0;
    };
    if question.domain != "relationships" {
        return usize::from(!present.is_disjoint(&question.subjects));
    }
    if question.subjects.len() >= 2 && question.subjects.is_subset(present) {
        return 3;
    }
    usize::from(
        question
            .subjects
            .iter()
            .any(|id| Some(id.as_str()) != owner && present.contains(id)),
    )
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64)
}
fn left(start: Instant, reserved: u64) -> Result<Duration> {
    let remaining = reserved.saturating_sub(start.elapsed().as_millis() as u64);
    ensure!(remaining > 0, "Discovery operation deadline exhausted");
    Ok(Duration::from_millis(remaining))
}
fn source_current(
    store: &Store,
    dependency: &Dependency,
    expected_scope: Option<&str>,
) -> Result<Option<String>> {
    if evidence::excluded(store)?.contains(&dependency.id) {
        return Ok(None);
    }
    let source = store
        .inventory()?
        .assets
        .iter()
        .find(|a| a.id == dependency.id)
        .map(|a| a.id.clone());
    if source.is_none() || expected_scope.is_none() {
        return Ok(source);
    }
    Ok((identity(store)?.as_deref() == expected_scope).then_some(dependency.id.clone()))
}
/// The owner and named people now. Selection picked each source from the
/// complete evidence under this identity, so an unchanged identity keeps the
/// selection valid; re-deriving relevance from a partial index here would
/// reject sources that only the complete evidence connects to a named person.
fn identity(store: &Store) -> Result<Option<String>> {
    let mut current = index::build(store)?;
    scope::configure(store, &mut current, &[])?;
    scope::identity_revision(&current)
}
fn require_scope(store: &Store, source: &str, expected_scope: Option<&str>) -> Result<()> {
    if expected_scope.is_some() {
        ensure!(
            source_current(
                store,
                &Dependency {
                    id: source.into(),
                    revision: source.into(),
                    kind: DependencyKind::Observed,
                },
                expected_scope
            )?
            .is_some(),
            "Dossier selection changed; source is no longer eligible"
        );
    }
    Ok(())
}
fn job_input(
    task: TaskKind,
    source: &str,
    selected_input: Value,
    worker: &str,
    model: &str,
    stages: BTreeSet<String>,
) -> JobInput {
    JobInput {
        task,
        selected_input,
        dependencies: BTreeSet::from([Dependency {
            id: source.into(),
            revision: source.into(),
            kind: DependencyKind::Observed,
        }]),
        source_id: Some(source.into()),
        stages,
        aliases: BTreeMap::new(),
        worker_version: worker.into(),
        model_version: model.into(),
        prompt_version: VERSION.into(),
        policy_version: policy::EFFORT.into(),
    }
}
fn observe(
    store: &Store,
    source: &str,
    inference: &Path,
    model: &Path,
    config: &visual::Config,
    worker: &mut Option<Worker>,
    expected_scope: Option<&str>,
) -> Result<()> {
    let asset = store
        .inventory()?
        .assets
        .into_iter()
        .find(|a| a.id == source)
        .context("Missing follow-up source")?;
    let faces: Vec<_> = scouting::faces(store)?
        .into_iter()
        .filter(|f| f.asset == source)
        .collect();
    let ocr = crate::verification::records(store)?
        .remove(source)
        .unwrap_or_else(|| json!({"ocr":[]}));
    let mut context = crate::workflow::image_context(store, &faces, &ocr)?;
    crate::animals::scene::context(store, source, &mut context)?;
    crate::workflow::add_owner_context(&mut context, Some(&asset));
    crate::workflow::add_capture_context(&mut context, Some(&asset));
    let prompt = crate::workflow::observation_prompt(&context)?;
    let schema = crate::workflow::observation_schema(&context)?;
    let input = job_input(
        TaskKind::Observe,
        source,
        json!({"source":source,"context":context,"prompt":prompt,"schema":schema}),
        &config.worker_digest,
        &config.model_digest,
        BTreeSet::new(),
    );
    let id = input.id()?;
    loop {
        if let Some(saved) = jobs::load(store, &id)? {
            if saved.status == JobStatus::Success {
                require_scope(store, source, expected_scope)?;
                return Ok(());
            }
            if let Some(raw) = interrupted_response(&saved) {
                let settled = jobs::replay_recorded(
                    store,
                    &id,
                    validate_observe_response(store, &id, &raw, &context)
                        .map_err(|e| format!("{e:#}")),
                    true,
                    Some(jobs::FailureKind::Schema),
                    |store, dependency| source_current(store, dependency, expected_scope),
                    |_, _| Ok(()),
                )?;
                if settled.status == JobStatus::Success {
                    return Ok(());
                }
                if settled.status == JobStatus::Pending {
                    continue;
                }
                anyhow::bail!(
                    "{}",
                    settled
                        .failure
                        .unwrap_or_else(|| "Recorded observation is inapplicable".into())
                );
            }
            ensure!(
                saved.status == JobStatus::Pending,
                "Follow-up observation terminal: {}",
                saved.failure.unwrap_or_default()
            );
        }
        ensure!(
            inference.is_file() && model.join("config.json").is_file(),
            "Follow-up model provider unavailable"
        );
        ensure!(
            visual::file_digest(inference)? == config.worker_digest
                && digest(&serde_json::to_vec(&visual::fingerprint_model(model)?)?)
                    == config.model_digest,
            "Follow-up worker/model differs from frozen pins"
        );
        let job = jobs::reserve_adopting(store, input.clone(), false, now()?, |tx, _| {
            require_scope(tx.store(), source, expected_scope)
        })?;
        let started = Instant::now();
        let reserved = job.attempts.last().unwrap().reserved_ms;
        let result = (|| -> Result<Value> {
            let original = inventory::extract(store, &asset)?;
            if worker.is_none() {
                *worker = Some(Worker::start_bounded(
                    inference,
                    &["--model".into(), model.to_string_lossy().into_owned()],
                    left(started, reserved)?
                        .min(Duration::from_millis(policy::STARTUP_DEADLINE_MS)),
                )?);
            }
            // Same text as the job's frozen prompt, with shared instructions first.
            let request = crate::visual::observation_request(
                &id,
                original.path(),
                &context,
                &schema,
                config.max_tokens,
            )?;
            if job.prepared.is_none() {
                let measurement = worker.as_mut().unwrap().request_bounded(
                    &json!({"measure":[request.clone()]}),
                    left(started, reserved)?,
                )?;
                let m = &measurement["measurements"][0];
                ensure!(
                    m["id"] == id
                        && m["error"].is_null()
                        && m["input_tokens"]
                            .as_i64()
                            .is_some_and(|n| n > 0 && n <= config.max_input_tokens),
                    "Invalid or oversized follow-up measurement"
                );
                jobs::save_prepared(store, &id, m.clone())?;
            }
            require_scope(store, source, expected_scope)?;
            let response = worker
                .as_mut()
                .unwrap()
                .request_bounded(&json!({"batch":[request]}), left(started, reserved)?)?;
            jobs::record_response(store, &id, response.clone())?;
            validate_observe_response(store, &id, &response, &context)
        })();
        if result.is_err() {
            *worker = None;
        }
        let settled = jobs::settle(
            store,
            &id,
            started.elapsed().as_millis() as u64,
            result.map_err(|e| format!("{e:#}")),
            true,
            |store, dependency| source_current(store, dependency, expected_scope),
        )?;
        match settled.status {
            JobStatus::Success => return Ok(()),
            JobStatus::Pending => continue,
            _ => anyhow::bail!(
                "{}",
                settled
                    .failure
                    .unwrap_or_else(|| "Follow-up source became inapplicable".into())
            ),
        }
    }
}

fn interrupted_response(job: &jobs::Job) -> Option<Value> {
    if !matches!(job.status, JobStatus::Pending | JobStatus::Failed) {
        return None;
    }
    let attempt = job.attempts.last()?;
    (attempt.failure_kind == Some(jobs::FailureKind::Interrupted))
        .then(|| attempt.raw_response.clone())
        .flatten()
}
fn validate_observe_response(
    store: &Store,
    id: &str,
    response: &Value,
    context: &Value,
) -> Result<Value> {
    ensure!(
        response["results"]
            .as_array()
            .is_some_and(|r| r.len() == 1 && r[0]["id"] == id),
        "Incorrect follow-up attribution"
    );
    let row = &response["results"][0];
    ensure!(
        row["error"].is_null(),
        "Follow-up worker failed: {}",
        row["error"]
    );
    Ok(serde_json::to_value(
        crate::workflow::validate_observation(store, &row["body"], context)?,
    )?)
}

/// Executes exactly the saved tranche; a second invocation reuses successful
/// jobs. Per-source failures remain visible and do not halt independent sources.
pub fn run_tranche(
    store: &Store,
    plan: &mut Plan,
    native: &Path,
    inference: &Path,
    model: &Path,
    mut progress: impl FnMut(Progress),
) -> Result<()> {
    let config: visual::Config = store
        .get_json("visual_config")?
        .context("Missing frozen observation configuration")?;
    let mut worker = None;
    let start = Instant::now();
    let reused = plan.completed_sources.len();
    let mut report = |plan: &Plan| {
        let mut event = Progress::step(
            "Dossier follow-up",
            plan.completed_sources.len(),
            plan.tranche.sources.len(),
            start,
        );
        event.reused = reused;
        event.failed = plan
            .completed_sources
            .iter()
            .filter(|source| {
                plan.failures.contains_key(*source)
                    || plan.failures.contains_key(&format!("{source}/native"))
            })
            .count();
        progress(event);
    };
    report(plan);
    for source in plan.tranche.sources.clone() {
        if plan.completed_sources.contains(&source) {
            continue;
        }
        if plan.scope_revision.is_some() && identity(store)? != plan.scope_revision {
            plan.failures.insert(
                source.clone(),
                "Dossier selection changed; source was not dispatched".into(),
            );
            plan.completed_sources.insert(source);
            report(plan);
            continue;
        }
        if evidence::excluded(store)?.contains(&source) {
            plan.failures
                .insert(source.clone(), "Source excluded after selection".into());
            plan.completed_sources.insert(source);
            report(plan);
            continue;
        }
        // Optional native refinement is independently budgeted and stage-cached.
        match probe(store, &source, native, plan.scope_revision.as_deref()) {
            Ok(()) => {
                plan.failures.remove(&format!("{source}/native"));
            }
            Err(error) => {
                plan.failures
                    .insert(format!("{source}/native"), format!("{error:#}"));
            }
        }
        // Native preparation can outlive a feedback edit. Do not start the model
        // on the strength of the earlier selection check.
        let result = require_scope(store, &source, plan.scope_revision.as_deref()).and_then(|_| {
            observe(
                store,
                &source,
                inference,
                model,
                &config,
                &mut worker,
                plan.scope_revision.as_deref(),
            )
        });
        match result {
            Ok(()) => {
                plan.failures.remove(&source);
            }
            Err(error) => {
                plan.failures.insert(source.clone(), format!("{error:#}"));
            }
        }
        plan.completed_sources.insert(source);
        store.write(|tx| persistence::runtime(tx, RecordKind::Followup, &plan.id, plan))?;
        report(plan);
    }
    plan.state = if plan.failures.is_empty() {
        "complete"
    } else {
        "complete_with_gaps"
    }
    .into();
    store.write(|tx| persistence::runtime(tx, RecordKind::Followup, &plan.id, plan))
}

fn probe(store: &Store, source: &str, native: &Path, expected_scope: Option<&str>) -> Result<()> {
    use crate::animals::scout;
    let version = store
        .get("scout_version")?
        .context("Native refinement unavailable: missing native generation")?;
    ensure!(
        version == crate::animals::NATIVE,
        "Native refinement unavailable for this worker generation"
    );
    replay_probes(store, source, &version, expected_scope)?;
    for _ in 0..2 {
        let pending = scout::unfinished(store, source, &version, &["faces", "ocr", "animals"])?;
        if pending.is_empty() {
            require_scope(store, source, expected_scope)?;
            return native_outcome(store, source, &version);
        }
        ensure!(native.is_file(), "Native refinement provider unavailable");
        let expected = store
            .get_json::<Value>("fresh_pipeline")?
            .unwrap_or(Value::Null);
        let worker_pin = visual::file_digest(native)?;
        ensure!(
            expected["native_digest"]
                .as_str()
                .is_none_or(|pin| pin == worker_pin),
            "Native worker differs from frozen pin"
        );
        let stages: BTreeSet<_> = pending.iter().map(|s| s.stage.clone()).collect();
        let input = job_input(
            TaskKind::Probe,
            source,
            json!({"source":source,"stages":stages,"generation":version}),
            &worker_pin,
            "none",
            stages.clone(),
        );
        let id = input.id()?;
        let job = jobs::reserve_adopting(store, input, false, now()?, |tx, _| {
            require_scope(tx.store(), source, expected_scope)?;
            scout::reserve_stages(tx, source, &version, &pending)
        })?;
        if job.status == JobStatus::Success {
            return Ok(());
        }
        let started = Instant::now();
        let reserved = job.attempts.last().unwrap().reserved_ms;
        let mut received = None;
        let result = (|| -> Result<Value> {
            let asset = store
                .inventory()?
                .assets
                .into_iter()
                .find(|a| a.id == source)
                .context("Missing native follow-up source")?;
            let original = inventory::extract(store, &asset)?;
            let mut worker = Worker::start_bounded(native, &[], left(started, reserved)?)?;
            ensure!(worker.version == version, "Native generation changed");
            let response=worker.request_bounded(&json!({"operation":"scout-multistage","protocol":crate::animals::PROTOCOL,"path":original.path(),"source_hash":source.strip_prefix('A').unwrap_or(source),"orientation_policy":"exif-once","stages":stages}),left(started,reserved)?)?;
            scout::validate_envelope(source, &response)?;
            jobs::record_response(store, &id, response.clone())?;
            received = Some(response.clone());
            for stage in &stages {
                scout::checked_stage(store, &response, stage)?;
            }
            Ok(response)
        })();
        // Successful stages are already durable after adoption. A smaller
        // remaining stage set is a different logical job; close this envelope.
        let partial = result.is_err()
            && received.as_ref().is_some_and(|r| {
                stages
                    .iter()
                    .any(|stage| scout::checked_stage(store, r, stage).is_ok())
            });
        let settled = jobs::settle_adopting(
            store,
            &id,
            started.elapsed().as_millis() as u64,
            result.map_err(|e| format!("{e:#}")),
            !partial && pending.iter().any(|s| s.attempt < 2),
            None,
            |store, dependency| source_current(store, dependency, expected_scope),
            |tx, settled| adopt_probe(tx, source, &version, &pending, settled),
        )?;
        if settled.status != JobStatus::Inapplicable
            && received
                .as_ref()
                .is_some_and(|r| scout::checked_stage(store, r, "faces").is_ok_and(|r| r.is_some()))
        {
            scouting::freeze_identity_base(store)?;
        }
        if settled.status == JobStatus::Inapplicable
            || (settled.status != JobStatus::Success
                && settled.status != JobStatus::Pending
                && !partial)
        {
            anyhow::bail!(
                "{}",
                settled
                    .failure
                    .unwrap_or_else(|| "Native result inapplicable".into())
            );
        }
    }
    native_outcome(store, source, &version)
}

fn native_outcome(store: &Store, source: &str, version: &str) -> Result<()> {
    let mut gaps = Vec::new();
    for stage in ["faces", "ocr", "animals"] {
        let status = store
            .db
            .query_row(
                "SELECT status FROM observations WHERE asset=? AND stage=? AND version=?",
                rusqlite::params![source, stage, version],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .unwrap_or_else(|| "unprocessed".into());
        if status != "done" {
            gaps.push(format!("{stage}: {status}"));
        }
    }
    ensure!(
        gaps.is_empty(),
        "Native refinement gaps: {}",
        gaps.join(", ")
    );
    Ok(())
}
fn adopt_probe(
    tx: &crate::store::WriteSession<'_>,
    source: &str,
    version: &str,
    pending: &[crate::animals::scout::PendingStage],
    settled: &jobs::Job,
) -> Result<()> {
    let response = if settled.status != JobStatus::Inapplicable
        && settled.attempts.last().and_then(|a| a.failure_kind) != Some(jobs::FailureKind::Deadline)
    {
        settled
            .attempts
            .last()
            .and_then(|a| a.raw_response.clone())
            .ok_or_else(|| anyhow::anyhow!("Native result unavailable"))
    } else {
        Err(anyhow::anyhow!("Native result inapplicable or late"))
    };
    crate::animals::scout::adopt_response(tx, source, version, pending, &response)?;
    Ok(())
}
fn replay_probes(
    store: &Store,
    source: &str,
    version: &str,
    expected_scope: Option<&str>,
) -> Result<()> {
    use crate::animals::scout;
    for saved in persistence::list::<jobs::Job>(store, RecordKind::Job)? {
        if saved.input.task != TaskKind::Probe
            || saved.input.source_id.as_deref() != Some(source)
            || saved.input.selected_input["generation"] != version
        {
            continue;
        }
        let Some(raw) = interrupted_response(&saved) else {
            continue;
        };
        let pending=saved.input.stages.iter().map(|stage| {
            let (request_id,attempt)=store.db.query_row("SELECT request_id,attempts FROM observations WHERE asset=? AND stage=? AND version=?",rusqlite::params![source,stage,version],|r|Ok((r.get(0)?,r.get(1)?)))?;
            Ok(scout::PendingStage {stage:stage.clone(),request_id,attempt})
        }).collect::<Result<Vec<_>>>()?;
        let envelope = scout::validate_envelope(source, &raw);
        let partial = envelope.is_ok()
            && saved
                .input
                .stages
                .iter()
                .any(|stage| scout::checked_stage(store, &raw, stage).is_ok());
        let result = (|| -> Result<Value> {
            envelope?;
            for stage in &saved.input.stages {
                scout::checked_stage(store, &raw, stage)?;
            }
            Ok(raw.clone())
        })();
        let settled = jobs::replay_recorded(
            store,
            &saved.id,
            result.map_err(|e| format!("{e:#}")),
            !partial && pending.iter().any(|s| s.attempt < 2),
            Some(jobs::FailureKind::Provider),
            |store, dependency| source_current(store, dependency, expected_scope),
            |tx, j| adopt_probe(tx, source, version, &pending, j),
        )?;
        ensure!(
            settled.status != JobStatus::Inapplicable,
            "Recorded native result is no longer eligible"
        );
        if settled.status != JobStatus::Inapplicable
            && scout::checked_stage(store, &raw, "faces").is_ok_and(|r| r.is_some())
        {
            scouting::freeze_identity_base(store)?;
        }
    }
    Ok(())
}
