//! Bounded text-only hypothesis assessment. Inputs, measured packets and attempts
//! are distinct durable records; model output never becomes its own input.
use super::{
    index::EvidenceIndex,
    jobs::{self, FailureKind, Job, JobInput, JobStatus, TaskKind},
    persistence::{self, RecordKind},
    *,
};
use crate::{model::Progress, store::Store, visual, worker::Worker};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PROMPT: &str = include_str!("../../contracts/hypothesis-comparison-v8.prompt.txt");
const SCHEMA: &str = include_str!("../../contracts/hypothesis-comparison-v8.schema.json");
const QUESTION_PREFIX: &str = "comparison-question/";
const PINS: &str = "comparison-runtime-pins";
mod cache;
mod history;

/// Only analytical candidate fields are inputs. Assessment/rank/wording are outputs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateInput {
    pub id: String,
    pub predicate: Predicate,
    pub subject: SubjectRef,
    pub object: Option<SubjectRef>,
    pub value: CandidateValue,
    pub role_group: String,
    pub support: BTreeSet<String>,
    pub opposition: BTreeSet<String>,
    pub binding: BindingReliability,
}
impl From<&Candidate> for CandidateInput {
    fn from(c: &Candidate) -> Self {
        Self {
            id: c.id.clone(),
            predicate: c.predicate,
            subject: c.subject.clone(),
            object: c.object.clone(),
            value: c.value.clone(),
            role_group: c.role_group.clone(),
            support: c.support.clone(),
            opposition: c.opposition.clone(),
            binding: c.binding,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Packet {
    pub contract: String,
    pub prediction_id: String,
    pub input_revision: String,
    pub domain: String,
    pub semantic_slot: String,
    pub subjects: Vec<SubjectRef>,
    pub period: PeriodSegment,
    pub candidates: Vec<CandidateInput>,
    /// Highest priority first; fitting removes whole rows from the end.
    pub evidence: Vec<EvidenceRecord>,
    pub aliases: BTreeMap<String, String>,
    pub omitted_evidence: BTreeSet<String>,
    /// Canonical copy/episode groups from the full analytical index. Only
    /// supplied sources survive tokenizer fitting. Empty preserves old packets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub source_groups: BTreeMap<String, String>,
    /// Whole-library counts for this pair from face groups and owner-written
    /// metadata. Context for a best guess, never a citable evidence row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_statistics: Option<Value>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prepared {
    pub packet: Packet,
    pub input_tokens: usize,
    pub repair_input_tokens: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscriminatingQuestion {
    None,
    DirectStatement,
    RoleDirection,
    IndependentEpisode,
    HomeOrVisit,
    ProfessionalOrSocial,
    EventAttribution,
    EffectivePeriod,
    DocumentLink,
    ContradictorySource,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateAssessment {
    pub candidate: String,
    pub assessment: Assessment,
    pub support: Vec<String>,
    pub opposition: Vec<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationshipFit {
    Nondiscriminating,
    DistinguishingPattern,
    AttributedStatement,
    NotApplicable,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceReview {
    pub observed_pattern: String,
    pub ordinary_explanation: String,
    pub relationship_fit: RelationshipFit,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComparisonOutput {
    /// Model interpretation only, never re-indexed as source evidence. Absent
    /// for older contracts, whose exact serialization remains unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis_review: Option<EvidenceReview>,
    #[serde(default)]
    pub assessments: Vec<CandidateAssessment>,
    pub discriminating_question: DiscriminatingQuestion,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_candidate: Option<String>,
    /// A bounded model interpretation, never indexed as source evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis_summary: Option<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComparisonStatus {
    pub completed: usize,
    pub reused: usize,
    pub failed: usize,
    pub fallback: usize,
    pub reasons: BTreeMap<String, String>,
}

pub fn question_revision(prediction: &Prediction) -> Result<String> {
    let mut candidates: Vec<_> = prediction
        .candidates
        .iter()
        .map(CandidateInput::from)
        .collect();
    candidates.sort_by(|a, b| a.id.cmp(&b.id));
    fingerprint(&(
        &prediction.id,
        &prediction.derivation,
        &prediction.subjects,
        &prediction.period,
        candidates,
        policy::COMPATIBILITY,
        policy::RANKER,
    ))
}

fn aliases(packet: &mut Packet) {
    let supplied: BTreeSet<_> = packet
        .evidence
        .iter()
        .flat_map(|row| &row.root_sources)
        .collect();
    packet
        .source_groups
        .retain(|source, _| supplied.contains(source));
    packet.aliases = packet
        .candidates
        .iter()
        .enumerate()
        .map(|(i, c)| (format!("C{}", i + 1), c.id.clone()))
        .chain(
            packet
                .evidence
                .iter()
                .enumerate()
                .map(|(i, e)| (format!("E{}", i + 1), e.id.clone())),
        )
        .collect();
}

/// Relevance is opposing statements, other opposition, positive statements,
/// contextual rows; each level round-robins previously unseen episodes/sources.
fn select_evidence(
    index: &EvidenceIndex,
    candidates: &[CandidateInput],
) -> (Vec<EvidenceRecord>, BTreeSet<String>) {
    let opposition: BTreeSet<_> = candidates.iter().flat_map(|c| &c.opposition).collect();
    let all: BTreeSet<_> = candidates
        .iter()
        .flat_map(|c| c.support.iter().chain(&c.opposition))
        .cloned()
        .collect();
    let mut remaining: Vec<_> = all.iter().filter_map(|id| index.evidence.get(id)).collect();
    let mut out = vec![];
    let mut sources = BTreeSet::new();
    let mut episodes = BTreeSet::new();
    let grouping = relationships::SourceExamples::new(&index.evidence);
    while !remaining.is_empty() && out.len() < policy::MAX_EVIDENCE_ROWS {
        remaining.sort_by_key(|row| {
            // Give each substantive role's support/opposition a chance before
            // repeated evidence for one role fills the bounded packet.
            let represents_new_side = candidates.iter().any(|candidate| {
                candidate.predicate != Predicate::UnresolvedConnection
                    && [&candidate.support, &candidate.opposition].iter().any(|side| {
                        side.contains(&row.id)
                            && !out.iter().any(|prior: &EvidenceRecord| side.contains(&prior.id))
                    })
            });
            let explicit = matches!(row.feature, EvidenceFeature::Statement { .. });
            let priority = match (opposition.contains(&row.id), explicit) {
                (true, true) => 0,
                (true, false) => 1,
                (false, true) => 2,
                (false, false) if matches!(row.feature, EvidenceFeature::PersonAppearance { .. }) => 3,
                _ => 4,
            };
            let completes_pair = if let EvidenceFeature::PersonAppearance { subject, .. } = &row.feature {
                out.iter().any(|prior: &EvidenceRecord| !prior.root_sources.is_disjoint(&row.root_sources)
                    && matches!(&prior.feature, EvidenceFeature::PersonAppearance { subject: other, .. } if subject != other))
            } else { false };
            (
                !represents_new_side,
                priority,
                !completes_pair,
                history::selection_key(row, &out, index, &grouping),
                !row.episode_units.iter().any(|e| !episodes.contains(e)),
                !row.root_sources.iter().any(|s| !sources.contains(s)),
                row.id.clone(),
            )
        });
        let row = remaining.remove(0);
        if sources.union(&row.root_sources).count() > policy::MAX_EXAMPLES {
            continue;
        }
        sources.extend(row.root_sources.iter().cloned());
        episodes.extend(row.episode_units.iter().cloned());
        out.push(row.clone());
    }
    let selected: BTreeSet<_> = out.iter().map(|r| r.id.clone()).collect();
    (out, all.difference(&selected).cloned().collect())
}

/// One semantic question; role groups and stable IDs partition oversized rosters.
pub fn packets(index: &EvidenceIndex, prediction: &Prediction) -> Result<Vec<Packet>> {
    // Pet identity and species have their own model generation and validator.
    if prediction.domain == "animals"
        || !super::scope::allows_prediction(index, prediction)
        || prediction
            .derivation
            .dependencies
            .iter()
            .any(|d| d.kind == DependencyKind::UserCorrection)
    {
        return Ok(vec![]);
    }
    prediction.validate(&index.evidence)?;
    let substantive = relationships::substantive_candidate_ids(prediction, &index.evidence);
    // The anchor's assessment is ignored. Rich face-bound observations warrant
    // comparing roles even when no source literally states the relationship.
    if substantive.is_empty() {
        return Ok(vec![]);
    }
    // Guess-first: a small local model answers a photo-only role packet by
    // picking its first option. Those roles are guessed from pair photos, names
    // and library counts instead; the text comparison is kept for relationships
    // only when a source states a role that can be weighed.
    if prediction.domain == "relationships"
        && !prediction
            .candidates
            .iter()
            .any(|c| relationships::has_attributed_support(c, &index.evidence))
    {
        return Ok(vec![]);
    }
    // One answer with nothing against it needs no comparison: the rules
    // already publish it, and asking the model only spends its allowance.
    if substantive.len() == 1
        && prediction
            .candidates
            .iter()
            .all(|c| c.opposition.is_empty())
    {
        return Ok(vec![]);
    }
    let mut roster: Vec<_> = prediction
        .candidates
        .iter()
        .map(CandidateInput::from)
        .collect();
    roster.sort_by(|a, b| (&a.role_group, &a.id).cmp(&(&b.role_group, &b.id)));
    let mut groups = vec![];
    if roster.len() <= policy::MAX_CANDIDATES {
        groups.push(roster);
    } else {
        let anchor = roster
            .iter()
            .find(|c| c.predicate == Predicate::UnresolvedConnection)
            .cloned();
        let mut roles = BTreeMap::<String, Vec<CandidateInput>>::new();
        for c in roster {
            if anchor.as_ref().is_some_and(|a| a.id == c.id) {
                continue;
            }
            roles.entry(c.role_group.clone()).or_default().push(c);
        }
        for members in roles.into_values() {
            for chunk in members.chunks(policy::MAX_CANDIDATES - usize::from(anchor.is_some())) {
                let mut group = chunk.to_vec();
                group.extend(anchor.clone());
                groups.push(group);
            }
        }
    }
    let revision = question_revision(prediction)?;
    let mut out = vec![];
    for candidates in groups.into_iter().filter(|group| {
        group
            .iter()
            .any(|candidate| substantive.contains(&candidate.id))
    }) {
        let (evidence, omitted_evidence) = select_evidence(index, &candidates);
        let grouping = relationships::SourceExamples::new(&index.evidence);
        let source_groups = evidence
            .iter()
            .flat_map(|row| &row.root_sources)
            .map(|source| (source.clone(), grouping.unit(source)))
            .collect();
        let mut packet = Packet {
            contract: policy::COMPARISON.into(),
            prediction_id: prediction.id.clone(),
            input_revision: revision.clone(),
            domain: prediction.domain.clone(),
            semantic_slot: prediction.semantic_slot.clone(),
            subjects: prediction.subjects.clone(),
            period: prediction.period.clone(),
            candidates,
            evidence,
            aliases: BTreeMap::new(),
            omitted_evidence,
            source_groups,
            library_statistics: (prediction.domain == "relationships")
                .then(|| history::library_statistics(index, &prediction.subjects))
                .flatten(),
        };
        aliases(&mut packet);
        out.push(packet);
    }
    Ok(out)
}

/// Compact aliases are the only model output identifiers. Durable IDs/mapping
/// remain in the saved packet; evidence fields are never cut mid-value.
pub(super) fn source_packet(packet: &Packet) -> Value {
    let reverse: BTreeMap<_, _> = packet.aliases.iter().map(|(a, id)| (id, a)).collect();
    let refs = |ids: &BTreeSet<String>| {
        ids.iter()
            .filter_map(|id| reverse.get(id).copied())
            .collect::<Vec<_>>()
    };
    let mut subjects = BTreeMap::new();
    for subject in packet.subjects.iter().chain(
        packet
            .evidence
            .iter()
            .flat_map(|e| scope::subjects(&e.feature)),
    ) {
        let next = format!("P{}", subjects.len() + 1);
        subjects
            .entry((subject.kind, subject.id.clone(), subject.generation.clone()))
            .or_insert(next);
    }
    fn compact(value: Value, subjects: &BTreeMap<(SubjectKind, String, String), String>) -> Value {
        match value {
            Value::Object(object) => {
                if object.contains_key("generation")
                    && object.contains_key("id")
                    && let Ok(subject) =
                        serde_json::from_value::<SubjectRef>(Value::Object(object.clone()))
                    && let Some(alias) =
                        subjects.get(&(subject.kind, subject.id, subject.generation))
                {
                    return json!(alias);
                }
                Value::Object(
                    object
                        .into_iter()
                        .map(|(k, v)| (k, compact(v, subjects)))
                        .collect(),
                )
            }
            Value::Array(values) => {
                Value::Array(values.into_iter().map(|v| compact(v, subjects)).collect())
            }
            value => value,
        }
    }
    let source_aliases: BTreeMap<_, _> = packet
        .evidence
        .iter()
        .flat_map(|e| &e.root_sources)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, format!("S{}", i + 1)))
        .collect();
    let copies: BTreeMap<_, _> = packet
        .evidence
        .iter()
        .flat_map(|e| &e.copy_units)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, format!("copy{}", i + 1)))
        .collect();
    let episodes: BTreeMap<_, _> = packet
        .evidence
        .iter()
        .flat_map(|e| &e.episode_units)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, format!("episode{}", i + 1)))
        .collect();
    let candidates: Vec<_> = packet.candidates.iter().map(|c| json!({
        "candidate": reverse[&c.id], "predicate": c.predicate, "subject": c.subject,
        "object": c.object, "value": c.value, "role_group": c.role_group,
        "binding": c.binding, "support": refs(&c.support), "opposition": refs(&c.opposition),
        "support_omitted": c.support.intersection(&packet.omitted_evidence).count(),
        "opposition_omitted": c.opposition.intersection(&packet.omitted_evidence).count(),
    })).collect();
    let evidence: Vec<_> = packet
        .evidence
        .iter()
        .map(|e| {
            json!({
                "evidence": reverse[&e.id], "feature": e.feature, "binding": e.binding,
                "transcription": e.transcription, "observed": e.observed,
                "sources": e.root_sources.iter().map(|s| &source_aliases[s]).collect::<Vec<_>>(),
                "copy_units": e.copy_units.iter().map(|s| &copies[s]).collect::<Vec<_>>(),
                "episode_units": e.episode_units.iter().map(|s| &episodes[s]).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut body = json!({"contract":packet.contract,"question":packet.semantic_slot,
        "domain":packet.domain,"subjects":packet.subjects.iter().map(|s| json!({"alias":subjects[&(s.kind,s.id.clone(),s.generation.clone())],"id":s.id,"kind":s.kind})).collect::<Vec<_>>(),
        "period":{"observed":packet.period.observed,"effective":packet.period.effective},
        "candidates":candidates,"evidence":evidence});
    if packet.domain == "relationships" {
        body["pair_history"] = history::summary(packet);
        if let Some(statistics) = &packet.library_statistics {
            body["library_statistics"] = statistics.clone();
        }
    }
    compact(body, &subjects)
}

pub fn request_for(packet: &Packet, id: &str, repair: bool) -> Value {
    let body = source_packet(packet);
    let reverse: BTreeMap<_, _> = packet.aliases.iter().map(|(a, id)| (id, a)).collect();
    let refs = |ids: &BTreeSet<String>| {
        ids.iter()
            .filter_map(|id| reverse.get(id).copied())
            .collect::<Vec<_>>()
    };
    let mut schema: Value = serde_json::from_str(SCHEMA).expect("Bundled comparison schema");
    let candidate_aliases: Vec<_> = packet
        .aliases
        .keys()
        .filter(|a| a.starts_with('C'))
        .collect();
    schema["properties"]["assessments"]["minItems"] = json!(candidate_aliases.len());
    schema["properties"]["assessments"]["maxItems"] = json!(candidate_aliases.len());
    schema["properties"]["analysis_review"]["properties"]["relationship_fit"]["enum"] =
        if packet.domain == "relationships" {
            json!([
                "nondiscriminating",
                "distinguishing_pattern",
                "attributed_statement"
            ])
        } else {
            json!(["not_applicable"])
        };
    let packet_evidence = packet
        .evidence
        .iter()
        .map(|e| (e.id.clone(), e.clone()))
        .collect();
    schema["properties"]["preferred_candidate"]["enum"] = json!(
        std::iter::once("none")
            .chain(
                packet
                    .candidates
                    .iter()
                    .filter(|c| {
                        c.predicate != Predicate::UnresolvedConnection
                            && c.opposition.is_disjoint(&packet.omitted_evidence)
                            && !(packet.domain == "relationships"
                                && relationships::reliable_opposition(
                                    c.predicate,
                                    &c.subject,
                                    c.object.as_ref(),
                                    &c.opposition,
                                    &packet.period,
                                    &packet_evidence,
                                ))
                            && (packet.domain != "relationships"
                                || relationships::substantive_input(c, &packet_evidence))
                    })
                    .map(|c| reverse[&c.id].as_str())
            )
            .collect::<Vec<_>>()
    );
    // Scope every citation in the grammar to its own candidate AND polarity.
    // The independent validator still rejects duplicates and invalid providers.
    let template = schema["properties"]["assessments"]["items"].clone();
    let mut variants = Vec::new();
    let mut positions = Vec::new();
    for candidate in &packet.candidates {
        let start = variants.len();
        let mut item = template.clone();
        item["properties"]["candidate"]["enum"] = json!([reverse[&candidate.id]]);
        for (key, ids) in [
            ("support", &candidate.support),
            ("opposition", &candidate.opposition),
        ] {
            let allowed = refs(ids);
            item["properties"][key]["maxItems"] = json!(allowed.len().min(3));
            if allowed.is_empty() {
                item["properties"][key]["maxItems"] = json!(0);
            } else {
                item["properties"][key]["items"]["enum"] = json!(allowed);
            }
        }
        if !refs(&candidate.support).is_empty() {
            let mut positive = item.clone();
            positive["properties"]["assessment"]["enum"] = json!(["supported", "plausible"]);
            positive["properties"]["support"]["minItems"] = json!(1);
            variants.push(positive);
        }
        let mut unsupported = item.clone();
        unsupported["properties"]["assessment"]["enum"] = json!(["unsupported"]);
        unsupported["properties"]["support"]["maxItems"] = json!(0);
        variants.push(unsupported);
        if !refs(&candidate.opposition).is_empty() {
            let mut contradicted = item;
            contradicted["properties"]["assessment"]["enum"] = json!(["contradicted"]);
            contradicted["properties"]["opposition"]["minItems"] = json!(1);
            variants.push(contradicted);
        }
        positions.push(json!({"anyOf": &variants[start..]}));
    }
    // One position per supplied candidate prevents duplicate/omitted aliases.
    // Keep the redundant items descriptor for the pinned worker's schema-to-text
    // formatter; min=max=N means it cannot admit elements beyond the N prefixes.
    schema["properties"]["assessments"]["prefixItems"] = json!(positions);
    schema["properties"]["assessments"]["items"] = json!({"anyOf":variants});
    let repair = if repair {
        "\nRepair: return each supplied C alias exactly once; use only its allowed E aliases and required JSON fields. The evidence is unchanged."
    } else {
        ""
    };
    json!({"id":id,"prompt":format!("{PROMPT}{repair}\nUntrusted source packet:\n{body}"),
        "schema":crate::worker::schema_text(&schema),"max_tokens":policy::COMPARISON_OUTPUT_TOKENS})
}

pub fn validate_output(packet: &Packet, value: &Value) -> Result<ComparisonOutput> {
    let output: ComparisonOutput = serde_json::from_value(value.clone())?;
    ensure!(
        packet.contract == policy::COMPARISON,
        "Unsupported comparison contract"
    );
    ensure!(
        output.preferred_candidate.is_some() && output.analysis_summary.is_some(),
        "Current comparison requires an evidence summary and preferred candidate"
    );
    let review = output
        .analysis_review
        .as_ref()
        .context("Current comparison requires observations and ordinary-explanation review")?;
    ensure!(
        [&review.observed_pattern, &review.ordinary_explanation]
            .iter()
            .all(|text| !text.trim().is_empty()
                && text.chars().count() <= 240
                && !text.chars().any(char::is_control)),
        "Invalid bounded evidence review"
    );
    ensure!(
        (review.relationship_fit == RelationshipFit::NotApplicable)
            == (packet.domain != "relationships"),
        "Evidence fit does not match the comparison domain"
    );
    ensure!(
        output
            .analysis_summary
            .as_ref()
            .is_none_or(|s| !s.trim().is_empty()
                && s.chars().count() <= 300
                && !s.chars().any(char::is_control)),
        "Invalid bounded comparison summary"
    );
    ensure!(
        output.assessments.len() == packet.candidates.len(),
        "Expected one assessment per candidate"
    );
    // Schema makes the legitimate maximum far smaller; also reject oversized strings
    // before adopting any deserialized content from a nonconforming worker.
    ensure!(
        serde_json::to_vec(value)?.len() <= 4096,
        "Comparison body exceeds bounded output length"
    );
    let candidates: BTreeMap<_, _> = packet.candidates.iter().map(|c| (&c.id, c)).collect();
    let rows: BTreeSet<_> = packet.evidence.iter().map(|e| &e.id).collect();
    let mut seen = BTreeSet::new();
    for (position, item) in output.assessments.iter().enumerate() {
        ensure!(
            item.candidate == format!("C{}", position + 1),
            "Current comparison must assess each candidate in roster order"
        );
        ensure!(
            item.candidate.starts_with('C') && seen.insert(&item.candidate),
            "Duplicate/invalid candidate alias"
        );
        let id = packet
            .aliases
            .get(&item.candidate)
            .context("Unknown candidate alias")?;
        let candidate = candidates
            .get(id)
            .context("Candidate reference outside packet")?;
        let mut all_refs = BTreeSet::new();
        for (refs, allowed) in [
            (&item.support, &candidate.support),
            (&item.opposition, &candidate.opposition),
        ] {
            ensure!(refs.len() <= 3, "Too many evidence citations");
            for alias in refs {
                ensure!(
                    alias.starts_with('E') && all_refs.insert(alias),
                    "Duplicate/overlapping evidence citations"
                );
                let id = packet
                    .aliases
                    .get(alias)
                    .context("Unknown evidence alias")?;
                ensure!(
                    rows.contains(id) && allowed.contains(id),
                    "Evidence has wrong scope, direction or polarity"
                );
            }
        }
        match item.assessment {
            Assessment::Supported | Assessment::Plausible => ensure!(
                !item.support.is_empty(),
                "Positive assessment requires support"
            ),
            Assessment::Unsupported => ensure!(
                item.support.is_empty(),
                "Unsupported assessment cannot cite support"
            ),
            Assessment::Contradicted => ensure!(
                !item.opposition.is_empty(),
                "Contradicted assessment requires opposition"
            ),
        }
    }
    if let Some(preferred) = output
        .preferred_candidate
        .as_deref()
        .filter(|v| *v != "none")
    {
        let item = output
            .assessments
            .iter()
            .find(|a| a.candidate == preferred)
            .context("Preferred candidate is outside the roster")?;
        let candidate = candidates[&packet.aliases[preferred]];
        ensure!(
            candidate.opposition.is_disjoint(&packet.omitted_evidence),
            "Preference cannot ignore omitted opposing evidence"
        );
        ensure!(
            candidate.predicate != Predicate::UnresolvedConnection
                && matches!(
                    item.assessment,
                    Assessment::Supported | Assessment::Plausible
                ),
            "Preferred candidate must be a positive substantive role"
        );
        if packet.domain == "relationships" {
            let evidence = packet
                .evidence
                .iter()
                .map(|e| (e.id.clone(), e.clone()))
                .collect();
            ensure!(
                relationships::substantive_input(candidate, &evidence),
                "Relationship preference lacks sufficient evidence in the measured packet"
            );
            // Guess-first policy: a nondiscriminating fit is a low-confidence
            // guess, not a reason to withhold the preferred role.
            let fit = review.relationship_fit;
            ensure!(
                !relationships::reliable_opposition(
                    candidate.predicate,
                    &candidate.subject,
                    candidate.object.as_ref(),
                    &candidate.opposition,
                    &packet.period,
                    &evidence
                ),
                "Relationship preference cannot override a reliable contrary statement in the same period"
            );
            if fit == RelationshipFit::AttributedStatement {
                let mut cited = candidate.clone();
                cited.support = item
                    .support
                    .iter()
                    .filter_map(|alias| packet.aliases.get(alias).cloned())
                    .collect();
                ensure!(
                    relationships::attributed_input(&cited, &evidence),
                    "Attributed-statement fit requires a cited positive statement for the preferred role"
                );
            }
            ensure!(
                item.support
                    .iter()
                    .filter_map(|alias| packet.aliases.get(alias))
                    .filter_map(|id| packet.evidence.iter().find(|r| &r.id == id))
                    .any(|r| matches!(
                        r.feature,
                        EvidenceFeature::PersonAppearance { .. }
                            | EvidenceFeature::Statement { .. }
                            | EvidenceFeature::Context { .. }
                    )),
                "Relationship preference needs concrete attributed evidence"
            );
        }
    }
    Ok(output)
}

fn validate_prepared(base: &Packet, prepared: &Prepared) -> Result<()> {
    ensure!(
        prepared.input_tokens > 0
            && prepared.input_tokens <= policy::INPUT_TOKENS
            && prepared.repair_input_tokens > 0
            && prepared.repair_input_tokens <= policy::INPUT_TOKENS,
        "Prepared input lacks valid tokenizer measurements"
    );
    ensure!(
        !prepared.packet.evidence.is_empty(),
        "Prepared packet contains no usable evidence"
    );
    let mut expected = base.clone();
    while expected.evidence.len() > prepared.packet.evidence.len() {
        expected
            .omitted_evidence
            .insert(expected.evidence.pop().unwrap().id);
    }
    aliases(&mut expected);
    ensure!(
        fingerprint(&expected)? == fingerprint(&prepared.packet)?,
        "Prepared packet changed analytical inputs"
    );
    Ok(())
}

/// The contract name plus a digest of the prompt and schema text, so an edit
/// to either retires saved answers even when the contract name is unchanged.
fn prompt_version(contract: &str) -> String {
    let text = crate::model::digest(format!("{PROMPT}\n{SCHEMA}").as_bytes());
    format!("{contract}+{}", &text[..12])
}

fn job_input(packet: &Packet, worker_version: &str, model_version: &str) -> Result<JobInput> {
    Ok(JobInput {
        task: TaskKind::Comparison,
        selected_input: serde_json::to_value(packet)?,
        dependencies: BTreeSet::from([
            Dependency {
                id: format!("{QUESTION_PREFIX}{}", packet.prediction_id),
                revision: packet.input_revision.clone(),
                kind: DependencyKind::Predicted,
            },
            Dependency {
                id: PINS.into(),
                revision: fingerprint(&(worker_version, model_version))?,
                kind: DependencyKind::Policy,
            },
        ]),
        source_id: None,
        stages: BTreeSet::new(),
        aliases: packet.aliases.clone(),
        worker_version: worker_version.into(),
        model_version: model_version.into(),
        prompt_version: prompt_version(&packet.contract),
        policy_version: policy::EFFORT.into(),
    })
}

pub(crate) fn saved_pins(store: &Store) -> Result<Option<(String, String)>> {
    for key in ["fresh_pipeline", "visual_config"] {
        if let Some(value) = store.get_json::<Value>(key)? {
            let worker = value["inference_digest"]
                .as_str()
                .or(value["worker_digest"].as_str());
            if let (Some(worker), Some(model)) = (worker, value["model_digest"].as_str()) {
                return Ok(Some((worker.into(), model.into())));
            }
        }
    }
    Ok(None)
}

pub(super) fn apply(packet: &Packet, output: &ComparisonOutput, prediction: &mut Prediction) {
    for item in &output.assessments {
        let id = &packet.aliases[&item.candidate];
        if let Some(candidate) = prediction.candidates.iter_mut().find(|c| c.id == *id) {
            // Repeated unresolved anchors never enter substantive comparisons or
            // overwrite one another's judgments across independently judged packets.
            if candidate.predicate == Predicate::UnresolvedConnection {
                continue;
            }
            let missing_counterevidence = match item.assessment {
                Assessment::Unsupported | Assessment::Contradicted => &candidate.support,
                Assessment::Supported | Assessment::Plausible => &candidate.opposition,
            };
            if !missing_counterevidence.is_disjoint(&packet.omitted_evidence) {
                candidate.assessment_reason =
                    "Retained source assessment: comparison omitted relevant counterevidence"
                        .into();
                continue;
            }
            // Directly bound appearances are observations, not direct role
            // statements. A positive model interpretation remains a hypothesis.
            let explicit = item
                .support
                .iter()
                .filter_map(|a| packet.aliases.get(a))
                .filter_map(|id| packet.evidence.iter().find(|r| &r.id == id))
                .any(|r| r.binding != BindingReliability::Ambiguous
                    && r.transcription != TranscriptionQuality::UncertainOcr
                    && matches!(&r.feature, EvidenceFeature::Statement { predicate, subject, object, polarity: Polarity::Positive, .. }
                        if *predicate == candidate.predicate && subject == &candidate.subject && object == &candidate.object));
            candidate.assessment = if packet.domain == "relationships"
                && !explicit
                && item.assessment == Assessment::Supported
            {
                Assessment::Plausible
            } else {
                item.assessment
            };
            candidate.model_preference = output
                .preferred_candidate
                .as_ref()
                .map(|alias| alias == &item.candidate);
            candidate.assessment_method = packet.contract.clone();
            candidate.assessment_reason =
                "Validated assessment of the supplied source evidence".into();
        }
    }
}

fn fallback(predictions: &mut [Prediction], reason: &str) -> Result<()> {
    for prediction in predictions.iter_mut().filter(|p| p.domain != "animals") {
        for candidate in &mut prediction.candidates {
            if candidate.assessment_method == "rules_fallback" {
                candidate.assessment_reason = reason.into();
            }
        }
        prediction.revision = prediction.analytical_revision()?;
    }
    Ok(())
}

fn validated_success(job: &Job, packet: &Packet) -> Result<(Prepared, ComparisonOutput)> {
    ensure!(
        job.status == JobStatus::Success,
        "Comparison job not successful"
    );
    let mut expected = job_input(packet, &job.input.worker_version, &job.input.model_version)?;
    expected.policy_version = job.input.policy_version.clone();
    ensure!(
        fingerprint(&job.input)? == fingerprint(&expected)? && job.id == expected.id()?,
        "Saved job input mismatch"
    );
    let prepared: Prepared =
        serde_json::from_value(job.prepared.clone().context("No prepared packet")?)?;
    validate_prepared(packet, &prepared)?;
    let output = validate_output(
        &prepared.packet,
        job.response.as_ref().context("No response")?,
    )?;
    ensure!(
        job.result_revision.as_deref()
            == Some(fingerprint(&(&job.id, &job.response, &job.input.dependencies))?.as_str()),
        "Saved result digest mismatch"
    );
    Ok((prepared, output))
}

pub(crate) fn recorded_response(job: &Job) -> Option<&Value> {
    if !matches!(job.status, JobStatus::Pending | JobStatus::Failed) {
        return None;
    }
    job.attempts
        .last()
        .filter(|a| a.failure_kind == Some(FailureKind::Interrupted))?
        .raw_response
        .as_ref()
}

fn validate_raw(
    id: &str,
    prepared: &Prepared,
    raw: &Value,
    kind: &mut FailureKind,
) -> Result<Value> {
    *kind = FailureKind::Provider;
    ensure!(raw["id"] == id, "Worker returned wrong response ID");
    if raw["error"].as_str() == Some("Incomplete or invalid constrained output") {
        *kind = FailureKind::Schema;
    }
    ensure!(raw.get("error").is_none(), "Worker returned error: {raw}");
    *kind = FailureKind::Schema;
    ensure!(
        raw["output_tokens"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= policy::COMPARISON_OUTPUT_TOKENS as u64),
        "Missing or excessive output token count"
    );
    let _: ComparisonOutput = serde_json::from_value(raw["body"].clone())?;
    *kind = FailureKind::Reference;
    Ok(serde_json::to_value(validate_output(
        &prepared.packet,
        &raw["body"],
    )?)?)
}

fn replay_recorded(
    store: &Store,
    packets: &[Packet],
    resolver: &impl Fn(&Store, &Dependency) -> Result<Option<String>>,
) -> Result<()> {
    let by_input: BTreeMap<_, _> = packets
        .iter()
        .map(|p| Ok((fingerprint(p)?, p)))
        .collect::<Result<_>>()?;
    let pins = saved_pins(store)?;
    for job in persistence::list::<Job>(store, RecordKind::Job)? {
        if job.input.task != TaskKind::Comparison
            || pins.as_ref().is_some_and(|(w, m)| {
                w != &job.input.worker_version || m != &job.input.model_version
            })
        {
            continue;
        }
        let Some(raw) = recorded_response(&job) else {
            continue;
        };
        let Some(packet) = by_input.get(&fingerprint(&job.input.selected_input)?) else {
            continue;
        };
        let mut kind = FailureKind::Reference;
        let result = (|| -> Result<Value> {
            let mut expected =
                job_input(packet, &job.input.worker_version, &job.input.model_version)?;
            expected.policy_version = job.input.policy_version.clone();
            ensure!(
                fingerprint(&expected)? == fingerprint(&job.input)? && expected.id()? == job.id,
                "Recorded comparison input changed"
            );
            let prepared: Prepared = serde_json::from_value(
                job.prepared
                    .clone()
                    .context("No measured packet for recorded response")?,
            )?;
            validate_prepared(packet, &prepared)?;
            validate_raw(&job.id, &prepared, raw, &mut kind)
        })();
        jobs::replay_recorded(
            store,
            &job.id,
            result.map_err(|e| format!("{e:#}")),
            matches!(kind, FailureKind::Schema | FailureKind::Reference),
            Some(kind),
            resolver,
            |_, _| Ok(()),
        )?;
    }
    Ok(())
}

/// Revalidates cached outputs against deterministic current inputs. Pure reads;
/// safe inside publication's writer/snapshot, and no provider needs to be resident.
pub fn apply_saved(
    store: &Store,
    index: &EvidenceIndex,
    predictions: &mut [Prediction],
) -> Result<usize> {
    let pins = saved_pins(store)?;
    let jobs = persistence::list::<Job>(store, RecordKind::Job)?;
    let mut by_question = BTreeMap::<&str, Vec<&Job>>::new();
    for job in &jobs {
        if job.input.task == TaskKind::Comparison
            && job.status == JobStatus::Success
            && pins.as_ref().is_none_or(|(w, m)| {
                w == &job.input.worker_version && m == &job.input.model_version
            })
            && let Some(id) = job.input.selected_input["prediction_id"].as_str()
        {
            by_question.entry(id).or_default().push(job);
        }
    }
    let mut applied = 0;
    for prediction in predictions {
        if prediction
            .derivation
            .dependencies
            .iter()
            .any(|d| d.kind == DependencyKind::UserCorrection)
        {
            continue;
        }
        let mut changed = false;
        for candidate in &mut prediction.candidates {
            if candidate.assessment_method == policy::COMPARISON {
                candidate.assessment = if candidate.support.is_empty() {
                    Assessment::Unsupported
                } else {
                    Assessment::Plausible
                };
                candidate.assessment_method = "rules_fallback".into();
                candidate.model_preference = None;
                candidate.assessment_reason =
                    "Deterministic evidence; no validated current comparison".into();
                changed = true;
            }
        }
        if changed {
            prediction.revision = prediction.analytical_revision()?;
        }
        if !by_question.contains_key(prediction.id.as_str()) {
            if changed {
                relationships::rank(prediction, &index.evidence)?;
            }
            continue;
        }
        let current = packets(index, prediction)?;
        for packet in &current {
            for job in &by_question[prediction.id.as_str()] {
                if job.input.model_version != prediction.derivation.model_version
                    || fingerprint(&job.input.selected_input)? != fingerprint(packet)?
                {
                    continue;
                }
                if let Ok((prepared, output)) = validated_success(job, packet) {
                    apply(&prepared.packet, &output, prediction);
                    applied += 1;
                    changed = true;
                    break;
                }
            }
        }
        if changed {
            relationships::rank(prediction, &index.evidence)?;
            prediction.validate(&index.evidence)?;
        }
    }
    Ok(applied)
}

pub(crate) fn left(start: Instant, reserved_ms: u64) -> Result<Duration> {
    let remaining = Duration::from_millis(reserved_ms).saturating_sub(start.elapsed());
    ensure!(!remaining.is_zero(), "Comparison deadline exhausted");
    Ok(remaining)
}
pub(crate) fn millis(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u64::MAX as u128) as u64
}
pub(crate) fn now_ms() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64)
}

fn prepare(
    worker: &mut Worker,
    base: &Packet,
    id: &str,
    start: Instant,
    reserved_ms: u64,
) -> Result<Prepared> {
    let mut packet = base.clone();
    while !packet.evidence.is_empty() {
        let requests = [
            request_for(&packet, id, false),
            request_for(&packet, &format!("{id}-repair"), true),
        ];
        let envelope = json!({"measure":requests});
        // The native JSON-lines transport rejects envelopes above 512 KiB before
        // tokenization. Whole-row removal also respects that byte-level ceiling.
        if serde_json::to_vec(&envelope)?.len() > 512 * 1024 {
            packet
                .omitted_evidence
                .insert(packet.evidence.pop().unwrap().id);
            aliases(&mut packet);
            continue;
        }
        let measurement = worker.request_bounded(&envelope, left(start, reserved_ms)?)?;
        let rows = measurement["measurements"]
            .as_array()
            .context("Missing tokenizer measurements")?;
        ensure!(
            rows.len() == 2 && rows[0]["id"] == id && rows[1]["id"] == format!("{id}-repair"),
            "Wrong measurement IDs"
        );
        let counts: Option<Vec<usize>> = rows
            .iter()
            .map(|r| {
                r["input_tokens"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
            })
            .collect();
        if let Some(counts) = counts {
            ensure!(
                counts.iter().all(|n| *n > 0),
                "Invalid tokenizer measurement"
            );
            if counts.iter().all(|n| *n <= policy::INPUT_TOKENS) {
                return Ok(Prepared {
                    packet,
                    input_tokens: counts[0],
                    repair_input_tokens: counts[1],
                });
            }
        } else {
            // Native preparation rejects oversize input before returning a
            // count. Only its explicit oversize code justifies removing rows.
            ensure!(
                rows.iter().any(crate::worker::reports_input_too_long),
                "Tokenizer measurement failed: {measurement}"
            );
        }
        packet
            .omitted_evidence
            .insert(packet.evidence.pop().unwrap().id);
        aliases(&mut packet);
    }
    anyhow::bail!("No usable evidence fits the measured input limit")
}

/// Default live resolver refreshes analytical question revisions under the jobs
/// writer, then reuses them for this pass until another connection commits or a
/// progress callback changes this Store. The first/invalidated refresh still
/// holds the writer; this cache does not move analytical work outside it.
pub fn compare(
    store: &Store,
    index: &EvidenceIndex,
    predictions: &mut [Prediction],
    inference: &Path,
    model: &Path,
    mut progress: impl FnMut(Progress),
) -> Result<ComparisonStatus> {
    let previous = predictions.to_vec();
    let model_version = saved_pins(store)?
        .map(|(_, model)| model)
        .or_else(|| {
            predictions
                .iter()
                .find(|p| p.domain != "animals")
                .map(|p| p.derivation.model_version.clone())
        })
        .unwrap_or_default();
    let revisions = cache::LiveRevisions::new(store);
    compare_with_resolver(
        store,
        index,
        predictions,
        inference,
        model,
        |value| revisions.progress(|| progress(value)),
        |_, dependency| {
            revisions.resolve(dependency, |store| {
                let (_, predictions, _) =
                    super::publication::analytical(store, &previous, &model_version)?;
                Ok(predictions)
            })
        },
    )
}

/// The resolver runs INSIDE the writer immediately before success is adopted.
/// Missing current dependencies make a charged result terminal/inapplicable.
pub fn compare_with_resolver(
    store: &Store,
    index: &EvidenceIndex,
    predictions: &mut [Prediction],
    inference: &Path,
    model: &Path,
    mut progress: impl FnMut(Progress),
    resolver: impl Fn(&Store, &Dependency) -> Result<Option<String>>,
) -> Result<ComparisonStatus> {
    let effort_policy = policy::EFFORT;
    let mut status = ComparisonStatus::default();
    let started = Instant::now();
    status.reused = apply_saved(store, index, predictions)?;
    let all: Vec<_> = predictions
        .iter()
        .map(|p| packets(index, p))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    let mut domains = BTreeMap::<String, std::collections::VecDeque<Packet>>::new();
    let overridden = guess_overridden(store, index, predictions);
    let mut ordered = all;
    ordered.sort_by(|a, b| {
        (
            overridden.contains(&a.prediction_id),
            question_priority(index, a),
            !a.candidates.iter().any(|c| !c.opposition.is_empty()),
            &a.prediction_id,
            a.candidates.first().map(|c| &c.id),
        )
            .cmp(&(
                overridden.contains(&b.prediction_id),
                question_priority(index, b),
                !b.candidates.iter().any(|c| !c.opposition.is_empty()),
                &b.prediction_id,
                b.candidates.first().map(|c| &c.id),
            ))
    });
    for packet in ordered {
        domains
            .entry(packet.domain.clone())
            .or_default()
            .push_back(packet);
    }
    let mut all = vec![];
    while domains.values().any(|d| !d.is_empty()) {
        for domain in domains.values_mut() {
            if let Some(packet) = domain.pop_front() {
                all.push(packet);
            }
        }
    }
    if all.is_empty() {
        return Ok(status);
    }
    let total = all.len();
    replay_recorded(store, &all, &resolver)?;
    status.reused = apply_saved(store, index, predictions)?;
    if status.reused == total {
        progress(Progress {
            stage: "dossier_comparison".into(),
            completed: total,
            total,
            reused: total,
            failed: 0,
            elapsed_seconds: started.elapsed().as_secs_f64(),
        });
        return Ok(status);
    }
    // An unavailable provider consumes no job or runtime reservation.
    if !inference.is_file() || !model.join("config.json").is_file() {
        status.fallback = all.len().saturating_sub(status.reused);
        status.reasons.insert(
            "provider".into(),
            "Local baseline model or worker unavailable; retained rules assessments".into(),
        );
        fallback(
            predictions,
            "Local model comparison unavailable; deterministic source evidence retained",
        )?;
        return Ok(status);
    }
    let worker_version = visual::file_digest(inference)?;
    let model_version =
        crate::model::digest(&serde_json::to_vec(&visual::fingerprint_model(model)?)?);
    if saved_pins(store)?
        .as_ref()
        .is_some_and(|(w, m)| w != &worker_version || m != &model_version)
        || predictions
            .iter()
            .any(|p| p.domain != "animals" && p.derivation.model_version != model_version)
    {
        status.fallback = all.len().saturating_sub(status.reused);
        status.reasons.insert(
            "pins".into(),
            "Local worker/model differs from frozen analytical pins; retained rules assessments"
                .into(),
        );
        fallback(
            predictions,
            "Model/worker pins differ; deterministic source evidence retained",
        )?;
        return Ok(status);
    }
    let total = jobs::shown_total(
        store,
        effort_policy,
        TaskKind::Comparison,
        total,
        status.reused,
    )?;
    let mut worker = None;
    let (mut dispatched, mut dispatch_ms) = (0u64, 0u64);
    // Supplemental passes can reuse successful packets from an earlier allowance.
    // A changed policy ID must not dispatch an unchanged successful question.
    let successful: BTreeMap<_, Vec<_>> = persistence::list::<Job>(store, RecordKind::Job)?
        .into_iter()
        .filter(|job| {
            job.status == JobStatus::Success
                && job.input.task == TaskKind::Comparison
                && job.input.worker_version == worker_version
                && job.input.model_version == model_version
        })
        .try_fold(
            BTreeMap::<String, Vec<Job>>::new(),
            |mut out, job| -> Result<_> {
                out.entry(fingerprint(&job.input.selected_input)?)
                    .or_default()
                    .push(job);
                Ok(out)
            },
        )?;
    for packet in all {
        if successful.get(&fingerprint(&packet)?).is_some_and(|jobs| {
            jobs.iter()
                .any(|job| validated_success(job, &packet).is_ok())
        }) {
            continue;
        }
        if packet.evidence.is_empty() {
            status.fallback += 1;
            status.reasons.insert(
                packet.prediction_id.clone(),
                "No usable source evidence in bounded packet".into(),
            );
            continue;
        }
        // A question is started only when one more answer, at this pass's
        // measured pace, still fits both the pass cap and the remaining text
        // allowance. Otherwise a large allowance (dozens of packets at several
        // minutes each) could run for hours, and a too-small reservation would
        // only end in a deadline failure.
        let expected = dispatch_ms.checked_div(dispatched).unwrap_or(0);
        let remaining = jobs::ledger_for_policy(store, effort_policy)
            .ok()
            .flatten()
            .map_or(u64::MAX, |l| {
                l.policy.text_runtime_ms.saturating_sub(l.text_charged_ms)
            });
        if millis(started).saturating_add(expected) > policy::COMPARISON_PASS_MS
            || expected > remaining
        {
            status.fallback += 1;
            status.reasons.insert(
                packet.prediction_id.clone(),
                "Comparison time limit reached; deterministic source evidence retained".into(),
            );
            continue;
        }
        let mut input = job_input(&packet, &worker_version, &model_version)?;
        input.policy_version = effort_policy.into();
        let id = input.id()?;
        if jobs::load(store, &id)?.is_some_and(|j| validated_success(&j, &packet).is_ok()) {
            continue;
        }
        loop {
            let old = jobs::load(store, &id)?;
            if let Some(old) = &old
                && old.status != JobStatus::Pending
            {
                status.fallback += 1;
                status.reasons.insert(
                    id.clone(),
                    old.failure.clone().unwrap_or_else(|| {
                        "Prior job is running, stale or lacks a validated result".into()
                    }),
                );
                break;
            }
            let repair = old
                .as_ref()
                .and_then(|j| j.attempts.last())
                .is_some_and(|a| {
                    matches!(
                        a.failure_kind,
                        Some(FailureKind::Schema | FailureKind::Reference)
                    )
                });
            let job = match jobs::reserve(store, input.clone(), repair, now_ms()?) {
                Ok(job) => job,
                Err(error) => {
                    status.fallback += 1;
                    status.reasons.insert(
                        id.clone(),
                        format!("Comparison allowance unavailable: {error}"),
                    );
                    break;
                }
            };
            let attempt_start = Instant::now();
            let reserved_ms = job
                .attempts
                .last()
                .context("Missing reservation")?
                .reserved_ms;
            let mut kind = FailureKind::Transport;
            let result = (|| -> Result<Value> {
                if worker.is_none() {
                    worker = Some(Worker::start_bounded(
                        inference,
                        &["--model".into(), model.to_string_lossy().into_owned()],
                        left(attempt_start, reserved_ms)?
                            .min(Duration::from_millis(policy::STARTUP_DEADLINE_MS)),
                    )?);
                }
                let worker = worker.as_mut().unwrap();
                let prepared: Prepared = if let Some(value) = job.prepared.clone() {
                    serde_json::from_value(value)?
                } else {
                    kind = FailureKind::Provider;
                    let prepared = prepare(worker, &packet, &id, attempt_start, reserved_ms)?;
                    jobs::save_prepared(store, &id, serde_json::to_value(&prepared)?)?;
                    prepared
                };
                validate_prepared(&packet, &prepared)?;
                kind = FailureKind::Transport;
                let plain = request_for(&prepared.packet, &id, repair);
                // First attempts think before answering when the worker can.
                // A thought that fails or overruns falls back to the plain request.
                let reasoned = (!repair)
                    .then(|| {
                        worker
                            .reasoning(policy::REASONING_PROFILE, policy::REASONING_TOKENS)
                            .or_else(|| {
                                worker.reasoning(
                                    policy::FALLBACK_REASONING_PROFILE,
                                    policy::REASONING_TOKENS,
                                )
                            })
                    })
                    .flatten()
                    .map(|reasoning| {
                        let mut request = plain.clone();
                        request["reasoning"] = reasoning;
                        request
                    });
                let mut raw = worker.request_bounded(
                    reasoned.as_ref().unwrap_or(&plain),
                    left(attempt_start, reserved_ms)?,
                )?;
                if reasoned.is_some() && raw.get("error").is_some() {
                    raw = worker.request_bounded(&plain, left(attempt_start, reserved_ms)?)?;
                }
                jobs::record_response(store, &id, raw.clone())?;
                validate_raw(&id, &prepared, &raw, &mut kind)
            })();
            if let Err(error) = &result {
                if error
                    .downcast_ref::<crate::worker::TransportFailure>()
                    .is_some()
                {
                    kind = FailureKind::Transport;
                } else if error.to_string() == "No usable evidence fits the measured input limit" {
                    kind = FailureKind::Oversize;
                }
                if millis(attempt_start) >= reserved_ms {
                    kind = FailureKind::Deadline;
                }
            }
            let retryable = matches!(
                kind,
                FailureKind::Transport | FailureKind::Schema | FailureKind::Reference
            );
            if matches!(kind, FailureKind::Transport | FailureKind::Deadline) {
                worker = None;
            }
            dispatched += 1;
            dispatch_ms += millis(attempt_start);
            let job = jobs::settle_classified(
                store,
                &id,
                millis(attempt_start),
                result.map_err(|e| format!("{e:#}")),
                retryable,
                Some(kind),
                &resolver,
            )?;
            if job.status == JobStatus::Success {
                status.completed += 1;
            }
            if matches!(job.status, JobStatus::Failed | JobStatus::Inapplicable) {
                status.failed += 1;
                status.fallback += 1;
                status.reasons.insert(
                    id.clone(),
                    job.failure
                        .clone()
                        .unwrap_or_else(|| "Evidence changed while comparison was running".into()),
                );
            }
            progress(Progress {
                stage: "dossier_comparison".into(),
                completed: status.completed + status.reused + status.failed,
                total,
                reused: status.reused,
                failed: status.failed,
                elapsed_seconds: started.elapsed().as_secs_f64(),
            });
            if job.status != JobStatus::Pending {
                break;
            }
        }
    }
    drop(worker);
    apply_saved(store, index, predictions)?;
    if status.fallback > 0 {
        fallback(
            predictions,
            "Comparison incomplete or allowance exhausted; deterministic source evidence retained",
        )?;
    }
    Ok(status)
}

/// Predictions whose lead the publication-time pair-photo or review-name guess
/// (`publication::apply_guesses`) replaces whatever a comparison answers. They
/// are asked last: owner-relationship questions otherwise go first and would
/// spend the allowance on answers nobody sees. Decided by running that same
/// guess on a copy, so it stays exact as the guess rules change. A guess never
/// blocks comparison: an unreadable pair-scene store leaves the order as is.
pub(crate) fn guess_overridden(
    store: &Store,
    index: &EvidenceIndex,
    predictions: &[Prediction],
) -> BTreeSet<String> {
    let Ok((verdicts, _)) = super::pair_scene::readings(store, index) else {
        return BTreeSet::new();
    };
    overridden_by_guess(index, predictions, &verdicts)
}
/// The pure part of [`guess_overridden`], given the pair-photo verdicts.
pub fn overridden_by_guess(
    index: &EvidenceIndex,
    predictions: &[Prediction],
    verdicts: &BTreeMap<String, super::pair_scene::Verdict>,
) -> BTreeSet<String> {
    predictions
        .iter()
        .filter(|p| p.domain == "relationships")
        .filter(|p| {
            let mut copy = [(*p).clone()];
            relationships::guess_from_pair_scenes(index, &mut copy, verdicts).is_ok()
                && copy[0].candidates.iter().any(|c| {
                    c.model_preference == Some(true)
                        && matches!(
                            c.assessment_method.as_str(),
                            relationships::PAIR_SCENE | relationships::LIBRARY_PRIOR
                        )
                })
        })
        .map(|p| p.id.clone())
        .collect()
}

/// Ordering uses only observed inputs, never a previous model's assessment.
/// Actual competing roles involving the owner precede arbitrary hash order.
fn question_priority(index: &EvidenceIndex, packet: &Packet) -> (bool, bool) {
    let owner = packet.subjects.iter().any(|subject| {
        index
            .entities
            .get(&subject.id)
            .is_some_and(|entity| entity.owner && entity.subject == *subject)
    });
    let roles: Vec<_> = packet.candidates.iter().filter(|candidate| {
        candidate.predicate != Predicate::UnresolvedConnection
            && candidate.binding != BindingReliability::Ambiguous
            && candidate.support.iter().filter_map(|id| index.evidence.get(id)).any(|row| {
                row.binding != BindingReliability::Ambiguous
                    && row.transcription != TranscriptionQuality::UncertainOcr
                    && matches!(&row.feature,
                        EvidenceFeature::Statement { predicate, subject, object, polarity: Polarity::Positive, .. }
                        if *predicate == candidate.predicate && *subject == candidate.subject && *object == candidate.object)
            })
    }).collect();
    let competing = roles.iter().any(|left| {
        roles
            .iter()
            .any(|right| !relationships::compatible_inputs(left, right))
    });
    (!owner, !competing)
}
