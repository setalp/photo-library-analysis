//! Crash-safe, cumulative budgets. Runtime records never participate in input IDs.
use super::{
    Dependency, fingerprint,
    persistence::{self, RecordKind},
    policy::{self, EffortPolicy},
};
use crate::store::Store;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
const LEDGER_ID: &str = "dossier-run-ledger-v1";
pub const COMPARISON_PASS_PREFIX: &str = "relationship-refinement-v1:";

fn ledger_id(policy_version: &str) -> Result<String> {
    if let Some(id) = policy_version.strip_prefix(COMPARISON_PASS_PREFIX) {
        ensure!(
            id.len() == 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "Invalid relationship refinement policy ID"
        );
        return Ok(format!("dossier-comparison-ledger-v1-{id}"));
    }
    ensure!(
        !policy_version.starts_with("relationship-refinement"),
        "Unsupported relationship refinement policy"
    );
    // Existing unprefixed jobs retain their historical ledger routing.
    Ok(LEDGER_ID.into())
}

fn comparison_pass_policy(version: &str, sources: BTreeSet<String>) -> Result<EffortPolicy> {
    ensure!(
        ledger_id(version)? != LEDGER_ID,
        "A comparison pass needs a registered refinement policy ID"
    );
    ensure!(
        sources.len() <= 24 && sources.iter().all(|s| !s.is_empty()),
        "Relationship scene selection exceeds fixed source limit"
    );
    Ok(EffortPolicy {
        version: version.into(),
        main_target: 0,
        additional_sources: sources.len(),
        eligible_sources: sources,
        discovery_rounds: 0,
        broad_reserve: 0,
        native_sources: 0,
        comparisons: 24,
        initial_comparisons: 24,
        enrichments: 0,
        initial_enrichments: 0,
        repairs: 10,
        followup_runtime_ms: 1_200_000,
        text_runtime_ms: 1_200_000,
    })
}

fn relationship_scene(input: &JobInput) -> bool {
    input.task == TaskKind::Observe
        && input.prompt_version == crate::prediction::relationship_scene::VERSION
}

/// Read only scalar attempt charges, not large saved model bodies. Reservations
/// are charged up front, so interrupted/running attempts also retain this cap.
fn scene_charged_ms(store: &Store, budget_id: &str) -> Result<u64> {
    let snapshot = store.snapshot()?;
    let mut query = snapshot.prepare(
        "SELECT json_extract(body,'$.input.policy_version'), json_extract(a.value,'$.charged_ms') \
         FROM derived_plans, json_each(body,'$.attempts') AS a \
         WHERE kind=? AND json_extract(body,'$.input.task')='observe' \
         AND json_extract(body,'$.input.prompt_version')=?",
    )?;
    let rows = query.query_map(
        [RecordKind::Job.as_str(), super::relationship_scene::VERSION],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    )?;
    let mut charged = 0u64;
    for row in rows {
        let (version, elapsed) = row?;
        if ledger_id(&version)? == budget_id {
            charged = charged.saturating_add(
                u64::try_from(elapsed).context("Invalid negative relationship scene charge")?,
            );
        }
    }
    Ok(charged)
}

fn validate_pass_task(id: &str, input: &JobInput) -> Result<()> {
    ensure!(
        id == LEDGER_ID
            || (((input.task == TaskKind::Comparison
                && input.selected_input["domain"] == "relationships"
                && input.source_id.is_none())
                || (relationship_scene(input)
                    && input.source_id.as_ref().is_some_and(|s| !s.is_empty())))
                && input.stages.is_empty()),
        "Relationship refinement permits selected scene observations and relationship comparisons only"
    );
    Ok(())
}

/// An explicit, registered relationship pass. No implicit ledger is created by
/// reserve/settle; a caller must freeze this exact fixed policy first.
pub fn freeze_comparison_pass(
    tx: &crate::store::WriteSession<'_>,
    version: &str,
    sources: &BTreeSet<String>,
) -> Result<Ledger> {
    let id = ledger_id(version)?;
    let policy = comparison_pass_policy(version, sources.clone())?;
    freeze_at(tx, &id, policy)
}

pub fn ledger_for_policy(store: &Store, version: &str) -> Result<Option<Ledger>> {
    let id = ledger_id(version)?;
    let saved: Option<Ledger> = persistence::read(store, RecordKind::Ledger, &id)?;
    if id != LEDGER_ID
        && let Some(saved) = &saved
    {
        ensure!(
            saved.policy == comparison_pass_policy(version, saved.policy.eligible_sources.clone())?,
            "Registered comparison allowance was changed"
        );
    }
    Ok(saved)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Comparison,
    Enrichment,
    Probe,
    Observe,
    Extract,
}
impl TaskKind {
    fn text(self) -> bool {
        matches!(self, Self::Comparison | Self::Enrichment)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobInput {
    pub task: TaskKind,
    pub selected_input: Value,
    pub dependencies: BTreeSet<Dependency>,
    pub source_id: Option<String>,
    pub stages: BTreeSet<String>,
    pub aliases: BTreeMap<String, String>,
    pub worker_version: String,
    pub model_version: String,
    pub prompt_version: String,
    pub policy_version: String,
}
impl JobInput {
    pub fn id(&self) -> Result<String> {
        Ok(format!("dossier-job-{}", fingerprint(self)?))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Pending,
    Running,
    Success,
    Failed,
    Inapplicable,
}
impl JobStatus {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Success | Self::Failed | Self::Inapplicable)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    pub started_ms: u64,
    pub reserved_ms: u64,
    pub charged_ms: u64,
    pub finished_ms: Option<u64>,
    pub repair: bool,
    pub outcome: String,
    #[serde(default)]
    pub raw_response: Option<Value>,
    #[serde(default)]
    pub failure: Option<String>,
    #[serde(default)]
    pub failure_kind: Option<FailureKind>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Transport,
    Schema,
    Reference,
    Oversize,
    Deadline,
    Interrupted,
    Provider,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub schema_version: String,
    pub id: String,
    pub input: JobInput,
    pub status: JobStatus,
    pub attempts: Vec<Attempt>,
    pub response: Option<Value>,
    pub failure: Option<String>,
    pub result_revision: Option<String>,
    #[serde(default)]
    pub prepared: Option<Value>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    pub schema_version: String,
    pub policy: EffortPolicy,
    pub comparison_jobs: BTreeSet<String>,
    pub enrichment_jobs: BTreeSet<String>,
    pub visual_sources: BTreeSet<String>,
    pub probe_sources: BTreeSet<String>,
    pub stage_attempts: BTreeMap<String, usize>,
    pub repair_count: usize,
    pub text_charged_ms: u64,
    pub followup_charged_ms: u64,
    pub initial_complete: bool,
    pub round: usize,
    pub no_gain_rounds: usize,
    pub basis_revision: String,
    pub terminal_jobs: BTreeSet<String>,
    pub checkpoints: BTreeSet<String>,
    pub broad_sources: BTreeSet<String>,
    #[serde(default)]
    pub active_tranche: Option<Tranche>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tranche {
    pub id: String,
    pub sources: BTreeSet<String>,
    pub broad_sources: BTreeSet<String>,
    pub broad_exhausted: bool,
}
/// Save selection before any dispatch. Re-entry resumes the exact active tranche.
pub fn authorize_tranche(store: &Store, tranche: Tranche) -> Result<()> {
    store.write(|tx| {
        let mut budget = ledger(store)?.context("Dossier effort not frozen")?;
        if let Some(active) = &budget.active_tranche {
            ensure!(
                active == &tranche,
                "An unfinished discovery tranche already exists"
            );
            return Ok(());
        }
        ensure!(
            budget.initial_complete,
            "Initial publication must precede discovery"
        );
        ensure!(
            budget.round < budget.policy.discovery_rounds && budget.no_gain_rounds < 2,
            "Discovery stop condition reached"
        );
        ensure!(
            !tranche.id.is_empty()
                && !tranche.sources.is_empty()
                && tranche.sources.len() <= policy::TRANCHE,
            "Invalid discovery tranche size"
        );
        ensure!(
            tranche.sources.is_subset(&budget.policy.eligible_sources)
                && tranche.broad_sources.is_subset(&tranche.sources)
                && tranche.sources.is_disjoint(&budget.visual_sources),
            "Invalid discovery selection"
        );
        ensure!(
            budget.visual_sources.len() + tranche.sources.len() <= budget.policy.additional_sources,
            "Additional-source allowance exhausted"
        );
        let targeted = budget.visual_sources.len() - budget.broad_sources.len()
            + tranche.sources.len()
            - tranche.broad_sources.len();
        ensure!(
            tranche.broad_exhausted
                || targeted <= budget.policy.additional_sources - budget.policy.broad_reserve,
            "Broad/competing coverage reserve must be retained"
        );
        budget.active_tranche = Some(tranche);
        persistence::runtime(tx, RecordKind::Ledger, LEDGER_ID, &budget)
    })
}
pub fn ledger(store: &Store) -> Result<Option<Ledger>> {
    persistence::read(store, RecordKind::Ledger, LEDGER_ID)
}
/// Call inside the sample-freeze writer. Re-entry may not reset eligibility or spend.
pub fn freeze(tx: &crate::store::WriteSession<'_>, policy: EffortPolicy) -> Result<Ledger> {
    freeze_at(tx, LEDGER_ID, policy)
}
fn freeze_at(
    tx: &crate::store::WriteSession<'_>,
    id: &str,
    policy: EffortPolicy,
) -> Result<Ledger> {
    if let Some(saved) = persistence::read::<Ledger>(tx.store(), RecordKind::Ledger, id)? {
        ensure!(
            saved.policy == policy,
            "Frozen dossier allowance/eligibility changed"
        );
        return Ok(saved);
    }
    let out = Ledger {
        schema_version: "dossier-ledger-v1".into(),
        policy,
        comparison_jobs: BTreeSet::new(),
        enrichment_jobs: BTreeSet::new(),
        visual_sources: BTreeSet::new(),
        probe_sources: BTreeSet::new(),
        stage_attempts: BTreeMap::new(),
        repair_count: 0,
        text_charged_ms: 0,
        followup_charged_ms: 0,
        initial_complete: false,
        round: 0,
        no_gain_rounds: 0,
        basis_revision: String::new(),
        terminal_jobs: BTreeSet::new(),
        checkpoints: BTreeSet::new(),
        broad_sources: BTreeSet::new(),
        active_tranche: None,
    };
    persistence::runtime(tx, RecordKind::Ledger, id, &out)?;
    Ok(out)
}
pub fn load(store: &Store, id: &str) -> Result<Option<Job>> {
    persistence::read(store, RecordKind::Job, id)
}

pub fn save_prepared(store: &Store, id: &str, value: Value) -> Result<()> {
    store.write(|tx| {
        let mut job = load(store, id)?.context("Unknown dossier job")?;
        ensure!(
            matches!(job.status, JobStatus::Running | JobStatus::Pending),
            "Cannot prepare a terminal job"
        );
        ensure!(
            job.prepared.as_ref().is_none_or(|old| old == &value),
            "Prepared packet is immutable within a logical job"
        );
        job.prepared = Some(value);
        persistence::runtime(tx, RecordKind::Job, id, &job)
    })
}
pub fn record_response(store: &Store, id: &str, value: Value) -> Result<()> {
    store.write(|tx| {
        let mut job = load(store, id)?.context("Unknown dossier job")?;
        ensure!(
            job.status == JobStatus::Running,
            "Response needs a running attempt"
        );
        let attempt = job.attempts.last_mut().context("Missing attempt")?;
        ensure!(
            attempt
                .raw_response
                .as_ref()
                .is_none_or(|old| old == &value),
            "Attempt response is immutable"
        );
        attempt.raw_response = Some(value);
        persistence::runtime(tx, RecordKind::Job, id, &job)
    })
}

/// A reservation includes worker startup/load; dispatch must obey this one total
/// deadline, and each native/model operation its smaller contract deadline.
/// Successful identical jobs return unchanged and consume no additional work.
pub fn reserve(store: &Store, input: JobInput, repair: bool, started_ms: u64) -> Result<Job> {
    reserve_adopting(store, input, repair, started_ms, |_, _| Ok(()))
}
pub fn reserve_adopting(
    store: &Store,
    input: JobInput,
    repair: bool,
    started_ms: u64,
    reserve_extra: impl Fn(&crate::store::WriteSession<'_>, &Job) -> Result<()>,
) -> Result<Job> {
    store.write(|tx| {
        let budget_id = ledger_id(&input.policy_version)?;
        let mut budget = ledger_for_policy(store, &input.policy_version)?
            .context("Dossier effort not frozen")?;
        validate_pass_task(&budget_id, &input)?;
        let id = input.id()?;
        let mut job = load(store, &id)?.unwrap_or(Job {
            schema_version: "dossier-job-v1".into(),
            id: id.clone(),
            input: input.clone(),
            status: JobStatus::Pending,
            attempts: vec![],
            response: None,
            failure: None,
            result_revision: None,
            prepared: None,
        });
        if job.status == JobStatus::Success {
            return Ok(job);
        }
        ensure!(
            job.status == JobStatus::Pending,
            "Job is running or terminal"
        );
        ensure!(
            job.attempts.len() < policy::MAX_ATTEMPTS,
            "Job attempt allowance exhausted"
        );
        ensure!(
            !repair
                || ((input.task.text() || relationship_scene(&input))
                    && job.attempts.len() == 1
                    && !job.attempts[0].repair),
            "Invalid content repair"
        );
        if repair {
            ensure!(
                matches!(
                    job.attempts.last().and_then(|a| a.failure_kind),
                    Some(FailureKind::Schema | FailureKind::Reference)
                ),
                "Only schema/reference failures permit content repair"
            );
            ensure!(
                budget.repair_count < budget.policy.repairs,
                "Run repair allowance exhausted"
            );
        }
        let first = job.attempts.is_empty();
        match input.task {
            TaskKind::Comparison | TaskKind::Enrichment => {
                let (jobs, cap, initial_cap) = if input.task == TaskKind::Comparison {
                    (
                        &mut budget.comparison_jobs,
                        budget.policy.comparisons,
                        budget.policy.initial_comparisons,
                    )
                } else {
                    (
                        &mut budget.enrichment_jobs,
                        budget.policy.enrichments,
                        budget.policy.initial_enrichments,
                    )
                };
                if first {
                    ensure!(
                        jobs.len()
                            < if budget.initial_complete {
                                cap
                            } else {
                                initial_cap
                            },
                        "Text job allowance exhausted"
                    );
                    jobs.insert(id.clone());
                }
            }
            TaskKind::Observe if relationship_scene(&input) => {
                let source = input
                    .source_id
                    .as_ref()
                    .context("Relationship scene lacks source")?;
                ensure!(
                    !source.is_empty() && input.stages.is_empty(),
                    "Invalid relationship scene source/stages"
                );
                if budget_id != LEDGER_ID {
                    ensure!(
                        budget.policy.eligible_sources.contains(source),
                        "Source outside frozen relationship scene selection"
                    );
                }
                // These are already analyzed frames, not D1 additional sources.
                // Their cumulative two attempts and runtime still use this ledger.
                let key = format!("relationship-scene/{source}");
                ensure!(
                    budget.stage_attempts.contains_key(&key)
                        || budget
                            .stage_attempts
                            .keys()
                            .filter(|k| k.starts_with("relationship-scene/"))
                            .count()
                            < 24,
                    "Relationship scene source allowance exhausted"
                );
                let attempts = budget.stage_attempts.entry(key).or_default();
                ensure!(
                    *attempts < 2,
                    "Relationship scene attempt allowance exhausted"
                );
                *attempts += 1;
            }
            TaskKind::Probe | TaskKind::Observe | TaskKind::Extract => {
                let source = input
                    .source_id
                    .as_ref()
                    .context("Follow-up job lacks source")?;
                ensure!(
                    budget.policy.eligible_sources.contains(source),
                    "Source outside frozen follow-up eligibility"
                );
                let tranche = budget
                    .active_tranche
                    .as_ref()
                    .context("Follow-up has no saved active tranche")?;
                ensure!(
                    tranche.sources.contains(source),
                    "Source outside the active discovery tranche"
                );
                ensure!(
                    budget.round < budget.policy.discovery_rounds && budget.no_gain_rounds < 2,
                    "Discovery stop condition reached"
                );
                if input.task == TaskKind::Observe && !budget.visual_sources.contains(source) {
                    ensure!(
                        budget.visual_sources.len() < budget.policy.additional_sources,
                        "Additional-source allowance exhausted"
                    );
                    if tranche.broad_sources.contains(source) {
                        budget.broad_sources.insert(source.clone());
                    } else {
                        ensure!(
                            tranche.broad_exhausted
                                || budget.visual_sources.len() - budget.broad_sources.len()
                                    < budget.policy.additional_sources
                                        - budget.policy.broad_reserve,
                            "Broad/competing coverage reserve exhausted"
                        );
                    }
                    budget.visual_sources.insert(source.clone());
                }
                if input.task == TaskKind::Extract {
                    ensure!(
                        budget.visual_sources.contains(source),
                        "Follow-up extraction lacks reserved source"
                    );
                }
                if input.task == TaskKind::Probe {
                    ensure!(!input.stages.is_empty(), "Probe has no requested stage");
                    ensure!(
                        budget.probe_sources.contains(source)
                            || budget.probe_sources.len() < budget.policy.native_sources,
                        "Probe source allowance exhausted"
                    );
                    for stage in &input.stages {
                        let count = budget
                            .stage_attempts
                            .entry(format!("{source}/{stage}"))
                            .or_default();
                        ensure!(*count < 2, "Native stage attempt allowance exhausted");
                        *count += 1;
                    }
                    budget.probe_sources.insert(source.clone());
                }
            }
        }
        let shared_remaining = (budget_id != LEDGER_ID).then(|| {
            1_200_000u64.saturating_sub(
                budget
                    .text_charged_ms
                    .saturating_add(budget.followup_charged_ms),
            )
        });
        let scene_remaining = if relationship_scene(&input) {
            600_000u64.saturating_sub(scene_charged_ms(store, &budget_id)?)
        } else {
            u64::MAX
        };
        let (charged, maximum) = if input.task.text() {
            (&mut budget.text_charged_ms, budget.policy.text_runtime_ms)
        } else {
            (
                &mut budget.followup_charged_ms,
                budget.policy.followup_runtime_ms,
            )
        };
        let deadline = if input.task == TaskKind::Probe {
            policy::NATIVE_DEADLINE_MS
        } else {
            policy::MODEL_DEADLINE_MS
        };
        let reserved = maximum
            .saturating_sub(*charged)
            .min(deadline)
            .min(shared_remaining.unwrap_or(u64::MAX))
            .min(scene_remaining);
        ensure!(reserved > 0, "Runtime allowance exhausted");
        *charged += reserved;
        budget.repair_count += usize::from(repair);
        job.attempts.push(Attempt {
            started_ms,
            reserved_ms: reserved,
            charged_ms: reserved,
            finished_ms: None,
            repair,
            outcome: "reserved".into(),
            raw_response: None,
            failure: None,
            failure_kind: None,
        });
        job.status = JobStatus::Running;
        reserve_extra(tx, &job)?;
        persistence::runtime(tx, RecordKind::Job, &id, &job)?;
        persistence::runtime(tx, RecordKind::Ledger, &budget_id, &budget)?;
        Ok(job)
    })
}

/// Dependency resolution executes under the same writer lock as result adoption.
/// A stale response is retained, charged, terminal and never automatically retried.
pub fn settle(
    store: &Store,
    id: &str,
    elapsed_ms: u64,
    response: Result<Value, String>,
    retryable: bool,
    current_revision: impl Fn(&Store, &Dependency) -> Result<Option<String>>,
) -> Result<Job> {
    settle_classified(
        store,
        id,
        elapsed_ms,
        response,
        retryable,
        None,
        current_revision,
    )
}

pub fn settle_classified(
    store: &Store,
    id: &str,
    elapsed_ms: u64,
    response: Result<Value, String>,
    retryable: bool,
    failure_kind: Option<FailureKind>,
    current_revision: impl Fn(&Store, &Dependency) -> Result<Option<String>>,
) -> Result<Job> {
    settle_adopting(
        store,
        id,
        elapsed_ms,
        response,
        retryable,
        failure_kind,
        current_revision,
        |_, _| Ok(()),
    )
}
#[allow(clippy::too_many_arguments)]
pub fn settle_adopting(
    store: &Store,
    id: &str,
    elapsed_ms: u64,
    response: Result<Value, String>,
    retryable: bool,
    failure_kind: Option<FailureKind>,
    current_revision: impl Fn(&Store, &Dependency) -> Result<Option<String>>,
    adopt: impl Fn(&crate::store::WriteSession<'_>, &Job) -> Result<()>,
) -> Result<Job> {
    finish_adopting(
        store,
        id,
        Some(elapsed_ms),
        response,
        retryable,
        failure_kind,
        current_revision,
        adopt,
    )
}

/// Revalidate a durably received response after recovery without redispatch.
/// The interrupted reservation stays fully charged and no attempt is added.
#[allow(clippy::too_many_arguments)]
pub fn replay_recorded(
    store: &Store,
    id: &str,
    response: Result<Value, String>,
    retryable: bool,
    failure_kind: Option<FailureKind>,
    current_revision: impl Fn(&Store, &Dependency) -> Result<Option<String>>,
    adopt: impl Fn(&crate::store::WriteSession<'_>, &Job) -> Result<()>,
) -> Result<Job> {
    finish_adopting(
        store,
        id,
        None,
        response,
        retryable,
        failure_kind,
        current_revision,
        adopt,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish_adopting(
    store: &Store,
    id: &str,
    elapsed_ms: Option<u64>,
    response: Result<Value, String>,
    retryable: bool,
    failure_kind: Option<FailureKind>,
    current_revision: impl Fn(&Store, &Dependency) -> Result<Option<String>>,
    adopt: impl Fn(&crate::store::WriteSession<'_>, &Job) -> Result<()>,
) -> Result<Job> {
    store.write(|tx| {
        let mut job = load(store, id)?.context("Unknown dossier job")?;
        let budget_id = ledger_id(&job.input.policy_version)?;
        let mut budget =
            ledger_for_policy(store, &job.input.policy_version)?.context("No dossier ledger")?;
        validate_pass_task(&budget_id, &job.input)?;
        let replay = elapsed_ms.is_none();
        ensure!(
            if replay {
                matches!(job.status, JobStatus::Pending | JobStatus::Failed)
            } else {
                job.status == JobStatus::Running
            },
            "Job is not running or awaiting recorded-response replay"
        );
        let attempt = job
            .attempts
            .last_mut()
            .context("Missing attempt reservation")?;
        if replay {
            ensure!(
                attempt.failure_kind == Some(FailureKind::Interrupted)
                    && attempt.raw_response.is_some(),
                "No interrupted recorded response to replay"
            );
        }
        let elapsed_ms = elapsed_ms.unwrap_or(attempt.charged_ms);
        let charged = elapsed_ms;
        let counter = if job.input.task.text() {
            &mut budget.text_charged_ms
        } else {
            &mut budget.followup_charged_ms
        };
        if !replay {
            *counter = counter
                .saturating_sub(attempt.reserved_ms)
                .saturating_add(charged);
        }
        attempt.charged_ms = charged;
        attempt.finished_ms = Some(attempt.started_ms.saturating_add(elapsed_ms));
        let mut current = true;
        for dependency in &job.input.dependencies {
            if current_revision(store, dependency)?.as_deref() != Some(dependency.revision.as_str())
            {
                current = false;
            }
        }
        let response = if elapsed_ms > attempt.reserved_ms {
            Err("Worker exceeded its reserved deadline".into())
        } else {
            response
        };
        match response {
            Ok(output) => {
                if attempt.raw_response.is_none() {
                    attempt.raw_response = Some(output.clone());
                }
                job.result_revision =
                    Some(fingerprint(&(&job.id, &output, &job.input.dependencies))?);
                job.response = Some(output);
                job.failure = None;
                attempt.failure = None;
                attempt.failure_kind = None;
                job.status = if current {
                    JobStatus::Success
                } else {
                    JobStatus::Inapplicable
                };
                attempt.outcome = if !current {
                    "stale"
                } else if replay {
                    "success_replayed"
                } else {
                    "success"
                }
                .into();
            }
            Err(error) => {
                attempt.failure = Some(error.clone());
                attempt.failure_kind = Some(if elapsed_ms > attempt.reserved_ms {
                    FailureKind::Deadline
                } else {
                    failure_kind.unwrap_or(FailureKind::Provider)
                });
                job.failure = Some(error);
                attempt.outcome = "failed".into();
                job.status = if !current {
                    JobStatus::Inapplicable
                } else if retryable && job.attempts.len() < 2 {
                    JobStatus::Pending
                } else {
                    JobStatus::Failed
                };
            }
        }
        if job.status.terminal() {
            budget.terminal_jobs.insert(id.into());
        }
        adopt(tx, &job)?;
        persistence::runtime(tx, RecordKind::Job, id, &job)?;
        persistence::runtime(tx, RecordKind::Ledger, &budget_id, &budget)?;
        Ok(job)
    })
}
/// No elapsed completion means the full reservation remains charged. The second
/// permitted dispatch remains available, but never restores the first's runtime.
pub fn recover(store: &Store) -> Result<usize> {
    recover_for_policy(store, policy::EFFORT)
}
pub fn recover_for_policy(store: &Store, version: &str) -> Result<usize> {
    let budget_id = ledger_id(version)?;
    store.write(|tx| {
        let Some(mut budget) = ledger_for_policy(store, version)? else {
            return Ok(0);
        };
        let mut recovered = 0;
        for mut job in persistence::list::<Job>(store, RecordKind::Job)? {
            if job.status != JobStatus::Running || ledger_id(&job.input.policy_version)? != budget_id {
                continue;
            }
            validate_pass_task(&budget_id, &job.input)?;
            let attempts_count = job.attempts.len();
            let attempt = job
                .attempts
                .last_mut()
                .context("Running job missing reservation")?;
            attempt.finished_ms = Some(attempt.started_ms.saturating_add(attempt.reserved_ms));
            attempt.outcome = "interrupted_reserved_deadline_charged".into();
            attempt.failure_kind = Some(FailureKind::Interrupted);
            attempt.failure = Some("No completion received before recovery".into());
            job.status = if attempts_count < 2 {
                JobStatus::Pending
            } else {
                JobStatus::Failed
            };
            if job.input.task == TaskKind::Probe && let Some(source) = &job.input.source_id {
                for stage in &job.input.stages {
                    tx.execute("UPDATE observations SET status='failed',error='Interrupted dossier native attempt; deadline charged' WHERE asset=? AND stage=? AND status='running'",
                        rusqlite::params![source,stage])?;
                }
            }
            if job.status.terminal() {
                budget.terminal_jobs.insert(job.id.clone());
            }
            persistence::runtime(tx, RecordKind::Job, &job.id, &job)?;
            recovered += 1;
        }
        if recovered > 0 {
            persistence::runtime(tx, RecordKind::Ledger, &budget_id, &budget)?;
        }
        Ok(recovered)
    })
}
pub fn checkpoint(
    store: &Store,
    checkpoint_id: &str,
    basis: &str,
    initial_complete: bool,
    round_gain: Option<bool>,
) -> Result<Ledger> {
    store.write(|tx| {
        let mut budget = ledger(store)?.context("No dossier ledger")?;
        let key = checkpoint_id.to_owned();
        ensure!(!key.is_empty(), "Empty checkpoint identity");
        if budget.checkpoints.contains(&key) {
            return Ok(budget);
        }
        if let Some(gain) = round_gain {
            ensure!(
                budget.round < budget.policy.discovery_rounds,
                "Discovery rounds exhausted"
            );
            budget.round += 1;
            budget.no_gain_rounds = if gain { 0 } else { budget.no_gain_rounds + 1 };
            budget.active_tranche = None;
        }
        budget.initial_complete |= initial_complete;
        budget.basis_revision = basis.into();
        budget.checkpoints.insert(key);
        persistence::runtime(tx, RecordKind::Ledger, LEDGER_ID, &budget)?;
        Ok(budget)
    })
}
