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
// Compare only calendar components actually given. A year can corroborate
// a full date. A capture timestamp or UTC offset cannot settle a birth date.
pub(super) fn conflicting_dates(a: &DateValue, b: &DateValue) -> bool {
    fn parts(d: &DateValue) -> Option<(&str, i32, Option<u8>, Option<u8>)> {
        match d {
            DateValue::Day {
                calendar,
                year,
                month,
                day,
                ..
            } => Some((calendar, *year, Some(*month), Some(*day))),
            DateValue::Month {
                calendar,
                year,
                month,
            } => Some((calendar, *year, Some(*month), None)),
            DateValue::Year { calendar, year } => Some((calendar, *year, None, None)),
            _ => None,
        }
    }
    let (Some((ac, ay, am, ad)), Some((bc, by, bm, bd))) = (parts(a), parts(b)) else {
        return false;
    };
    ac != bc
        || ay != by
        || am.zip(bm).is_some_and(|(a, b)| a != b)
        || ad.zip(bd).is_some_and(|(a, b)| a != b)
}

fn conflicting_births(
    a: (Predicate, &SubjectRef, &CandidateValue),
    b: (Predicate, &SubjectRef, &CandidateValue),
) -> bool {
    matches!((a,b), ((Predicate::DateOfBirth, s, CandidateValue::Date {value: x}),
                    (Predicate::DateOfBirth, t, CandidateValue::Date {value: y}))
        if s.semantic_key() == t.semantic_key() && conflicting_dates(x,y))
}

pub(super) fn disputed_holder(c: &Candidate) -> bool {
    c.predicate == Predicate::SameSubjectAs
        && matches!(&c.value, CandidateValue::Association {status} if status == domains::DISPUTED_HOLDER)
}

pub(super) fn birth_conflict(p: &Prediction, evidence: &BTreeMap<String, EvidenceRecord>) -> bool {
    // A review-only reading can remain an alternative without vetoing a
    // credible date. Model preference never breaks a tie between documents.
    let credible = |c: &Candidate| {
        c.support
            .iter()
            .filter_map(|id| evidence.get(id))
            .any(|r| r.transcription != TranscriptionQuality::UncertainOcr)
    };
    p.semantic_slot == "date_of_birth"
        && p.candidates.iter().enumerate().any(|(i, a)| {
            credible(a)
                && p.candidates[i + 1..]
                    .iter()
                    .any(|b| credible(b) && !compatible_candidates(a, b))
        })
}

/// Predicate compatibility alone cannot distinguish opposite directed claims.
/// Identity membership revisions do not change the direction of an assertion.
pub fn compatible_candidates(a: &Candidate, b: &Candidate) -> bool {
    !conflicting_births(
        (a.predicate, &a.subject, &a.value),
        (b.predicate, &b.subject, &b.value),
    ) && compatible_endpoints(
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
    !conflicting_births(
        (a.predicate, &a.subject, &a.value),
        (b.predicate, &b.subject, &b.value),
    ) && compatible_endpoints(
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
                feature: ContextFeature::Copresence | ContextFeature::LibraryCircle,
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
pub const LIBRARY_PRIOR: &str = "library-prior-v3";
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
        "mom",
        "mum",
        "mummy",
        "mommy",
        "mother",
        "amma",
        "ammi",
        "dad",
        "daddy",
        "papa",
        "father",
        "appa",
        "abbu",
        "pitaji",
        "stepmom",
        "stepmum",
        "stepmother",
        "stepdad",
        "stepfather",
    ]) {
        Some((Predicate::ParentOf, true))
    } else if any(&["daughter", "beti", "stepdaughter", "stepson", "stepchild"]) {
        // The owner is the parent. A step or adoptive child is a child too.
        Some((Predicate::ParentOf, false))
    } else if any(&[
        "brother",
        "sister",
        "bhai",
        "bhaiya",
        "didi",
        "behen",
        "stepbrother",
        "stepsister",
    ]) {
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

/// Ages read from the pair photos: people a generation apart from the owner,
/// and people of about the owner's age.
#[derive(Clone, Debug, Default)]
pub struct Ages {
    pub apart: BTreeSet<String>,
    /// Those of `apart` who are older than the owner.
    pub older: BTreeSet<String>,
    pub similar: BTreeSet<String>,
    /// People most often read as a baby, child or teenager.
    pub minors: BTreeSet<String>,
    /// The owner's life stage read from each pair photo: (photo year, stage
    /// index from baby to older adult). Used when no birth date is known.
    pub owner_stages: Vec<(i32, usize)>,
}

/// The owner's stage of life in a group's years.
enum LifeThen {
    School(&'static str),
    Working(&'static str),
    Unknown,
}

/// Pair-photo readings of the owner's life stage needed in a group's years
/// before they stand in for a birth date.
const MIN_STAGE_READINGS: usize = 2;

/// A guess from library counts. A strong pattern may replace a "friends"
/// reading of the pair photos; a weak one only fills an empty role.
struct LibraryGuess {
    predicate: Predicate,
    other_is_parent: bool,
    strong: bool,
    reason: String,
}

fn years_text(first: i32, last: i32) -> String {
    if first == last {
        format!("in {first}")
    } else {
        format!("between {first} and {last}")
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// A person's birth year from a leading date-of-birth finding, if plausible.
fn birth_year(predictions: &[Prediction], subject: &SubjectRef) -> Option<i32> {
    predictions
        .iter()
        .filter(|p| p.domain == "dates")
        .flat_map(|p| &p.candidates)
        .filter(|c| c.leading && c.predicate == Predicate::DateOfBirth && &c.subject == subject)
        .filter_map(|c| match &c.value {
            CandidateValue::Date {
                value:
                    DateValue::Day { year, .. }
                    | DateValue::Month { year, .. }
                    | DateValue::Year { year, .. },
            } => Some(*year),
            _ => None,
        })
        .filter(|year| (1900..=2100).contains(year))
        .min()
}

/// Birth years of the people in the owner's relationship findings. Empty in
/// a scoped dossier today: scope keeps no date findings for other people, so
/// only an unscoped index (tests) supplies them.
fn others_birth_years(predictions: &[Prediction], owner: &SubjectRef) -> BTreeMap<String, i32> {
    predictions
        .iter()
        .filter(|p| p.domain == "relationships" && p.subjects.contains(owner))
        .filter_map(|p| p.subjects.iter().find(|s| *s != owner))
        .filter_map(|s| Some((s.id.clone(), birth_year(predictions, s)?)))
        .collect()
}

/// Those of `years` in which a person was of adult age: by the birth year
/// when known; else by the life stages read in each year. A year with at
/// least `MIN_STAGE_READINGS` readings is judged by its own median (an even
/// split counts as adult); a year with fewer takes the median of all the
/// shared years' readings, and with too few of those either it counts as
/// adult (nothing says otherwise). Judging year by year keeps the adult
/// years of two people who were first photographed together as teenagers.
fn adult_years(
    years: &BTreeSet<String>,
    born: Option<i32>,
    stages: &[(i32, usize)],
) -> BTreeSet<String> {
    if let Some(born) = born {
        return years
            .iter()
            .filter(|y| y.parse::<i32>().is_ok_and(|y| y - born >= ADULT_AGE))
            .cloned()
            .collect();
    }
    let upper_median = |mut seen: Vec<usize>| {
        seen.sort_unstable();
        (seen.len() >= MIN_STAGE_READINGS).then(|| seen[seen.len() / 2])
    };
    let in_years = |keep: &dyn Fn(&str) -> bool| -> Vec<usize> {
        stages
            .iter()
            .filter(|(year, _)| keep(&year.to_string()))
            .map(|(_, stage)| *stage)
            .collect()
    };
    let overall = upper_median(in_years(&|y| years.contains(y)));
    years
        .iter()
        .filter(|year| {
            upper_median(in_years(&|y| y == year.as_str()))
                .or(overall)
                .is_none_or(|stage| stage >= super::pair_scene::ADULT_STAGE)
        })
        .cloned()
        .collect()
}

/// Ages at which the owner is assumed to be at school or college.
const SCHOOL_AGE: i32 = 5;
/// Working days at the owner's workplace that make someone a likely colleague.
const WORKPLACE_DAYS: usize = 2;
/// Evenings or weekends at the owner's home worth mentioning.
const HOME_VISIT_DAYS: usize = 3;
/// A likely partner needs, beyond the photo counts, this many days
/// photographed at the owner's home in the evening or at a weekend...
const PARTNER_HOME_DAYS: usize = 5;
/// ...or this many trips just the two of them. Counts alone fit a sibling or
/// a best friend too.
const PARTNER_TRIPS: usize = 2;
/// A photo this far from every home of the owner's is on a trip.
const TRIP_KM: f64 = 100.0;
/// Days on one trip are at most this many days apart.
const TRIP_GAP_DAYS: i64 = 2;
/// Photos of just the owner and one person before that person can be the
/// likely partner.
const PARTNER_ALONE: usize = 3;
const STUDY_AGE: i32 = 23;
/// Below this age in a year, that year never supports a partner guess.
const ADULT_AGE: i32 = 18;
/// A work group needs this many photo days, with clearly more of them on
/// working days than chance. Days at random fall on a working day as often
/// as the place's working week allows (5 in 7 with a two-day weekend, 6 in 7
/// with one), so the share must clear that by `WORK_MARGIN` standard errors
/// (about 90% one-sided): with 5 in 7, 0.80 over 44 days, 0.90 over 10.
/// Untuned.
const WORK_DAYS: usize = 6;
const WORK_MARGIN: f64 = 1.28;

fn mostly_weekdays(days: usize, share: f64, chance: f64) -> bool {
    days >= WORK_DAYS
        && share >= chance + WORK_MARGIN * (chance * (1.0 - chance) / days as f64).sqrt()
}
/// Photos of a person alone with the owner's parent before they count as
/// that parent's partner.
const PARENT_PAIR_PHOTOS: usize = 3;
/// Photos with the owner's family before a person counts as family.
const FAMILY_PHOTOS: usize = 3;
/// Rank among the people pictured with the owner within which someone a
/// generation younger, pictured over two or more years, is guessed the
/// owner's child. Untuned.
const CHILD_RANK: usize = 3;

/// Guesses a role from library counts for the owner and each named person
/// whose role is still open, or held only by a "friends" reading of the pair
/// photos that a strong library pattern contradicts:
/// - partner: the person pictured with the owner most, often just the two,
///   across years, and not a generation apart;
/// - second parent: pictured often just with the owner's likely parent;
/// - child: a generation younger (by the pair photos or relationship scenes)
///   and pictured with the owner often across years, or often just with the
///   owner's likely partner;
/// - colleague or classmate: one of a recurring group photographed together in
///   a compact period, by the owner's age then (needs the owner's birth date);
/// - relative: pictured mostly with the owner's likely parents or siblings;
/// - otherwise relative or friend from how often and how long.
///
/// One day of photos together is an occasion, not a relationship: no guess.
/// Family names are never used. First, `drop_minor_partners` removes partner
/// leads that a minor rules out, whatever made them.
pub fn guess_from_library(
    index: &EvidenceIndex,
    predictions: &mut [Prediction],
    ages: &Ages,
) -> Result<()> {
    drop_minor_partners(index, predictions, ages)?;
    library_guesses(index, predictions, ages)
}

/// The final gate on partner leads (a pair-photo reading, a text comparison)
/// that no stated role, typed name or user correction backs: no partner when
/// either person was under adult age in every year they were photographed
/// together, by a birth date or else by life stage, or when the other person
/// reads as a minor. Runs before the library guesses, so the partner they
/// use for in-law and child guesses passes it too.
fn drop_minor_partners(
    index: &EvidenceIndex,
    predictions: &mut [Prediction],
    ages: &Ages,
) -> Result<()> {
    let Some(scope) = index.scope.as_ref() else {
        return Ok(());
    };
    let Some(owner) = scope.owner.as_ref() else {
        return Ok(());
    };
    let partner_role = |p: Predicate| matches!(p, Predicate::PartnerOf | Predicate::SpouseOf);
    let empty = BTreeSet::new();
    let own = index.appearances.get(&owner.id).unwrap_or(&empty);
    let year_of = |photo: &String| {
        index
            .sources
            .get(photo)
            .filter(|s| !s.date_conflict)
            .and_then(|s| s.capture_day.as_deref()?.get(..4).map(String::from))
    };
    let owner_born = birth_year(predictions, owner);
    let others_born = others_birth_years(predictions, owner);
    let mut roots = None;
    for prediction in predictions.iter_mut().filter(|p| {
        p.domain == "relationships"
            && p.subjects.contains(owner)
            && !p
                .derivation
                .dependencies
                .iter()
                .any(|d| d.kind == DependencyKind::UserCorrection)
    }) {
        let Some(other) = prediction.subjects.iter().find(|s| *s != owner).cloned() else {
            continue;
        };
        let unbacked =
            |c: &Candidate| c.leading && partner_role(c.predicate) && c.evidence_tier < 3;
        if !prediction.candidates.iter().any(unbacked) {
            continue;
        }
        let typed = scope
            .named_subject_ids
            .contains(&other.id)
            .then(|| index.entities.get(&other.id))
            .flatten()
            .and_then(|entity| kinship_from_name(&entity.display_label));
        if typed.is_some() {
            continue;
        }
        let empty = BTreeSet::new();
        let years: BTreeSet<String> = own
            .intersection(index.appearances.get(&other.id).unwrap_or(&empty))
            .filter_map(year_of)
            .collect();
        let both_adult = || {
            let owner_adult = adult_years(&years, owner_born, &ages.owner_stages);
            let other_adult = adult_years(&years, others_born.get(&other.id).copied(), &[]);
            owner_adult.intersection(&other_adult).next().is_some()
        };
        // Without a dated photo together, the years say nothing either way.
        if !ages.minors.contains(&other.id) && (years.is_empty() || both_adult()) {
            continue;
        }
        for candidate in &mut prediction.candidates {
            if unbacked(candidate) {
                candidate.assessment = Assessment::Unsupported;
                candidate.assessment_method = "rules_fallback".into();
                candidate.assessment_reason =
                    "Not a partner: one of the two was under adult age in their photos together."
                        .into();
                candidate.model_preference = Some(false);
            }
        }
        let roots = roots.get_or_insert_with(|| units(&index.evidence));
        rank_with_roots(prediction, &index.evidence, roots)?;
    }
    Ok(())
}

/// The library guesses themselves; see [`guess_from_library`].
fn library_guesses(
    index: &EvidenceIndex,
    predictions: &mut [Prediction],
    ages: &Ages,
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
    let empty = BTreeSet::new();
    let photos = |id: &String| index.appearances.get(id).unwrap_or(&empty);
    let mut faces = BTreeMap::<&String, usize>::new();
    let mut in_photo = BTreeMap::<&String, Vec<&String>>::new();
    for (person, photos) in &index.appearances {
        for photo in photos {
            *faces.entry(photo).or_default() += 1;
            in_photo.entry(photo).or_default().push(person);
        }
    }
    // Photos each person shares with the owner, counted once.
    let mut with_owner = BTreeMap::<&String, usize>::new();
    for photo in own {
        for person in in_photo.get(photo).into_iter().flatten() {
            if **person != owner.id {
                *with_owner.entry(*person).or_default() += 1;
            }
        }
    }
    let mut ranked: Vec<usize> = with_owner.values().copied().collect();
    ranked.sort_unstable_by(|a, b| b.cmp(a));
    // 1 for the person pictured with the owner most (ties share the rank).
    let with_owner_rank = |count: usize| 1 + ranked.partition_point(|n| *n > count);
    let alone = |a: &BTreeSet<String>, b: &BTreeSet<String>| {
        a.intersection(b)
            .filter(|p| faces.get(p).copied() == Some(2))
            .count()
    };
    let day = |id: &String| {
        index
            .sources
            .get(id)
            .filter(|s| !s.date_conflict)
            .and_then(|s| s.capture_day.clone())
    };
    // Photos each person shares with the owner, year by year.
    let mut with_owner_years = BTreeMap::<&String, BTreeMap<String, usize>>::new();
    for photo in own {
        let Some(year) = day(photo).and_then(|d| d.get(..4).map(String::from)) else {
            continue;
        };
        for person in in_photo.get(photo).into_iter().flatten() {
            if **person != owner.id {
                *with_owner_years
                    .entry(*person)
                    .or_default()
                    .entry(year.clone())
                    .or_default() += 1;
            }
        }
    }
    // 1 when no one is pictured with the owner more during this person's own
    // years with the owner. Partners of different periods (or at the same
    // time, in separate years) each lead their own years.
    let period_rank = |id: &String| -> usize {
        let Some(mine) = with_owner_years.get(id) else {
            return usize::MAX;
        };
        let within = |years: &BTreeMap<String, usize>| {
            mine.keys()
                .map(|y| years.get(y).copied().unwrap_or(0))
                .sum::<usize>()
        };
        let count = within(mine);
        1 + with_owner_years
            .iter()
            .filter(|(person, years)| **person != id && within(years) > count)
            .count()
    };
    let roots = units(&index.evidence);
    let named_others: BTreeSet<String> = scope
        .named_subject_ids
        .iter()
        .filter(|id| **id != owner.id)
        .cloned()
        .collect();
    // The groups the index linked to the owner. Recomputing over exactly their
    // members gives the same groups with their years and weekday share.
    let grouped: BTreeSet<String> = index
        .evidence
        .values()
        .filter_map(|row| match &row.feature {
            EvidenceFeature::Context {
                feature: ContextFeature::LibraryCircle,
                subjects,
                ..
            } => subjects.iter().find(|s| *s != owner).map(|s| s.id.clone()),
            _ => None,
        })
        .collect();
    let circles = super::circles::find(&index.appearances, &index.sources, &grouped);
    // The owner's homes and workplaces, period by period, from all located
    // photos. Being photographed there in its own time of day (working hours
    // at work; evenings and weekends at home) says more about a person's
    // place in the owner's life than counts alone.
    let bases = super::routine::of_sources(&index.sources);
    let homes: Vec<[f64; 2]> = bases
        .iter()
        .filter(|b| b.kind == super::routine::Kind::Home)
        .map(|b| b.anchor)
        .collect();
    let presence = |id: &String, kind: super::routine::Kind| -> BTreeSet<String> {
        bases
            .iter()
            .filter(|b| b.kind == kind)
            .flat_map(|b| super::routine::presence_days(b, &index.sources, photos(id)))
            .collect()
    };
    let born = birth_year(predictions, owner);
    let others_born = others_birth_years(predictions, owner);
    // The owner's likely parents and siblings as currently led.
    let other_of = |p: &Prediction| p.subjects.iter().find(|s| *s != owner).cloned();
    let mut parents = BTreeSet::new();
    let mut siblings = BTreeSet::new();
    // People with a family role led, and people whose role is settled.
    let mut kin = BTreeSet::new();
    let mut settled = BTreeSet::new();
    for p in predictions
        .iter()
        .filter(|p| p.domain == "relationships" && p.subjects.contains(owner))
    {
        let Some(other) = other_of(p) else { continue };
        for c in p
            .candidates
            .iter()
            .filter(|c| c.leading && relationship_role(c.predicate))
        {
            if matches!(
                c.predicate,
                Predicate::ParentOf
                    | Predicate::SiblingOf
                    | Predicate::RelativeOf
                    | Predicate::CaregiverOf
            ) {
                kin.insert(other.id.clone());
            }
            if !(c.assessment_method == PAIR_SCENE && c.predicate == Predicate::FriendOf) {
                settled.insert(other.id.clone());
            }
            match c.predicate {
                Predicate::ParentOf if c.subject == other => {
                    parents.insert(other.id.clone());
                }
                Predicate::SiblingOf => {
                    siblings.insert(other.id.clone());
                }
                _ => {}
            }
        }
    }
    // Second parent: someone often pictured just with the one likely parent,
    // who also appears with the owner and has no other role settled. Someone
    // who fits the partner pattern is left to the partner rule.
    let partner_like =
        |id: &String, _n: usize| period_rank(id) == 1 && alone(own, photos(id)) >= PARTNER_ALONE;
    let second_parent: Option<(String, usize)> = (parents.len() == 1)
        .then(|| {
            let parent = parents.iter().next()?;
            named_others
                .iter()
                .filter(|id| !parents.contains(*id) && !siblings.contains(*id))
                // Never someone of the owner's age or younger (the owner's own
                // child is often pictured with the owner's parent).
                .filter(|id| {
                    !ages.similar.contains(*id)
                        && !(ages.apart.contains(*id) && !ages.older.contains(*id))
                        && !settled.contains(*id)
                })
                .filter(|id| {
                    with_owner
                        .get(id)
                        .is_some_and(|n| *n > 0 && !partner_like(id, *n))
                })
                .map(|id| (id.clone(), alone(photos(id), photos(parent))))
                .filter(|(id, n)| {
                    let days: BTreeSet<_> = photos(id)
                        .intersection(photos(parent))
                        .filter(|p| faces.get(p).copied() == Some(2))
                        .filter_map(day)
                        .collect();
                    *n >= PARENT_PAIR_PHOTOS && days.len() >= 2
                })
                .max_by_key(|(_, n)| *n)
        })
        .flatten();
    // The role typed during review for a named person, if any.
    let kinship = |id: &String| {
        scope
            .named_subject_ids
            .contains(id)
            .then(|| index.entities.get(id))
            .flatten()
            .and_then(|entity| kinship_from_name(&entity.display_label))
    };
    // Trips just the two of them: days of such photos far from every home,
    // with days close together counted as one trip.
    let trips_alone = |id: &String| {
        let mut away_days: Vec<chrono::NaiveDate> = own
            .intersection(photos(id))
            .filter(|p| faces.get(*p).copied() == Some(2))
            .filter_map(|p| index.sources.get(p))
            .filter(|asset| !asset.gps_conflict && !asset.date_conflict)
            .filter(|asset| {
                asset.gps.is_some_and(|at| {
                    !homes.is_empty()
                        && homes
                            .iter()
                            .all(|home| crate::geography::distance_km(at, *home) > TRIP_KM)
                })
            })
            .filter_map(|asset| {
                chrono::NaiveDate::parse_from_str(asset.capture_day.as_deref()?, "%Y-%m-%d").ok()
            })
            .collect();
        away_days.sort_unstable();
        away_days.dedup();
        away_days
            .windows(2)
            .filter(|w| (w[1] - w[0]).num_days() > TRIP_GAP_DAYS)
            .count()
            + usize::from(!away_days.is_empty())
    };
    // Days at the owner's home or trips just the two of them: without them
    // the partner counts fit a sibling or a best friend as well.
    let shared_life = |id: &String| {
        presence(id, super::routine::Kind::Home).len() >= PARTNER_HOME_DAYS
            || trips_alone(id) >= PARTNER_TRIPS
    };
    // The partner pattern, shared by the partner guess and the partner used
    // for family guesses below. Only years in which both were adults count:
    // photos from childhood never rule out a later partner.
    let partner_fit = |id: &String| {
        let both: BTreeSet<&String> = own.intersection(photos(id)).collect();
        let together = both.len();
        let just_two = alone(own, photos(id));
        let years: BTreeSet<String> = both
            .iter()
            .filter_map(|p| day(p))
            .filter_map(|d| d.get(..4).map(String::from))
            .collect();
        kinship(id).is_none()
            && !ages.apart.contains(id)
            // Only with a reading that they are of similar age: the same
            // counts fit a child, a teenager or a parent.
            && ages.similar.contains(id)
            // Never two young people: similar age includes two teenagers.
            && !ages.minors.contains(id)
            && adult_years(
                &adult_years(&years, born, &ages.owner_stages),
                others_born.get(id).copied(),
                &[],
            )
            .len()
                >= 2
            && just_two >= PARTNER_ALONE
            && just_two * 4 >= together
            && period_rank(id) == 1
    };
    // People whose finding the guesses below may lead, with whether a
    // pair-photo "friends" reading leads it now (only a strong guess, here
    // a partner with a shared life, replaces that).
    let open: BTreeMap<String, bool> = predictions
        .iter()
        .filter(|p| {
            p.domain == "relationships"
                && p.subjects.contains(owner)
                && !p
                    .derivation
                    .dependencies
                    .iter()
                    .any(|d| d.kind == DependencyKind::UserCorrection)
                && p.candidates
                    .iter()
                    .any(|c| c.predicate == Predicate::PartnerOf && !c.support.is_empty())
        })
        .filter_map(|p| {
            let other = other_of(p)?;
            let lead = p
                .candidates
                .iter()
                .find(|c| c.leading && relationship_role(c.predicate));
            match lead {
                None => Some((other.id, false)),
                Some(c)
                    if c.assessment_method == PAIR_SCENE && c.predicate == Predicate::FriendOf =>
                {
                    Some((other.id, true))
                }
                Some(_) => None,
            }
        })
        .collect();
    // The owner's likely partner: one already led as partner, else the one
    // person the partner guess below will lead.
    let partner: Option<String> = predictions
        .iter()
        .filter(|p| p.domain == "relationships" && p.subjects.contains(owner))
        .find(|p| {
            p.candidates
                .iter()
                .any(|c| c.leading && c.predicate == Predicate::PartnerOf)
        })
        .and_then(other_of)
        .map(|s| s.id)
        .or_else(|| {
            named_others
                .iter()
                // Not someone whose role is already settled (a friend the
                // comparison led): the dossier must claim the partner it uses.
                .filter(|id| !kin.contains(*id) && !settled.contains(*id))
                .find(|id| {
                    open.get(*id)
                        .is_some_and(|friends| partner_fit(id) && (!friends || shared_life(id)))
                })
                .cloned()
        });
    // Pictured just with the partner on several days, the way a parent is
    // pictured with a child: the partner's parent, when a generation older.
    let pair_days = |a: &String, b: &String| -> (usize, usize) {
        let shared: Vec<_> = photos(a)
            .intersection(photos(b))
            .filter(|p| faces.get(p).copied() == Some(2))
            .collect();
        let days: BTreeSet<_> = shared.iter().filter_map(|p| day(p)).collect();
        (shared.len(), days.len())
    };
    let in_law = |id: &String| {
        let partner = partner.as_ref()?;
        // Older than the owner, not merely apart: the owner's own child is
        // often pictured just with the partner too.
        if id == partner || !ages.older.contains(id) || kin.contains(id) || settled.contains(id) {
            return None;
        }
        let (n, days) = pair_days(id, partner);
        (n >= PARENT_PAIR_PHOTOS && days >= 2 && n > alone(own, photos(id))).then_some(n)
    };
    // Pictured just with the partner on several days, a generation younger
    // than the owner: the partner's child, and so the owner's child or
    // stepchild.
    let partners_child = |id: &String| {
        let partner = partner.as_ref()?;
        if id == partner || kin.contains(id) || settled.contains(id) {
            return None;
        }
        let (n, days) = pair_days(id, partner);
        (n >= PARENT_PAIR_PHOTOS && days >= 2).then_some(n)
    };
    let family: BTreeSet<String> = parents
        .iter()
        .chain(&siblings)
        .chain(second_parent.iter().map(|(id, _)| id))
        .cloned()
        .collect();
    // Someone else's child: pictured just with another named adult (most
    // likely their own parent) on several days and more often than just with
    // the owner, or with that adult in most of their photos. The adult needs
    // an age reading, so the owner's own children pictured together never
    // rule each other out.
    let others_child = |id: &String| {
        named_others
            .iter()
            .filter(|a| {
                *a != id
                    && Some(*a) != partner.as_ref()
                    && !kin.contains(*a)
                    && !family.contains(*a)
                    && (ages.similar.contains(*a) || ages.older.contains(*a))
            })
            .any(|a| {
                let (n, days) = pair_days(id, a);
                let shared = photos(id).intersection(photos(a)).count();
                (n >= PARENT_PAIR_PHOTOS && days >= 2 && n > alone(own, photos(id)))
                    || shared * 2 > photos(id).len()
            })
    };
    // Photos of a person with the owner's family, when that is at least
    // `FAMILY_PHOTOS` and half of their photos with named people.
    let family_photos = |id: &String| {
        let (mut kin, mut any) = (0, 0);
        for photo in photos(id) {
            let others = in_photo
                .get(photo)
                .into_iter()
                .flatten()
                .filter(|p| **p != id);
            let (mut named, mut family_too) = (false, false);
            for p in others {
                named |= named_others.contains(*p);
                family_too |= family.contains(*p);
            }
            kin += usize::from(family_too);
            any += usize::from(named);
        }
        (kin >= FAMILY_PHOTOS && kin * 2 >= any).then_some(kin)
    };
    // Groups that hold family or someone a generation apart are not the
    // owner's colleagues or classmates (a child's class, a family gathering).
    let own_circles: Vec<_> = circles
        .iter()
        .filter(|c| {
            c.members
                .iter()
                .all(|m| !kin.contains(m) && !family.contains(m) && !ages.apart.contains(m))
        })
        .collect();
    for prediction in predictions.iter_mut().filter(|p| {
        p.domain == "relationships"
            && p.subjects.contains(owner)
            && !p
                .derivation
                .dependencies
                .iter()
                .any(|d| d.kind == DependencyKind::UserCorrection)
    }) {
        let Some(other) = other_of(prediction) else {
            continue;
        };
        let lead = prediction
            .candidates
            .iter()
            .find(|c| c.leading && relationship_role(c.predicate));
        // A model choice, a name or a stated role is kept. Only a pair-photo
        // "friends" reading can give way, and only to a strong pattern.
        let replaceable = match lead {
            None => true,
            Some(c) => c.assessment_method == PAIR_SCENE && c.predicate == Predicate::FriendOf,
        };
        if !replaceable {
            continue;
        }
        let theirs = photos(&other.id);
        let both: BTreeSet<&String> = own.intersection(theirs).collect();
        let days: BTreeSet<_> = both.iter().filter_map(|id| day(id)).collect();
        let undated = both.len() - both.iter().filter(|id| day(id).is_some()).count();
        let years: BTreeSet<_> = days
            .iter()
            .filter_map(|d| d.get(..4).map(String::from))
            .collect();
        let together = both.len();
        let just_two = alone(own, theirs);
        let apart = ages.apart.contains(&other.id);
        // A generation apart and not older: a generation younger.
        let younger = apart && !ages.older.contains(&other.id);
        let named = kinship(&other.id);
        let circle = own_circles
            .iter()
            .find(|c| c.members.contains(&other.id))
            .filter(|_| !apart && family_photos(&other.id).is_none());
        // Working days on which they were photographed at the owner's
        // workplace, when that is a fair share of all their photo days.
        let their_days: BTreeSet<String> = theirs.iter().filter_map(day).collect();
        let at_work = presence(&other.id, super::routine::Kind::Work);
        // Not while the owner was below working age: a weekday-daytime base
        // is then more likely a school or campus.
        let working_age = born.is_none_or(|year| {
            at_work
                .iter()
                .filter_map(|d| d.get(..4)?.parse::<i32>().ok())
                .min()
                .is_none_or(|first| first - year >= STUDY_AGE)
        });
        let workmate = !apart
            && working_age
            && !kin.contains(&other.id)
            && family_photos(&other.id).is_none()
            && at_work.len() >= WORKPLACE_DAYS
            && at_work.len() * 10 >= their_days.len();
        let at_home = presence(&other.id, super::routine::Kind::Home);
        let trips_alone = trips_alone(&other.id);
        let typed = |predicate: Predicate| {
            prediction
                .candidates
                .iter()
                .filter(|c| c.predicate == predicate)
                .flat_map(|c| &c.support)
                .filter(|id| {
                    index.evidence.get(*id).is_some_and(|row| {
                        matches!(&row.feature, EvidenceFeature::Context { feature, .. }
                            if !matches!(feature, ContextFeature::Copresence | ContextFeature::LibraryCircle))
                    })
                })
                .filter_map(|id| roots.get(id))
                .flatten()
                .collect::<BTreeSet<_>>()
                .len()
        };
        let guess = if let Some((predicate, other_is_parent)) = named {
            Some(LibraryGuess {
                predicate,
                other_is_parent,
                strong: true,
                reason: "From the name you gave during review.".into(),
            })
        } else if partner_fit(&other.id) {
            // Without home days or trips just the two of them, the same
            // counts fit a sibling or a best friend: only a rough guess.
            let shared_life = shared_life(&other.id);
            let life = match (
                at_home.len() >= PARTNER_HOME_DAYS,
                trips_alone >= PARTNER_TRIPS,
            ) {
                (true, true) => format!(
                    " Photographed at your home on {} and on {} just the two of you.",
                    plural(at_home.len(), "day"),
                    plural(trips_alone, "trip")
                ),
                (true, false) => format!(
                    " Photographed at your home on {}.",
                    plural(at_home.len(), "day")
                ),
                (false, true) => {
                    format!(" On {} just the two of you.", plural(trips_alone, "trip"))
                }
                (false, false) => String::new(),
            };
            Some(LibraryGuess {
                predicate: Predicate::PartnerOf,
                other_is_parent: false,
                strong: shared_life,
                reason: format!(
                    "Pictured with you more than anyone else in those years: {} over {}, {} of them just the two of you. {}",
                    plural(together, "photo"),
                    plural(years.len(), "year"),
                    just_two,
                    if shared_life {
                        format!(
                            "{} A likely reading, not a confirmed relationship.",
                            life.trim()
                        )
                    } else {
                        "Rarely at your home or travelling just the two of you, so this could as well be a close family member or friend: a rough guess.".to_string()
                    }
                ),
            })
        } else if let Some((_, n)) = second_parent.as_ref().filter(|(id, _)| *id == other.id) {
            // Without a reading that they are a generation older, the
            // pattern alone (an aunt, a family friend) is only a rough guess.
            Some(LibraryGuess {
                predicate: Predicate::ParentOf,
                other_is_parent: true,
                strong: ages.older.contains(&other.id),
                reason: format!(
                    "Often pictured just with your likely parent ({}). {}",
                    plural(*n, "photo"),
                    if ages.older.contains(&other.id) {
                        "A likely reading, not a confirmed relationship."
                    } else {
                        "Treat this as a rough guess."
                    }
                ),
            })
        } else if younger
            && years.len() >= 2
            && (just_two >= PARTNER_ALONE || with_owner_rank(together) <= CHILD_RANK)
            && !others_child(&other.id)
        {
            // The partner pattern, a generation younger: most likely the
            // owner's child (born, adopted or a stepchild), though a niece,
            // nephew or grandchild fits too.
            Some(LibraryGuess {
                predicate: Predicate::ParentOf,
                other_is_parent: false,
                strong: true,
                reason: format!(
                    "A generation younger than you in your photos together, and pictured with you often: {} over {}, {} of them just the two of you. A likely reading, not a confirmed relationship.",
                    plural(together, "photo"),
                    plural(years.len(), "year"),
                    just_two
                ),
            })
        } else if let Some(n) = younger
            .then(|| partners_child(&other.id))
            .flatten()
            .filter(|_| !others_child(&other.id))
        {
            Some(LibraryGuess {
                predicate: Predicate::ParentOf,
                other_is_parent: false,
                strong: true,
                reason: format!(
                    "A generation younger than you and often pictured just with your likely partner ({}). A likely reading, not a confirmed relationship.",
                    plural(n, "photo")
                ),
            })
        } else if let Some(circle) = circle {
            let group = format!(
                "One of {} people you photographed together {}",
                circle.members.len(),
                years_text(circle.first_year, circle.last_year)
            );
            // Where the owner was in life then: from the birth date when a
            // document gives one, else from the owner's life stage in the
            // pair photos of those years. A library without documents still
            // tells colleagues from classmates.
            let stage = || {
                let mut seen: Vec<usize> = ages
                    .owner_stages
                    .iter()
                    .filter(|(year, _)| (circle.first_year..=circle.last_year).contains(year))
                    .map(|(_, stage)| *stage)
                    .collect();
                seen.sort_unstable();
                (seen.len() >= MIN_STAGE_READINGS).then(|| seen[seen.len() / 2])
            };
            let then = match born.map(|year| circle.first_year - year) {
                Some(age) if (SCHOOL_AGE..STUDY_AGE).contains(&age) => {
                    LifeThen::School("when you were of school or college age")
                }
                Some(age) if age >= STUDY_AGE => {
                    LifeThen::Working("after your school or college years")
                }
                Some(_) => LifeThen::Unknown,
                None => match stage() {
                    Some(s) if (1..super::pair_scene::ADULT_STAGE).contains(&s) => {
                        LifeThen::School("when you looked to be of school age in photos")
                    }
                    Some(s) if s >= super::pair_scene::SETTLED_ADULT_STAGE => {
                        LifeThen::Working("when you looked to be past study age in photos")
                    }
                    _ => LifeThen::Unknown,
                },
            };
            // Members photographed at the owner's workplace during working
            // hours: work, whatever the owner's age reads as.
            let at_workplace: BTreeSet<String> = circle
                .members
                .iter()
                .flat_map(|m| presence(m, super::routine::Kind::Work))
                .collect();
            let weekdays =
                mostly_weekdays(circle.days, circle.weekday_share, circle.working_chance);
            match then {
                // For a student the weekday base is the school: there the
                // age decides. Otherwise the workplace does, whatever the age.
                _ if at_workplace.len() >= WORKPLACE_DAYS
                    && !matches!(then, LifeThen::School(_)) =>
                {
                    Some(LibraryGuess {
                        predicate: Predicate::ColleagueOf,
                        other_is_parent: false,
                        strong: true,
                        reason: format!(
                            "{group}, photographed at your workplace during working hours on {}. A likely reading, not a confirmed relationship.",
                            plural(at_workplace.len(), "day")
                        ),
                    })
                }
                LifeThen::School(when) => Some(LibraryGuess {
                    predicate: Predicate::SchoolConnection,
                    other_is_parent: false,
                    strong: true,
                    reason: format!(
                        "{group}, {when}. A likely reading, not a confirmed relationship."
                    ),
                }),
                LifeThen::Working(when) if weekdays => Some(LibraryGuess {
                    predicate: Predicate::ColleagueOf,
                    other_is_parent: false,
                    strong: true,
                    reason: format!(
                        "{group}, mostly on working days and {when}. A likely reading, not a confirmed relationship."
                    ),
                }),
                _ => Some(LibraryGuess {
                    predicate: Predicate::FriendOf,
                    other_is_parent: false,
                    strong: false,
                    reason: format!("{group}. Treat this as a rough guess."),
                }),
            }
        } else if workmate {
            let years: BTreeSet<&str> = at_work.iter().filter_map(|d| d.get(..4)).collect();
            // A weekday-daytime base may be a daycare, a campus or a
            // community centre: only an analysed work setting (an office
            // scene, a professional exchange) makes this a likely reading.
            let work_setting = typed(Predicate::ColleagueOf) >= 1;
            Some(LibraryGuess {
                predicate: Predicate::ColleagueOf,
                other_is_parent: false,
                strong: work_setting,
                reason: format!(
                    "Photographed at your workplace during working hours on {} {}. {}",
                    plural(at_work.len(), "day"),
                    match (years.first(), years.last()) {
                        (Some(a), Some(b)) if a == b => format!("in {a}"),
                        (Some(a), Some(b)) => format!("between {a} and {b}"),
                        _ => String::new(),
                    },
                    if work_setting {
                        "A likely reading, not a confirmed relationship."
                    } else {
                        "Treat this as a rough guess."
                    }
                ),
            })
        } else if days.len() + undated < 2 {
            None
        } else if typed(Predicate::ColleagueOf) >= 2 && typed(Predicate::RelativeOf) == 0 {
            Some(LibraryGuess {
                predicate: Predicate::ColleagueOf,
                other_is_parent: false,
                strong: false,
                reason: "Pictured with you in work settings. Treat this as a rough guess.".into(),
            })
        } else if let Some(n) = in_law(&other.id) {
            Some(LibraryGuess {
                predicate: Predicate::RelativeOf,
                other_is_parent: false,
                strong: true,
                reason: format!(
                    "A generation older and often pictured just with your likely partner ({}): perhaps your partner's parent. A likely reading, not a confirmed relationship.",
                    plural(n, "photo")
                ),
            })
        } else if let Some(n) = family_photos(&other.id) {
            Some(LibraryGuess {
                predicate: Predicate::RelativeOf,
                other_is_parent: false,
                strong: false,
                reason: format!(
                    "Mostly pictured with your family ({} with your likely parents or siblings). Treat this as a rough guess.",
                    plural(n, "photo")
                ),
            })
        } else {
            let counted = format!(
                "Guessed from how often, how long and how exclusively you appear together ({} over {}). Treat this as a rough guess.",
                plural(together, "photo"),
                plural(years.len(), "year")
            );
            let predicate = if apart || (with_owner_rank(together) <= 4 && years.len() >= 3) {
                Predicate::RelativeOf
            } else {
                Predicate::FriendOf
            };
            Some(LibraryGuess {
                predicate,
                other_is_parent: false,
                strong: false,
                reason: counted,
            })
        };
        let Some(mut guess) = guess else { continue };
        if lead.is_some() && !guess.strong {
            continue;
        }
        // Visits to the owner's home are worth saying; they do not decide
        // the role (a flatmate, a relative and a close friend all visit).
        if at_home.len() >= HOME_VISIT_DAYS
            && matches!(guess.predicate, Predicate::FriendOf | Predicate::RelativeOf)
        {
            guess.reason = format!(
                "{} Photographed at your home on {}.",
                guess.reason,
                plural(at_home.len(), "day")
            );
        }
        let wanted_subject = match (guess.predicate, guess.other_is_parent) {
            (Predicate::ParentOf, true) => Some(&other),
            (Predicate::ParentOf, false) => Some(owner),
            _ => None,
        };
        let Some(chosen) = prediction
            .candidates
            .iter()
            .find(|c| {
                c.predicate == guess.predicate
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
                candidate.assessment_method = LIBRARY_PRIOR.into();
                candidate.assessment_reason = guess.reason.clone();
                candidate.model_preference = Some(true);
            } else {
                if candidate.model_preference == Some(true) {
                    candidate.model_preference = Some(false);
                }
                // A replaced pair-photo guess no longer leads on its own.
                if guessed(&candidate.assessment_method) {
                    candidate.assessment_method = "rules_fallback".into();
                    candidate.assessment_reason =
                        "Deterministic evidence; no validated comparison yet".into();
                }
            }
        }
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
                    "From the name you gave during review."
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
    let mut review_only = BTreeSet::new();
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
            // Neither model preference nor rereading the same photo can
            // corroborate an uncertain personal field.
            let sensitive = c.predicate == Predicate::DateOfBirth
                || matches!(&c.value, CandidateValue::Literal { field, .. } if policy::sensitive_field(field));
            if sensitive
                && (support.len() < 2
                    || !chosen_support
                        .iter()
                        .filter_map(|id| evidence.get(id))
                        .any(|row| row.transcription != TranscriptionQuality::UncertainOcr))
            {
                review_only.insert(c.id.clone());
            }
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
        !review_only.contains(&candidate.id)
            && !candidate.support.is_empty()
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
                    "hypothesis-comparison-v8"
                ) && candidate.model_preference == Some(true))
                || guessed(&candidate.assessment_method))
    };
    // Even a preferred reading cannot resolve conflicting source dates.
    // Preserve both alternatives until a correction settles the question.
    let conflict = birth_conflict(prediction, evidence);
    let mut selected = vec![];
    for i in 0..prediction.candidates.len() {
        let c = &prediction.candidates[i];
        if conflict || disputed_holder(c) || !eligible(c) {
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
            prediction
                .candidates
                .iter()
                .find(|c| c.leading && c.assessment_method == LIBRARY_PRIOR)
                .map(|c| c.assessment_reason.clone())
                .filter(|reason| !reason.is_empty())
                .unwrap_or_else(|| "Guessed from how often, how long and how exclusively these two appear together. Treat this as a rough guess.".into())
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
    // Group rows come last, so a large group never pushes someone pictured
    // with the owner out of the owner's neighbour cap.
    let circle_row = |row: &EvidenceRecord| {
        matches!(
            row.feature,
            EvidenceFeature::Context {
                feature: ContextFeature::LibraryCircle,
                ..
            }
        )
    };
    let ordered = index
        .evidence
        .iter()
        .filter(|(_, row)| !circle_row(row))
        .chain(index.evidence.iter().filter(|(_, row)| circle_row(row)));
    for (id, row) in ordered {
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
                    feature: ContextFeature::Copresence | ContextFeature::LibraryCircle,
                    subjects,
                    polarity: Polarity::Positive,
                } => subjects.contains(&left) && subjects.contains(&right),
                _ => false,
            })
            .map(|r| r.id.clone())
            .collect();
        let in_circle = features.iter().any(|r| {
            matches!(&r.feature, EvidenceFeature::Context {
                feature: ContextFeature::LibraryCircle, subjects, polarity: Polarity::Positive,
            } if subjects.contains(&left) && subjects.contains(&right))
        });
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
            let mut roles = vec![
                (Predicate::PartnerOf, &left, &right),
                (Predicate::ParentOf, &left, &right),
                (Predicate::ParentOf, &right, &left),
                (Predicate::SiblingOf, &left, &right),
                (Predicate::RelativeOf, &left, &right),
                (Predicate::FriendOf, &left, &right),
                (Predicate::ColleagueOf, &left, &right),
            ];
            // A recurring group from school or college years can be classmates.
            if in_circle {
                roles.push((Predicate::SchoolConnection, &left, &right));
            }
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
                // Group membership bears only on group roles.
                entry.0.extend(
                    visual_ids
                        .iter()
                        .filter(|id| {
                            matches!(
                                predicate,
                                Predicate::ColleagueOf
                                    | Predicate::SchoolConnection
                                    | Predicate::FriendOf
                            ) || !index.evidence.get(*id).is_some_and(|r| {
                                matches!(
                                    r.feature,
                                    EvidenceFeature::Context {
                                        feature: ContextFeature::LibraryCircle,
                                        ..
                                    }
                                )
                            })
                        })
                        .cloned(),
                );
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
