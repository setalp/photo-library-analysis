//! Relationship nominations and evidence gates; model ordinals cannot create facts.
use super::{index::EvidenceIndex, *};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};

pub fn compatible(a: Predicate, b: Predicate) -> bool {
    use Predicate::*;
    if a == b {
        return true;
    }
    if matches!(a, UnresolvedConnection) || matches!(b, UnresolvedConnection) {
        return false;
    }
    if matches!((a, b), (PartnerOf, SpouseOf) | (SpouseOf, PartnerOf)) {
        return true;
    }
    // Care is a role that can coexist with partnership or family membership.
    // It does not by itself assert kinship.
    let kin = |p| matches!(p, ParentOf | SiblingOf | RelativeOf);
    let partner = |p| matches!(p, PartnerOf | SpouseOf);
    !(kin(a) && kin(b) || kin(a) && partner(b) || partner(a) && kin(b))
}
/// Predicate compatibility alone cannot distinguish opposite directed claims.
/// Identity membership revisions do not change the direction of an assertion.
pub fn compatible_candidates(a: &Candidate, b: &Candidate) -> bool {
    compatible_endpoints(
        a.predicate,
        &a.subject,
        a.object.as_ref(),
        b.predicate,
        &b.subject,
        b.object.as_ref(),
    )
}
pub(crate) fn compatible_inputs(
    a: &comparison::CandidateInput,
    b: &comparison::CandidateInput,
) -> bool {
    compatible_endpoints(
        a.predicate,
        &a.subject,
        a.object.as_ref(),
        b.predicate,
        &b.subject,
        b.object.as_ref(),
    )
}
fn compatible_endpoints(
    a: Predicate,
    subject: &SubjectRef,
    object: Option<&SubjectRef>,
    b: Predicate,
    other_subject: &SubjectRef,
    other_object: Option<&SubjectRef>,
) -> bool {
    if a == Predicate::ParentOf && b == Predicate::ParentOf {
        let inverse = object.is_some_and(|object| {
            object.semantic_key() == other_subject.semantic_key()
                && other_object.is_some_and(|other| other.semantic_key() == subject.semantic_key())
        });
        if inverse {
            return false;
        }
    }
    compatible(a, b)
}
fn group(p: Predicate) -> &'static str {
    use Predicate::*;
    match p {
        ParentOf | SiblingOf | RelativeOf => "kinship",
        CaregiverOf => "caregiving",
        PartnerOf | SpouseOf => "partnership",
        ColleagueOf => "professional",
        SchoolConnection => "education",
        FriendOf => "social",
        HouseholdConnection => "household",
        _ => "unresolved",
    }
}
pub fn label(p: Predicate) -> &'static str {
    use Predicate::*;
    match p {
        PartnerOf => "Likely partner",
        SpouseOf => "Likely spouse",
        ParentOf => "Likely parent",
        SiblingOf => "Likely sibling",
        RelativeOf => "Possible relative",
        FriendOf => "Likely friend",
        ColleagueOf => "Likely colleague",
        SchoolConnection => "School or college connection",
        CaregiverOf => "Possible caregiver",
        HouseholdConnection => "Household connection",
        // A nomination may come from one co-appearance; it does not establish recurrence.
        _ => "Observed connection",
    }
}

fn relationship_role(predicate: Predicate) -> bool {
    matches!(
        predicate,
        Predicate::PartnerOf
            | Predicate::SpouseOf
            | Predicate::ParentOf
            | Predicate::SiblingOf
            | Predicate::RelativeOf
            | Predicate::FriendOf
            | Predicate::ColleagueOf
            | Predicate::SchoolConnection
            | Predicate::CaregiverOf
            | Predicate::HouseholdConnection
    )
}

/// Scene labels alone cannot distinguish roles. Concrete face-bound observations
/// can, when assessed together across episodes (or a directly linked interaction).
pub(crate) fn substantive_candidate_ids(
    prediction: &Prediction,
    evidence: &BTreeMap<String, EvidenceRecord>,
) -> BTreeSet<String> {
    let roots = units(evidence);
    prediction
        .candidates
        .iter()
        .filter(|candidate| !candidate.support.is_empty())
        .filter(|candidate| {
            if relationship_role(candidate.predicate) {
                has_attributed_support(candidate, evidence)
                    || visual_support_with_roots(candidate, evidence, &roots)
            } else {
                candidate.predicate != Predicate::UnresolvedConnection
            }
        })
        .map(|c| c.id.clone())
        .collect()
}
#[derive(Clone, Copy)]
struct SupportView<'a> {
    predicate: Predicate,
    subject: &'a SubjectRef,
    object: Option<&'a SubjectRef>,
    value: &'a CandidateValue,
    binding: BindingReliability,
    support: &'a BTreeSet<String>,
}
impl<'a> From<&'a Candidate> for SupportView<'a> {
    fn from(candidate: &'a Candidate) -> Self {
        Self {
            predicate: candidate.predicate,
            subject: &candidate.subject,
            object: candidate.object.as_ref(),
            value: &candidate.value,
            binding: candidate.binding,
            support: &candidate.support,
        }
    }
}
impl<'a> From<&'a comparison::CandidateInput> for SupportView<'a> {
    fn from(candidate: &'a comparison::CandidateInput) -> Self {
        Self {
            predicate: candidate.predicate,
            subject: &candidate.subject,
            object: candidate.object.as_ref(),
            value: &candidate.value,
            binding: candidate.binding,
            support: &candidate.support,
        }
    }
}
/// Validate the actual supplied evidence, including a packet shortened to fit
/// the tokenizer. Evidence elsewhere in the index cannot justify this result.
pub(crate) fn substantive_input(
    candidate: &comparison::CandidateInput,
    evidence: &BTreeMap<String, EvidenceRecord>,
) -> bool {
    if candidate.predicate == Predicate::UnresolvedConnection {
        return false;
    }
    let support = SupportView::from(candidate);
    attributed_support(support, evidence)
        || (relationship_role(candidate.predicate)
            && visual_support(support, evidence, &units(evidence)))
}
pub(crate) fn attributed_input(
    candidate: &comparison::CandidateInput,
    evidence: &BTreeMap<String, EvidenceRecord>,
) -> bool {
    attributed_support(SupportView::from(candidate), evidence)
}

/// Direct contrary statements in this period cannot be cancelled by a larger
/// number of indirect appearance rows. Capture dates alone do not establish a
/// later effective role. A separately scoped period has its own evidence IDs.
pub(crate) fn reliable_opposition(
    predicate: Predicate,
    subject: &SubjectRef,
    object: Option<&SubjectRef>,
    opposition: &BTreeSet<String>,
    period: &PeriodSegment,
    evidence: &BTreeMap<String, EvidenceRecord>,
) -> bool {
    opposition
        .iter()
        .filter(|id| period.evidence_ids.is_empty() || period.evidence_ids.contains(*id))
        .filter_map(|id| evidence.get(id))
        .any(|row| {
            if row.binding != BindingReliability::SourceBound
                || row.transcription == TranscriptionQuality::UncertainOcr
            {
                return false;
            }
            match &row.feature {
                EvidenceFeature::Statement {
                    predicate: p,
                    subject: s,
                    object: o,
                    polarity: Polarity::Negative,
                    ..
                } => *p == predicate && s == subject && o.as_ref() == object,
                EvidenceFeature::UserAssertion {
                    predicate: p,
                    subject: s,
                    object: o,
                    polarity: Polarity::Negative,
                    ..
                } => {
                    *p == predicate
                        && s == subject
                        && o.as_ref() == object
                        && row
                            .dependencies
                            .iter()
                            .any(|d| d.kind == DependencyKind::UserCorrection)
                }
                _ => false,
            }
        })
}
pub(crate) fn has_attributed_support(
    candidate: &Candidate,
    evidence: &BTreeMap<String, EvidenceRecord>,
) -> bool {
    attributed_support(SupportView::from(candidate), evidence)
}
fn attributed_support(
    candidate: SupportView<'_>,
    evidence: &BTreeMap<String, EvidenceRecord>,
) -> bool {
    candidate
        .support
        .iter()
        .filter_map(|id| evidence.get(id))
        .any(|row| {
            if row.binding == BindingReliability::Ambiguous
                || row.transcription == TranscriptionQuality::UncertainOcr
            {
                return false;
            }
            match &row.feature {
                EvidenceFeature::Statement {
                    predicate,
                    subject,
                    object,
                    polarity,
                    ..
                } => {
                    candidate.binding != BindingReliability::Ambiguous
                        && *predicate == candidate.predicate
                        && subject == candidate.subject
                        && object.as_ref() == candidate.object
                        && *polarity == Polarity::Positive
                }
                EvidenceFeature::UserAssertion {
                    predicate,
                    subject,
                    object,
                    value,
                    polarity,
                    ..
                } => {
                    *predicate == candidate.predicate
                        && subject == candidate.subject
                        && object.as_ref() == candidate.object
                        && value == candidate.value
                        && *polarity == Polarity::Positive
                        && row
                            .dependencies
                            .iter()
                            .any(|d| d.kind == DependencyKind::UserCorrection)
                }
                _ => false,
            }
        })
}

fn visual_support_with_roots(
    candidate: &Candidate,
    evidence: &BTreeMap<String, EvidenceRecord>,
    roots: &BTreeMap<String, BTreeSet<String>>,
) -> bool {
    visual_support(SupportView::from(candidate), evidence, roots)
}
fn visual_support(
    candidate: SupportView<'_>,
    evidence: &BTreeMap<String, EvidenceRecord>,
    roots: &BTreeMap<String, BTreeSet<String>>,
) -> bool {
    let Some(other) = candidate.object else {
        return false;
    };
    let mut actor_sources = BTreeSet::new();
    let mut other_sources = BTreeSet::new();
    let mut together = false;
    for row in candidate.support.iter().filter_map(|id| evidence.get(id)) {
        if row.binding != BindingReliability::SourceBound {
            continue;
        }
        match &row.feature {
            EvidenceFeature::PersonAppearance { subject, .. } => {
                if subject == candidate.subject {
                    actor_sources.extend(row.root_sources.iter().cloned());
                }
                if subject == other {
                    other_sources.extend(row.root_sources.iter().cloned());
                }
            }
            EvidenceFeature::Context {
                feature: ContextFeature::Copresence,
                subjects,
                polarity: Polarity::Positive,
            } => {
                together |= subjects.contains(candidate.subject) && subjects.contains(other);
            }
            _ => {}
        }
    }
    // Guess-first policy: one shared, source-bound sighting is enough to ask
    // the model for its most likely role. Crowds and single episodes lower the
    // quality of the guess; they no longer suppress it. The reader labels every
    // such result as a possibility.
    let _ = roots;
    together || !actor_sources.is_disjoint(&other_sources)
}

fn candidate_label(candidate: &Candidate) -> String {
    let label = label(candidate.predicate);
    if relationship_role(candidate.predicate)
        && (candidate.binding == BindingReliability::ProposedMultisignal
            || (candidate.evidence_tier < 3
                && (candidate.model_preference.is_some() || guessed(&candidate.assessment_method))))
    {
        format!(
            "Possible {}",
            label
                .strip_prefix("Likely ")
                .or_else(|| label.strip_prefix("Possible "))
                .unwrap_or(label)
                .to_lowercase()
        )
    } else {
        label.into()
    }
}
/// Assessment method of a rule-based guess made without a model preference.
pub const LIBRARY_PRIOR: &str = "library-prior-v1";
/// Assessment method of a guess made from cropped photos of the two people.
pub const PAIR_SCENE: &str = "pair-scene-v1";
fn guessed(method: &str) -> bool {
    method == LIBRARY_PRIOR || method == PAIR_SCENE
}

/// A role read from the label typed during review, such as "Mom" or "Uncle
/// Bob". Labels that describe someone else's relative ("John's wife", "Mom's
/// sister"), titles before a name ("Father John", "Sister Mary") and longer
/// descriptions ("Business Partner", "Dad's friend Bob") give no role.
fn kinship_from_name(name: &str) -> Option<(Predicate, bool)> {
    let lower = name.to_lowercase();
    if lower.contains("'s") || lower.contains("\u{2019}s") {
        return None;
    }
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty() && !["my", "our", "the"].contains(w))
        .collect();
    let roles: Vec<_> = words
        .iter()
        .filter_map(|w| kinship_word(w).map(|role| (*w, role)))
        .collect();
    let [(word, role)] = roles.as_slice() else {
        return None;
    };
    let title = [
        "father", "mother", "sister", "brother", "bhai", "partner", "manager", "boss",
    ]
    .contains(word);
    (words.len() == 1 || (words.len() == 2 && !title)).then_some(*role)
}

fn kinship_word(name: &str) -> Option<(Predicate, bool)> {
    // (role, named person is the parent). Matched on whole words only. Words
    // that are also common given names or surnames (Anna, Son, Nana, Baba,
    // Beta, Dada, Mami, Akka, Bro) are left out: a wrong role from a name
    // would outrank what the photos show.
    let words: Vec<String> = name
        .to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let any = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    if any(&[
        "mom", "mum", "mummy", "mommy", "mother", "amma", "ammi", "dad", "daddy", "papa", "father",
        "appa", "abbu", "pitaji",
    ]) {
        Some((Predicate::ParentOf, true))
    } else if any(&["daughter", "beti"]) {
        Some((Predicate::ParentOf, false))
    } else if any(&["brother", "sister", "bhai", "bhaiya", "didi", "behen"]) {
        Some((Predicate::SiblingOf, false))
    } else if any(&[
        "wife",
        "husband",
        "hubby",
        "wifey",
        "fiance",
        "fiancee",
        "girlfriend",
        "boyfriend",
        "partner",
    ]) {
        Some((Predicate::PartnerOf, false))
    } else if any(&[
        "uncle",
        "aunt",
        "aunty",
        "auntie",
        "grandma",
        "grandpa",
        "grandmother",
        "grandfather",
        "nani",
        "dadi",
        "cousin",
        "chacha",
        "chachi",
        "nephew",
        "niece",
    ]) {
        Some((Predicate::RelativeOf, false))
    } else if any(&["boss", "manager", "colleague", "coworker"]) {
        Some((Predicate::ColleagueOf, false))
    } else {
        None
    }
}

/// Two reviewed names of at least two words ending in the same family name
/// ("Asha Rao", "Ravi Rao"): the comparison prompt's "shared family name" cue.
fn shared_family_name(a: &str, b: &str) -> bool {
    let last = |name: &str| {
        let words: Vec<_> = name.split_whitespace().collect();
        (words.len() >= 2)
            .then(|| words.last().map(|w| w.to_lowercase()))
            .flatten()
            .filter(|w| w.chars().count() >= 3 && w.chars().all(char::is_alphabetic))
    };
    last(a).is_some_and(|family| last(b) == Some(family))
}

/// Guess-first fallback. When no role leads for the owner and a named person
/// (the model never ran, failed, or chose none), pick one from the name typed
/// during review and whole-library co-appearance counts. Deterministic, crude,
/// and labelled as a rough guess; a later model preference replaces it.
///
/// `generation_apart` lists people the pair photos put a generation from the
/// owner: never a partner guess, however often they are pictured together
/// (a young child is typically the owner's most frequent two-person companion).
/// One day of photos together is an occasion, not a relationship: no guess.
pub fn guess_from_library(
    index: &EvidenceIndex,
    predictions: &mut [Prediction],
    generation_apart: &BTreeSet<String>,
) -> Result<()> {
    let Some(scope) = index.scope.as_ref() else {
        return Ok(());
    };
    let Some(owner) = scope.owner.as_ref() else {
        return Ok(());
    };
    let Some(own) = index.appearances.get(&owner.id) else {
        return Ok(());
    };
    let shared = |photos: &BTreeSet<String>| own.intersection(photos).count();
    let roots = units(&index.evidence);
    for prediction in predictions.iter_mut().filter(|p| {
        p.domain == "relationships"
            && p.subjects.contains(owner)
            && !p
                .derivation
                .dependencies
                .iter()
                .any(|d| d.kind == DependencyKind::UserCorrection)
            && !p
                .candidates
                .iter()
                .any(|c| c.leading && relationship_role(c.predicate))
    }) {
        let Some(other) = prediction.subjects.iter().find(|s| *s != owner).cloned() else {
            continue;
        };
        let Some(theirs) = index.appearances.get(&other.id) else {
            continue;
        };
        let both: BTreeSet<&String> = own.intersection(theirs).collect();
        if both.is_empty() {
            continue;
        }
        let mut faces = BTreeMap::<&String, usize>::new();
        for photos in index.appearances.values() {
            for photo in photos.iter().filter(|p| both.contains(p)) {
                *faces.entry(photo).or_default() += 1;
            }
        }
        let alone = faces.values().filter(|n| **n == 2).count();
        let days: BTreeSet<_> = both
            .iter()
            .filter_map(|id| index.sources.get(*id)?.capture_day.as_deref())
            .collect();
        let undated = both
            .iter()
            .filter(|id| {
                index
                    .sources
                    .get(**id)
                    .is_none_or(|s| s.capture_day.is_none())
            })
            .count();
        let named = scope
            .named_subject_ids
            .contains(&other.id)
            .then(|| index.entities.get(&other.id))
            .flatten()
            .and_then(|entity| kinship_from_name(&entity.display_label));
        // A kinship word the owner typed decides on its own; counts from one
        // day together decide nothing.
        if named.is_none() && days.len() + undated < 2 {
            continue;
        }
        let years: BTreeSet<_> = days.iter().filter_map(|day| day.get(..4)).collect();
        let mine = both.len();
        let rank = 1 + index
            .appearances
            .iter()
            .filter(|(id, photos)| **id != owner.id && shared(photos) > mine)
            .count();
        let apart = generation_apart.contains(&other.id);
        let family_name = index
            .entities
            .get(&owner.id)
            .zip(index.entities.get(&other.id))
            .is_some_and(|(a, b)| shared_family_name(&a.display_label, &b.display_label));
        // Independent typed pair scenes routed to each role (office scenes to
        // colleague; home routine, paired travel and celebrations to family).
        let typed = |predicate: Predicate| {
            prediction
                .candidates
                .iter()
                .filter(|c| c.predicate == predicate)
                .flat_map(|c| &c.support)
                .filter(|id| {
                    index.evidence.get(*id).is_some_and(|row| {
                        matches!(&row.feature, EvidenceFeature::Context { feature, .. }
                            if *feature != ContextFeature::Copresence)
                    })
                })
                .filter_map(|id| roots.get(id))
                .flatten()
                .collect::<BTreeSet<_>>()
                .len()
        };
        let work = typed(Predicate::ColleagueOf) >= 2 && typed(Predicate::RelativeOf) == 0;
        let (predicate, other_is_parent) = named.unwrap_or(if work {
            (Predicate::ColleagueOf, false)
        } else if !apart && rank == 1 && alone >= 3 && alone * 4 >= mine && years.len() >= 2 {
            (Predicate::PartnerOf, false)
        } else if family_name || apart || (rank <= 4 && years.len() >= 3) {
            (Predicate::RelativeOf, false)
        } else {
            (Predicate::FriendOf, false)
        });
        let wanted_subject = match (predicate, other_is_parent) {
            (Predicate::ParentOf, true) => Some(&other),
            (Predicate::ParentOf, false) => Some(owner),
            _ => None,
        };
        let Some(candidate) = prediction.candidates.iter_mut().find(|c| {
            c.predicate == predicate
                && !c.support.is_empty()
                && wanted_subject.is_none_or(|subject| &c.subject == subject)
        }) else {
            continue;
        };
        candidate.assessment = Assessment::Plausible;
        candidate.assessment_method = LIBRARY_PRIOR.into();
        candidate.assessment_reason =
            "Rule-based guess from the reviewed name and library co-appearance counts".into();
        candidate.model_preference = None;
        rank_with_roots(prediction, &index.evidence, &roots)?;
    }
    Ok(())
}

/// Guess-first lead. The name typed during review, then the pair-photo guess,
/// decides the role for the owner and a named person. It replaces a preference
/// from the long text comparison, which a small model answers unreliably, but
/// never a user correction or a role stated outright in a source.
pub fn guess_from_pair_scenes(
    index: &EvidenceIndex,
    predictions: &mut [Prediction],
    verdicts: &BTreeMap<String, super::pair_scene::Verdict>,
) -> Result<()> {
    let Some(scope) = index.scope.as_ref() else {
        return Ok(());
    };
    let Some(owner) = scope.owner.as_ref() else {
        return Ok(());
    };
    let roots = units(&index.evidence);
    for prediction in predictions.iter_mut().filter(|p| {
        p.domain == "relationships"
            && p.subjects.contains(owner)
            && !p
                .derivation
                .dependencies
                .iter()
                .any(|d| d.kind == DependencyKind::UserCorrection)
            && !p
                .candidates
                .iter()
                .any(|c| relationship_role(c.predicate) && c.evidence_tier == 3)
    }) {
        let Some(other) = prediction.subjects.iter().find(|s| *s != owner).cloned() else {
            continue;
        };
        let named = scope
            .named_subject_ids
            .contains(&other.id)
            .then(|| index.entities.get(&other.id))
            .flatten()
            .and_then(|entity| kinship_from_name(&entity.display_label));
        let (predicate, other_is_parent, method) = match (named, verdicts.get(&other.id)) {
            (Some((predicate, parent)), _) => (predicate, parent, LIBRARY_PRIOR),
            (None, Some(verdict)) => (verdict.predicate, verdict.other_is_parent, PAIR_SCENE),
            (None, None) => continue,
        };
        let wanted_subject = match (predicate, other_is_parent) {
            (Predicate::ParentOf, true) => Some(&other),
            (Predicate::ParentOf, false) => Some(owner),
            _ => None,
        };
        let Some(chosen) = prediction
            .candidates
            .iter()
            .find(|c| {
                c.predicate == predicate
                    && !c.support.is_empty()
                    && wanted_subject.is_none_or(|subject| &c.subject == subject)
            })
            .map(|c| c.id.clone())
        else {
            continue;
        };
        for candidate in &mut prediction.candidates {
            if candidate.id == chosen {
                candidate.assessment = Assessment::Plausible;
                candidate.assessment_method = method.into();
                candidate.assessment_reason = if method == PAIR_SCENE {
                    "Guess from cropped photos of these two people: age gap, closeness and setting"
                } else {
                    "Rule-based guess from the reviewed name and library co-appearance counts"
                }
                .into();
                candidate.model_preference = Some(true);
            } else if candidate.model_preference == Some(true) {
                candidate.model_preference = Some(false);
            }
        }
        rank_with_roots(prediction, &index.evidence, &roots)?;
    }
    Ok(())
}

/// A derived row can cite multiple independent episodes. Its parent set is not
/// a copy relation: only an unambiguous shared source, copy family or episode
/// joins canonical components. Each candidate then counts their union once.
fn source_units(evidence: &BTreeMap<String, EvidenceRecord>) -> BTreeMap<String, String> {
    let mut parents = super::roots::Roots::default();
    for row in evidence.values() {
        if row.root_sources.len() != 1 && row.copy_units.len() != 1 && row.episode_units.len() != 1
        {
            continue;
        }
        let keys: Vec<_> = row
            .copy_units
            .iter()
            .map(|k| format!("copy/{k}"))
            .chain(row.episode_units.iter().map(|k| format!("episode/{k}")))
            .chain(row.root_sources.iter().map(|k| format!("source/{k}")))
            .collect();
        if let Some(first) = keys.first() {
            for key in &keys {
                parents.join(first, key);
            }
        }
    }
    evidence
        .values()
        .flat_map(|row| &row.root_sources)
        .map(|source| (source.clone(), parents.label(&format!("source/{source}"))))
        .collect()
}
fn units(evidence: &BTreeMap<String, EvidenceRecord>) -> BTreeMap<String, BTreeSet<String>> {
    let sources = source_units(evidence);
    evidence
        .iter()
        .map(|(id, row)| {
            (
                id.clone(),
                row.root_sources
                    .iter()
                    .filter_map(|source| sources.get(source).cloned())
                    .collect(),
            )
        })
        .collect()
}
/// One example per canonical copy/episode component; do not fill the display
/// with duplicate exports when fewer independent examples exist.
pub fn diverse_examples(
    evidence: &BTreeMap<String, EvidenceRecord>,
    sources: &BTreeSet<String>,
    limit: usize,
) -> Vec<String> {
    SourceExamples::new(evidence).select(sources, limit)
}

/// Pass-local source grouping. Callers build this only after evidence mutations
/// are finished; no Store state, persisted cache or invalidation policy is involved.
pub(crate) struct SourceExamples<'a> {
    // Keep the evidence immutably borrowed for the lifetime of this grouping.
    _evidence: &'a BTreeMap<String, EvidenceRecord>,
    units: BTreeMap<String, String>,
}
impl<'a> SourceExamples<'a> {
    pub(crate) fn new(evidence: &'a BTreeMap<String, EvidenceRecord>) -> Self {
        Self {
            _evidence: evidence,
            units: source_units(evidence),
        }
    }
    pub(crate) fn select(&self, sources: &BTreeSet<String>, limit: usize) -> Vec<String> {
        let mut seen = BTreeSet::new();
        sources
            .iter()
            .filter(|source| {
                seen.insert(
                    self.units
                        .get(*source)
                        .cloned()
                        .unwrap_or_else(|| format!("source/{source}")),
                )
            })
            .take(limit)
            .cloned()
            .collect()
    }
    pub(crate) fn unit(&self, source: &str) -> String {
        self.units
            .get(source)
            .cloned()
            .unwrap_or_else(|| format!("source/{source}"))
    }
}

fn date_parts(date: &DateValue) -> Option<Vec<i32>> {
    if date.validate().is_err() {
        return None;
    }
    match date {
        DateValue::Day {
            year, month, day, ..
        } => Some(vec![*year, (*month).into(), (*day).into()]),
        DateValue::Month { year, month, .. } => Some(vec![*year, (*month).into()]),
        DateValue::Year { year, .. } => Some(vec![*year]),
        _ => None,
    }
}
// These are comparison bounds only, never inferred dates or serialized claims.
fn date_bounds(parts: &[i32]) -> ([i32; 3], [i32; 3]) {
    (
        [
            parts[0],
            *parts.get(1).unwrap_or(&1),
            *parts.get(2).unwrap_or(&1),
        ],
        [
            parts[0],
            *parts.get(1).unwrap_or(&12),
            *parts.get(2).unwrap_or(&31),
        ],
    )
}
fn recencies(
    prediction: &Prediction,
    evidence: &BTreeMap<String, EvidenceRecord>,
) -> BTreeMap<String, Option<Vec<i32>>> {
    // Closed effective roles are historical. Capture recency never changes a
    // printed employment/address period or a calendar prediction.
    if prediction.domain != "relationships" || prediction.period.effective.end.is_some() {
        return BTreeMap::new();
    }
    let bounds = (
        &prediction.period.observed.start,
        &prediction.period.observed.end,
    );
    let (Some(start), Some(end)) = (
        bounds.0.as_ref().and_then(date_parts),
        bounds.1.as_ref().and_then(date_parts),
    ) else {
        return BTreeMap::new();
    };
    let (start, _) = date_bounds(&start);
    let (_, end) = date_bounds(&end);
    let dates: BTreeMap<_, Vec<_>> = prediction
        .candidates
        .iter()
        .map(|candidate| {
            let dates = candidate
                .support
                .iter()
                .filter(|id| prediction.period.evidence_ids.contains(*id))
                .filter_map(|id| evidence.get(id))
                .filter(|row| !row.root_sources.is_disjoint(&prediction.period.source_ids))
                .flat_map(|row| [&row.observed.start, &row.observed.end])
                .filter_map(|date| date.as_ref().and_then(date_parts))
                .filter(|date| {
                    let (lo, hi) = date_bounds(date);
                    lo >= start && hi <= end
                })
                .collect();
            (candidate.id.clone(), dates)
        })
        .collect();
    // Compare at the coarsest available precision, preserving a transitive
    // total order without pretending a year/month identifies a particular day.
    let precision = dates.values().flatten().map(Vec::len).min().unwrap_or(0);
    dates
        .into_iter()
        .map(|(id, dates)| {
            (
                id,
                dates
                    .into_iter()
                    .map(|date| date[..precision].to_vec())
                    .max(),
            )
        })
        .collect()
}
pub fn rank(
    prediction: &mut Prediction,
    evidence: &BTreeMap<String, EvidenceRecord>,
) -> Result<()> {
    let roots = units(evidence);
    rank_with_roots(prediction, evidence, &roots)
}
/// Multiple domain questions share the same independent-root index.
pub fn rank_all(
    predictions: &mut [Prediction],
    evidence: &BTreeMap<String, EvidenceRecord>,
) -> Result<()> {
    let roots = units(evidence);
    for prediction in predictions {
        rank_with_roots(prediction, evidence, &roots)?;
    }
    Ok(())
}

/// Dossier headings describe the named connection's role relative to the owner.
/// Directed candidate endpoints remain unchanged for evidence and corrections.
pub fn refresh_wording(index: &EvidenceIndex, predictions: &mut [Prediction]) {
    let Some(owner) = index.scope.as_ref().and_then(|s| s.owner.as_ref()) else {
        return;
    };
    for prediction in predictions
        .iter_mut()
        .filter(|p| p.domain == "relationships")
    {
        if prediction
            .derivation
            .dependencies
            .iter()
            .any(|d| d.kind == DependencyKind::UserCorrection)
        {
            continue;
        }
        prediction.wording = prediction
            .candidates
            .iter()
            .filter(|c| c.leading)
            .map(|c| {
                let label = candidate_label(c);
                if c.predicate == Predicate::ParentOf && &c.subject == owner {
                    label.replace("parent", "child")
                } else {
                    label
                }
            })
            .collect::<Vec<_>>()
            .join(" · ");
    }
}
fn rank_with_roots(
    prediction: &mut Prediction,
    evidence: &BTreeMap<String, EvidenceRecord>,
    roots: &BTreeMap<String, BTreeSet<String>>,
) -> Result<()> {
    for c in &mut prediction.candidates {
        let chosen_support = &c.support;
        let chosen_opposition = &c.opposition;
        let support: BTreeSet<_> = chosen_support
            .iter()
            .filter_map(|id| roots.get(id))
            .flatten()
            .collect();
        let opposition: BTreeSet<_> = chosen_opposition
            .iter()
            .filter_map(|id| roots.get(id))
            .flatten()
            .collect();
        c.net_independent_support = support.len() as i64 - opposition.len() as i64;
        let explicit = |id: &String, polarity| {
            evidence.get(id).is_some_and(|row|matches!(&row.feature,EvidenceFeature::Statement{predicate,subject,object,polarity:p,..} if *predicate==c.predicate && *subject==c.subject && *object==c.object && *p==polarity))
        };
        let positive = chosen_support
            .iter()
            .any(|id| explicit(id, Polarity::Positive));
        let conflict = chosen_opposition
            .iter()
            .any(|id| explicit(id, Polarity::Negative));
        c.evidence_tier = if support.is_empty() {
            0
        } else if positive && !conflict {
            3
        } else if support.len() >= 2 {
            2
        } else {
            1
        };
        c.evidence_tier = c.evidence_tier.min(match c.binding {
            BindingReliability::SourceBound => 3,
            BindingReliability::ProposedMultisignal => 2,
            BindingReliability::Ambiguous => 1,
        });
        if chosen_support
            .iter()
            .filter_map(|id| evidence.get(id))
            .any(|r| r.transcription == TranscriptionQuality::UncertainOcr)
        {
            c.evidence_tier = c.evidence_tier.min(1);
        }
        c.leading = false;
    }
    let ordinal = |a| match a {
        Assessment::Supported => 3,
        Assessment::Plausible => 2,
        Assessment::Unsupported => 1,
        Assessment::Contradicted => 0,
    };
    let recency = recencies(prediction, evidence);
    let score = |candidate: &Candidate| {
        (
            candidate.evidence_tier,
            candidate.model_preference == Some(true),
            candidate.net_independent_support,
            ordinal(candidate.assessment),
            recency.get(&candidate.id).cloned().flatten(),
        )
    };
    prediction
        .candidates
        .sort_by(|a, b| score(b).cmp(&score(a)).then(a.id.cmp(&b.id)));
    let visual: BTreeMap<_, _> = prediction
        .candidates
        .iter()
        .map(|c| (c.id.clone(), visual_support_with_roots(c, evidence, roots)))
        .collect();
    let eligible = |candidate: &Candidate| {
        !candidate.support.is_empty()
            && !(relationship_role(candidate.predicate)
                && reliable_opposition(
                    candidate.predicate,
                    &candidate.subject,
                    candidate.object.as_ref(),
                    &candidate.opposition,
                    &prediction.period,
                    evidence,
                ))
            && candidate.net_independent_support > 0
            && matches!(
                candidate.assessment,
                Assessment::Supported | Assessment::Plausible
            )
            && (has_attributed_support(candidate, evidence)
                || visual[&candidate.id]
                || (!relationship_role(candidate.predicate)
                    && candidate.predicate != Predicate::UnresolvedConnection))
            && (has_attributed_support(candidate, evidence)
                || !visual[&candidate.id]
                || candidate.evidence_tier == 3
                || (matches!(
                    candidate.assessment_method.as_str(),
                    "hypothesis-comparison-v7"
                ) && candidate.model_preference == Some(true))
                || guessed(&candidate.assessment_method))
    };
    let mut selected = vec![];
    for i in 0..prediction.candidates.len() {
        let c = &prediction.candidates[i];
        if !eligible(c) {
            continue;
        }
        let tied_incompatible = prediction.candidates.iter().any(|other| {
            other.id != c.id
                && eligible(other)
                && !compatible_candidates(c, other)
                && score(other) == score(c)
        });
        if !tied_incompatible
            && selected
                .iter()
                .all(|&j: &usize| compatible_candidates(c, &prediction.candidates[j]))
        {
            selected.push(i);
        }
    }
    if selected
        .iter()
        .any(|&i| prediction.candidates[i].predicate == Predicate::SpouseOf)
    {
        selected.retain(|&i| prediction.candidates[i].predicate != Predicate::PartnerOf);
    }
    if selected.is_empty()
        && let Some(i) = prediction.candidates.iter().position(|c| {
            c.predicate == Predicate::UnresolvedConnection
                && !c.support.is_empty()
                && c.net_independent_support > 0
                && matches!(c.assessment, Assessment::Supported | Assessment::Plausible)
        })
    {
        selected.push(i);
    }
    for i in selected {
        prediction.candidates[i].leading = true;
    }
    prediction.wording = prediction
        .candidates
        .iter()
        .filter(|c| c.leading)
        .map(candidate_label)
        .collect::<Vec<_>>()
        .join(" · ");
    if prediction.domain == "relationships"
        && prediction
            .candidates
            .iter()
            .any(|c| c.leading && c.predicate == Predicate::UnresolvedConnection)
    {
        let coappearances: BTreeSet<_> = prediction
            .candidates
            .iter()
            .filter(|c| c.leading)
            .flat_map(|c| &c.support)
            .filter(|id| {
                evidence.get(*id).is_some_and(|row| {
                    matches!(
                        &row.feature,
                        EvidenceFeature::Context {
                            feature: ContextFeature::Copresence,
                            polarity: Polarity::Positive,
                            ..
                        }
                    )
                })
            })
            .filter_map(|id| roots.get(id))
            .flatten()
            .collect();
        prediction.detail = if coappearances.is_empty() {
            "Saved evidence links these people, but does not establish a specific relationship."
                .into()
        } else {
            format!(
                "Pictured together in {} independent source group{}. Their relationship is not established.",
                coappearances.len(),
                if coappearances.len() == 1 { "" } else { "s" }
            )
        };
    } else if prediction.domain == "relationships"
        && prediction
            .candidates
            .iter()
            .any(|candidate| candidate.leading)
    {
        prediction.detail = if prediction
            .candidates
            .iter()
            .any(|c| c.leading && c.assessment_method == LIBRARY_PRIOR)
        {
            "Guessed from the name you gave and how often, how long and how exclusively these two appear together. The model did not settle on a role, so treat this as a rough guess.".into()
        } else if prediction
            .candidates
            .iter()
            .any(|c| c.leading && c.assessment_method == PAIR_SCENE)
        {
            "Guessed by looking at photos of the two of you together: the apparent age gap, how close you stand and the setting. A likely reading, not a confirmed relationship.".into()
        } else if prediction
            .candidates
            .iter()
            .any(|c| c.leading && c.model_preference == Some(true) && c.evidence_tier < 3)
        {
            "Predicted by comparing visible interactions, appearances and patterns across saved photos. This is a possibility, not a confirmed relationship; source evidence and alternatives remain available.".into()
        } else {
            "Based on attributed relationship statements. Original sources and alternatives remain available.".into()
        };
    }
    prediction.revision = prediction.analytical_revision()?;
    Ok(())
}

pub fn derive(
    index: &mut EvidenceIndex,
    previous: &[Prediction],
    model_version: &str,
) -> Result<Vec<Prediction>> {
    type Pair = (SubjectRef, SubjectRef);
    let pair = |a: &SubjectRef, b: &SubjectRef| {
        if a < b {
            (a.clone(), b.clone())
        } else {
            (b.clone(), a.clone())
        }
    };
    let mut pairs = BTreeMap::<Pair, BTreeSet<String>>::new();
    let mut contextual = BTreeMap::<String, BTreeSet<String>>::new();
    let mut partial = BTreeSet::new();
    for (id, row) in &index.evidence {
        match &row.feature {
            EvidenceFeature::Statement {
                subject,
                object: Some(object),
                predicate,
                ..
            } if subject.kind == SubjectKind::Person
                && object.kind == SubjectKind::Person
                && super::scope::allows_relationship(index, subject, object)
                && matches!(
                    predicate,
                    Predicate::PartnerOf
                        | Predicate::SpouseOf
                        | Predicate::ParentOf
                        | Predicate::SiblingOf
                        | Predicate::RelativeOf
                        | Predicate::FriendOf
                        | Predicate::ColleagueOf
                        | Predicate::SchoolConnection
                        | Predicate::CaregiverOf
                        | Predicate::HouseholdConnection
                        | Predicate::UnresolvedConnection
                ) =>
            {
                pairs
                    .entry(pair(subject, object))
                    .or_default()
                    .insert(id.clone());
            }
            // "These documents are probably yours" is an identity link, not a
            // relationship between the owner and another person.
            EvidenceFeature::Context {
                feature: ContextFeature::IdentityCorroboration,
                ..
            } => {}
            EvidenceFeature::Context { subjects, .. } => {
                for a in subjects.iter().filter(|s| {
                    s.kind == SubjectKind::Person
                        && index
                            .scope
                            .as_ref()
                            .is_none_or(|scope| scope.owner.as_ref() == Some(*s))
                }) {
                    let candidates: Vec<_> = subjects
                        .iter()
                        .filter(|s| s.kind == SubjectKind::Person && s.id != a.id)
                        .filter(|b| super::scope::allows_relationship(index, a, b))
                        .take(policy::CONTEXT_NEIGHBORS + 1)
                        .collect();
                    if candidates.len() > policy::CONTEXT_NEIGHBORS {
                        partial.insert(a.id.clone());
                    }
                    for b in candidates.into_iter().take(policy::CONTEXT_NEIGHBORS) {
                        if !pairs.contains_key(&pair(a, b))
                            && [a, b].iter().any(|s| {
                                contextual.get(&s.id).is_some_and(|neighbors| {
                                    neighbors.len() >= policy::CONTEXT_CANDIDATES
                                })
                            })
                        {
                            partial.insert(a.id.clone());
                            partial.insert(b.id.clone());
                            continue;
                        }
                        contextual
                            .entry(a.id.clone())
                            .or_default()
                            .insert(b.id.clone());
                        contextual
                            .entry(b.id.clone())
                            .or_default()
                            .insert(a.id.clone());
                        pairs.entry(pair(a, b)).or_default().insert(id.clone());
                    }
                }
            }
            _ => {}
        }
    }
    let root_units = units(&index.evidence);
    let examples = SourceExamples::new(&index.evidence);
    let mut predictions = vec![];
    for ((left, right), mut ids) in pairs {
        let pair_sources: BTreeSet<_> = ids
            .iter()
            .filter_map(|id| index.evidence.get(id))
            .flat_map(|r| r.root_sources.iter().cloned())
            .collect();
        // Preserve the face-bound details of these two people in their shared
        // sources. Single-person observations elsewhere cannot imply a link.
        ids.extend(
            index
                .evidence
                .values()
                .filter(|r| !r.root_sources.is_disjoint(&pair_sources))
                .filter(|r| {
                    matches!(&r.feature, EvidenceFeature::PersonAppearance { subject, .. }
                if subject == &left || subject == &right)
                })
                .map(|r| r.id.clone()),
        );
        let features: Vec<_> = ids.iter().filter_map(|id| index.evidence.get(id)).collect();
        let mut nominations = BTreeMap::<
            (Predicate, SubjectRef, SubjectRef),
            (BTreeSet<String>, BTreeSet<String>, BindingReliability),
        >::new();
        for row in &features {
            if let EvidenceFeature::Statement {
                predicate,
                subject,
                object: Some(object),
                polarity,
                ..
            } = &row.feature
            {
                if *polarity == Polarity::Neutral {
                    continue;
                }
                let entry = nominations
                    .entry((*predicate, subject.clone(), object.clone()))
                    .or_insert((BTreeSet::new(), BTreeSet::new(), row.binding));
                match polarity {
                    Polarity::Positive => {
                        entry.0.insert(row.id.clone());
                    }
                    Polarity::Negative => {
                        entry.1.insert(row.id.clone());
                    }
                    Polarity::Neutral => {}
                }
                entry.2 = entry.2.min(row.binding);
            }
        }
        let mut add = |p, ids: BTreeSet<String>| {
            if !ids.is_empty() {
                let binding = ids
                    .iter()
                    .filter_map(|id| index.evidence.get(id))
                    .map(|r| r.binding)
                    .min()
                    .unwrap_or(BindingReliability::Ambiguous);
                let entry = nominations
                    .entry((p, left.clone(), right.clone()))
                    .or_insert((
                        BTreeSet::new(),
                        BTreeSet::new(),
                        BindingReliability::SourceBound,
                    ));
                entry.2 = entry.2.min(binding);
                entry.0.extend(ids);
            }
        };
        // Broad scene labels still cannot nominate a role. Rich observations
        // supply competing hypotheses for the model; none leads before assessment.
        add(
            Predicate::UnresolvedConnection,
            features
                .iter()
                .filter(|r| {
                    matches!(
                        &r.feature,
                        EvidenceFeature::Statement {
                            polarity: Polarity::Positive,
                            ..
                        } | EvidenceFeature::Context {
                            polarity: Polarity::Positive,
                            ..
                        }
                    )
                })
                .map(|r| r.id.clone())
                .collect(),
        );
        let visual_ids: BTreeSet<_> = features
            .iter()
            .filter(|r| match &r.feature {
                EvidenceFeature::PersonAppearance { .. } => true,
                EvidenceFeature::Context {
                    feature: ContextFeature::Copresence,
                    subjects,
                    polarity: Polarity::Positive,
                } => subjects.contains(&left) && subjects.contains(&right),
                _ => false,
            })
            .map(|r| r.id.clone())
            .collect();
        let probe = Candidate {
            id: String::new(),
            predicate: Predicate::FriendOf,
            subject: left.clone(),
            object: Some(right.clone()),
            value: CandidateValue::Role,
            role_group: "social".into(),
            compatible_with: BTreeSet::new(),
            support: visual_ids.clone(),
            opposition: BTreeSet::new(),
            binding: BindingReliability::SourceBound,
            assessment: Assessment::Plausible,
            assessment_method: "rules_fallback".into(),
            assessment_reason: String::new(),
            model_preference: None,
            evidence_tier: 0,
            net_independent_support: 0,
            leading: false,
        };
        if visual_support_with_roots(&probe, &index.evidence, &root_units) {
            // Every common role competes; the model picks its best guess.
            let roles = [
                (Predicate::PartnerOf, &left, &right),
                (Predicate::ParentOf, &left, &right),
                (Predicate::ParentOf, &right, &left),
                (Predicate::SiblingOf, &left, &right),
                (Predicate::RelativeOf, &left, &right),
                (Predicate::FriendOf, &left, &right),
                (Predicate::ColleagueOf, &left, &right),
            ];
            // Typed pair scenes (office, classroom, home routine, paired
            // travel, celebration) support only the roles they can bear, so
            // each role reaches the comparison with its own evidence.
            let typed: Vec<_> = features
                .iter()
                .filter(|r| {
                    matches!(&r.feature, EvidenceFeature::Context {
                        feature, subjects, polarity: Polarity::Positive,
                    } if *feature != ContextFeature::Copresence
                        && subjects.contains(&left) && subjects.contains(&right))
                })
                .collect();
            for (predicate, subject, object) in roles {
                let probe = Candidate {
                    predicate,
                    subject: subject.clone(),
                    object: Some(object.clone()),
                    ..probe.clone()
                };
                let routed = typed
                    .iter()
                    .filter(|r| super::types::supports_candidate(r, &probe, Polarity::Positive))
                    .map(|r| r.id.clone());
                let entry = nominations
                    .entry((predicate, subject.clone(), object.clone()))
                    .or_insert((
                        BTreeSet::new(),
                        BTreeSet::new(),
                        BindingReliability::SourceBound,
                    ));
                entry.0.extend(visual_ids.iter().cloned());
                entry.0.extend(routed);
            }
        }
        let sources: BTreeSet<_> = features
            .iter()
            .flat_map(|r| r.root_sources.iter().cloned())
            .collect();
        let valid_dates: BTreeMap<_, _> = sources
            .iter()
            .filter_map(|id| {
                let asset = index.sources.get(id)?;
                Some((asset.capture_day.clone()?, index::capture_date(asset)?))
            })
            .collect();
        let period = Period {
            start: valid_dates.first_key_value().map(|(_, d)| d.clone()),
            end: valid_dates.last_key_value().map(|(_, d)| d.clone()),
        };
        let old: Vec<_> = previous
            .iter()
            .filter(|p| {
                p.domain == "relationships"
                    && p.subjects
                        .iter()
                        .map(SubjectRef::semantic_key)
                        .collect::<Vec<_>>()
                        == vec![left.semantic_key(), right.semantic_key()]
            })
            .map(|p| p.period.clone())
            .collect();
        let segment = segments::reconcile_sources(
            &old,
            &[(period, ids.clone(), sources.clone())],
            &format!("{}/{}", left.id, right.id),
        )?
        .remove(0);
        let mut p = Prediction {
            id: String::new(),
            revision: String::new(),
            domain: "relationships".into(),
            semantic_slot: "connection".into(),
            subjects: vec![left, right],
            period: segment,
            candidates: vec![],
            derivation: Derivation {
                input_hash: fingerprint(&(
                    &ids,
                    nominations.iter().collect::<Vec<_>>(),
                    policy::CANDIDATES,
                ))?,
                dependencies: features
                    .iter()
                    .flat_map(|r| r.dependencies.clone())
                    .collect(),
                policy_version: policy::CANDIDATES.into(),
                model_version: model_version.into(),
                prompt_version: policy::COMPARISON.into(),
            },
            wording: String::new(),
            detail: "Predicted from saved source evidence. Alternatives remain available.".into(),
            source_examples: examples.select(&sources, policy::MAX_EXAMPLES),
        };
        p.id = p.semantic_id()?;
        for ((predicate, subject, object), (support, opposition, binding)) in nominations {
            let assessment = if support.is_empty() {
                Assessment::Unsupported
            } else {
                Assessment::Plausible
            };
            let id = format!(
                "candidate-{}",
                fingerprint(&(
                    &p.id,
                    predicate,
                    subject.semantic_key(),
                    object.semantic_key()
                ))?
            );
            p.candidates.push(Candidate {
                id,
                predicate,
                subject,
                object: Some(object),
                value: CandidateValue::Role,
                role_group: group(predicate).into(),
                compatible_with: BTreeSet::new(),
                support,
                opposition,
                binding,
                assessment,
                assessment_method: "rules_fallback".into(),
                assessment_reason: "Deterministic evidence; no validated comparison yet".into(),
                model_preference: None,
                evidence_tier: 0,
                net_independent_support: 0,
                leading: false,
            });
        }
        let candidates = p.candidates.clone();
        for c in &mut p.candidates {
            c.compatible_with = candidates
                .iter()
                .filter(|other| other.id != c.id && compatible_candidates(c, other))
                .map(|other| other.id.clone())
                .collect();
        }
        rank_with_roots(&mut p, &index.evidence, &root_units)?;
        p.validate(&index.evidence)?;
        predictions.push(p);
    }
    let mut examined_by_person = BTreeMap::<String, BTreeSet<String>>::new();
    for row in index.evidence.values() {
        let subjects: Vec<_> = match &row.feature {
            EvidenceFeature::Statement {
                subject, object, ..
            } => std::iter::once(subject).chain(object.iter()).collect(),
            EvidenceFeature::Context { subjects, .. } => subjects.iter().collect(),
            _ => vec![],
        };
        for subject in subjects {
            examined_by_person
                .entry(subject.id.clone())
                .or_default()
                .extend(row.root_sources.iter().cloned());
        }
    }
    for e in index
        .entities
        .values_mut()
        .filter(|e| e.subject.kind == SubjectKind::Person)
    {
        let examined = examined_by_person
            .get(&e.subject.id)
            .map_or(0, BTreeSet::len);
        e.coverage.insert(
            "relationships".into(),
            DomainCoverage {
                state: if partial.contains(&e.subject.id) {
                    CoverageState::Partial
                } else if examined == 0 {
                    CoverageState::NoEvidence
                } else {
                    CoverageState::Assessed
                },
                reason: if partial.contains(&e.subject.id) {
                    "Contextual candidate limit reached; omitted connections were not assessed"
                } else if examined == 0 {
                    "No attributable relationship evidence in examined sources"
                } else {
                    "Saved evidence assessed; predictions may remain uncertain"
                }
                .into(),
                examined_sources: examined,
            },
        );
    }
    Ok(predictions)
}

#[cfg(test)]
mod example_tests {
    use super::*;
    fn set(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|v| (*v).into()).collect()
    }
    fn row(sources: &[&str], copies: &[&str], episodes: &[&str]) -> EvidenceRecord {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../contracts/predictive-dossier-v1.fixture.json"
        ))
        .unwrap();
        let mut row: EvidenceRecord =
            serde_json::from_value(fixture["evidence"][0].clone()).unwrap();
        row.root_sources = set(sources);
        row.sources = sources
            .iter()
            .map(|source| SourceRegion {
                source_id: (*source).into(),
                region_id: None,
                bbox: None,
                utf8_span: None,
            })
            .collect();
        row.copy_units = set(copies);
        row.episode_units = set(episodes);
        row.id = row.content_id().unwrap();
        row
    }
    #[test]
    fn pass_local_examples_keep_transitive_copy_independence_and_stable_order() {
        let mut evidence: BTreeMap<_, _> = [
            row(&["a"], &["ab"], &["ea"]),
            row(&["b"], &["ab"], &["bc"]),
            row(&["c"], &["cc"], &["bc"]),
            row(&["z"], &["cz"], &["ez"]),
            // A derived multi-source row must not collapse independent episodes.
            row(&["a", "z"], &["ab", "cz"], &["ea", "ez"]),
        ]
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();
        let examples = SourceExamples::new(&evidence);
        assert_eq!(
            examples.select(&set(&["a", "b", "c", "z"]), 8),
            vec!["a", "z"]
        );
        assert_eq!(examples.select(&set(&["b", "c", "z"]), 8), vec!["b", "z"]);
        assert_eq!(examples.select(&set(&["a", "b", "z"]), 1), vec!["a"]);
        assert!(examples.select(&set(&["a", "z"]), 0).is_empty());
        assert_eq!(
            examples.select(&set(&["unseen-a", "unseen-b"]), 8),
            vec!["unseen-a", "unseen-b"]
        );
        for query in [set(&["a", "z"]), set(&["b", "c", "z"]), BTreeSet::new()] {
            assert_eq!(
                examples.select(&query, 8),
                diverse_examples(&evidence, &query, 8)
            );
        }
        // A later evidence pass gets a new grouping; nothing is persisted.
        drop(examples);
        evidence.retain(|_, row| row.root_sources != set(&["b"]));
        let examples = SourceExamples::new(&evidence);
        assert_eq!(
            examples.select(&set(&["a", "c", "z"]), 8),
            vec!["a", "c", "z"]
        );
    }
}
