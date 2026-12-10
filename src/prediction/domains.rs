//! Source-backed identity, institutions, places and dates. Capture time describes
//! observation only; literal fields and stated effective time remain independent.
use super::{
    index::{self, EvidenceIndex},
    *,
};
use anyhow::Result;
use chrono::{Datelike, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "life-domain-policy-v1";
const PROPAGATED: &str = "proposed-field-binding-v1";
const MAX_LINK_NEIGHBORS: usize = 32;

pub fn normalize_name(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| {
            if c.is_alphanumeric()
                || ('\u{0300}'..='\u{036f}').contains(&c)
                || ('\u{0900}'..='\u{097f}').contains(&c)
            {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Printed labels determine field identity; an institution alone is not enrolment.
pub fn canonical_field(kind: &str, label: &str) -> String {
    let label = normalize_name(label);
    match label.as_str() {
        "name" | "holder name" | "employee name" | "student name" | "patient name" | "नाम" => {
            "name"
        }
        "dob"
        | "date of birth"
        | "birth date"
        | "जन्म तारीख dob"
        | "जन्म तिथि"
        | "जन्म तारीख"
        | "जन्मतिथि" => "date_of_birth",
        "employer" | "employer name" | "employed by" | "नियोक्ता" | "नियोक्ता का नाम" => {
            "employer"
        }
        "job title" | "designation" | "occupation" => "job_title",
        "employment status" => "employment_status",
        "institution" | "school" | "college" | "university" => "institution",
        "enrolled at" | "student at" => "enrolled_at",
        "qualification" | "degree" | "course" | "योग्यता" | "शैक्षणिक योग्यता" => {
            "qualification"
        }
        "email" | "e mail" | "email address" => "email",
        "phone" | "phone number" | "telephone" | "mobile" => "phone",
        "address" | "residential address" | "permanent address" | "present address" => {
            "documentary_address"
        }
        "valid from" | "effective from" => "effective_start",
        "valid until" | "valid to" | "expiry date" | "expires" => "effective_end",
        "employment start" | "joining date" => "employment_start",
        "employment end" | "leaving date" => "employment_end",
        "enrolment date" | "enrollment date" => "education_start",
        "graduation date" => "education_end",
        "wedding date" | "date of marriage" => "wedding_date",
        "birthday" | "birthday date" => "birthday_window",
        "anniversary" | "anniversary date" => "anniversary_window",
        "birthday celebration" => "birthday_celebration",
        "anniversary celebration" => "anniversary_celebration",
        "issuer" | "issuing authority" => "identifier_issuer",
        "identifier type" | "document type" => "identifier_type",
        _ => match kind {
            "birth_date" | "date_of_birth" => "date_of_birth",
            "identification" => "identifier_value",
            "address" => "documentary_address",
            "employment" => "employment_record",
            "education" => "education_record",
            "event" => "occasion",
            "phone" => "phone",
            "email" => "email",
            "name" => "name",
            _ => return kind.into(),
        },
    }
    .into()
}

/// Deterministic Gregorian parser. Ambiguous numeric order, missing digits and
/// unconverted calendars retain the complete literal rather than guessing.
pub fn parse_date_literal(literal: &str) -> DateValue {
    let text = literal.trim();
    for format in [
        "%Y-%m-%d",
        "%Y/%m/%d",
        "%d %B %Y",
        "%d %b %Y",
        "%B %d, %Y",
        "%b %d, %Y",
        "%d-%b-%Y",
    ] {
        if let Ok(date) = NaiveDate::parse_from_str(text, format) {
            return day(date);
        }
    }
    if text.len() == 7
        && text.as_bytes().get(4) == Some(&b'-')
        && let (Ok(year), Ok(month)) = (text[..4].parse::<i32>(), text[5..].parse::<u8>())
        && (1..=12).contains(&month)
    {
        return DateValue::Month {
            year,
            month,
            calendar: "gregorian".into(),
        };
    }
    if text.len() == 4
        && text.bytes().all(|c| c.is_ascii_digit())
        && let Ok(year) = text.parse()
    {
        return DateValue::Year {
            year,
            calendar: "gregorian".into(),
        };
    }
    DateValue::Unknown {
        literal: Some(literal.into()),
        calendar: None,
    }
}
fn day(date: NaiveDate) -> DateValue {
    DateValue::Day {
        year: date.year(),
        month: date.month() as u8,
        day: date.day() as u8,
        calendar: "gregorian".into(),
        source_offset: None,
    }
}
fn known(date: &DateValue) -> bool {
    !matches!(date, DateValue::Unknown { .. })
}
fn dependency(row: &EvidenceRecord) -> Dependency {
    Dependency {
        id: row.id.clone(),
        revision: row.id.clone(),
        kind: DependencyKind::Observed,
    }
}
fn derived(base: &EvidenceRecord, feature: EvidenceFeature, version: &str) -> EvidenceRecord {
    let mut row = base.clone();
    row.id.clear();
    row.feature = feature;
    row.producer_version = version.into();
    row.dependencies.insert(dependency(base));
    row
}
fn entity(
    index: &mut EvidenceIndex,
    kind: SubjectKind,
    id: String,
    label: String,
    origin: EntityOrigin,
    source: Option<&EvidenceRecord>,
) -> Result<SubjectRef> {
    let subject = SubjectRef {
        kind,
        id: id.clone(),
        generation: VERSION.into(),
        membership_revision: None,
    };
    index.entities.entry(id.clone()).or_insert(DossierEntity {
        subject: subject.clone(),
        entity_revision: fingerprint(&(kind, &id))?,
        display_label: label,
        aliases: vec![],
        origin,
        owner: false,
        source_subject_links: source
            .map(|r| BTreeSet::from([dependency(r)]))
            .unwrap_or_default(),
        thumbnail_source: None,
        distinct_days: 0,
        coverage: index::coverage(),
    });
    Ok(subject)
}
pub(crate) fn organization(
    index: &mut EvidenceIndex,
    source: &str,
    name: &str,
    evidence: &EvidenceRecord,
) -> Result<SubjectRef> {
    entity(
        index,
        SubjectKind::Organization,
        format!(
            "document-organization-{}",
            fingerprint(&(source, normalize_name(name)))?
        ),
        name.into(),
        EntityOrigin::SourceOrganization,
        Some(evidence),
    )
}

#[derive(Clone)]
struct Nomination {
    domain: String,
    slot: String,
    subjects: Vec<SubjectRef>,
    effective: Period,
    candidates: Vec<Candidate>,
    evidence: BTreeSet<String>,
}
#[allow(clippy::too_many_arguments)] // Typed candidate construction keeps direction and period explicit.
fn nominate(
    out: &mut BTreeMap<String, Nomination>,
    domain: &str,
    slot: &str,
    predicate: Predicate,
    subject: SubjectRef,
    object: Option<SubjectRef>,
    value: CandidateValue,
    effective: Period,
    support: BTreeSet<String>,
    opposition: BTreeSet<String>,
    binding: BindingReliability,
) -> Result<()> {
    let subjects: Vec<_> = std::iter::once(subject.clone())
        .chain(object.clone())
        .collect();
    let key = fingerprint(&(domain, slot, &subjects, &effective))?;
    let n = out.entry(key.clone()).or_insert(Nomination {
        domain: domain.into(),
        slot: slot.into(),
        subjects,
        effective,
        candidates: vec![],
        evidence: BTreeSet::new(),
    });
    n.evidence
        .extend(support.iter().chain(&opposition).cloned());
    let id = format!("candidate-{}", fingerprint(&(&key, predicate, &value))?);
    if let Some(c) = n.candidates.iter_mut().find(|c| c.id == id) {
        c.support.extend(support);
        c.opposition.extend(opposition);
        c.binding = c.binding.min(binding);
    } else {
        n.candidates.push(Candidate {
            id,
            predicate,
            subject,
            object,
            value,
            role_group: slot.into(),
            compatible_with: BTreeSet::new(),
            support,
            opposition,
            binding,
            assessment: Assessment::Plausible,
            assessment_method: "rules_fallback".into(),
            model_preference: None,
            assessment_reason: "Deterministic source-backed candidate".into(),
            evidence_tier: 0,
            net_independent_support: 0,
            leading: false,
        });
    }
    Ok(())
}
fn observed(index: &EvidenceIndex, sources: &BTreeSet<String>) -> Period {
    let dates: BTreeMap<_, _> = sources
        .iter()
        .filter_map(|id| {
            let source = index.sources.get(id)?;
            Some((source.capture_day.clone()?, index::capture_date(source)?))
        })
        .collect();
    Period {
        start: dates.first_key_value().map(|(_, d)| d.clone()),
        end: dates.last_key_value().map(|(_, d)| d.clone()),
    }
}
fn materialize(
    index: &EvidenceIndex,
    previous: &[Prediction],
    nominations: BTreeMap<String, Nomination>,
    model: &str,
) -> Result<Vec<Prediction>> {
    // This materialization pass reads a fixed evidence index. Reuse its copy /
    // episode grouping for every question instead of reconstructing it per card.
    let examples = relationships::SourceExamples::new(&index.evidence);
    let mut groups = BTreeMap::<String, Vec<Nomination>>::new();
    for mut n in nominations.into_values() {
        if !scope::allows_subjects(index, &n.domain, &n.subjects) {
            continue;
        }
        // Provider capture-period keys partition this pass only. Persisted
        // semantic period identity is reconciled from source overlap below.
        if n.slot.starts_with("site-role/") {
            n.slot = "site-role".into();
        }
        let key = fingerprint(&(
            &n.domain,
            &n.slot,
            n.subjects
                .iter()
                .map(SubjectRef::semantic_key)
                .collect::<Vec<_>>(),
        ))?;
        groups.entry(key).or_default().push(n);
    }
    let mut prior_by_question = BTreeMap::<String, Vec<PeriodSegment>>::new();
    for p in previous {
        let key = fingerprint(&(
            &p.domain,
            &p.semantic_slot,
            p.subjects
                .iter()
                .map(SubjectRef::semantic_key)
                .collect::<Vec<_>>(),
        ))?;
        prior_by_question
            .entry(key)
            .or_default()
            .push(p.period.clone());
    }
    let mut output = vec![];
    for (key, mut group) in groups {
        group.sort_by_key(|n| n.evidence.first().cloned());
        let observed_rows: Vec<_> = group
            .iter()
            .map(|n| {
                let sources: BTreeSet<_> = n
                    .evidence
                    .iter()
                    .filter_map(|id| index.evidence.get(id))
                    .flat_map(|r| &r.root_sources)
                    .cloned()
                    .collect();
                (observed(index, &sources), n.evidence.clone(), sources)
            })
            .collect();
        let periods = segments::reconcile_sources(
            prior_by_question
                .get(&key)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            &observed_rows,
            &key,
        )?;
        for (mut n, mut period) in group.into_iter().zip(periods) {
            // Explicit effective bounds cite the source-local date rows as well
            // as the field. They never become supporting evidence for its role.
            if n.effective != Period::default() {
                for row in index
                    .evidence
                    .values()
                    .filter(|r| !r.root_sources.is_disjoint(&period.source_ids))
                {
                    if let EvidenceFeature::Date {
                        subject: Some(subject),
                        value,
                        role,
                    } = &row.feature
                        && n.subjects.contains(subject)
                        && (role.ends_with("_start") || role.ends_with("_end"))
                        && (n.effective.start.as_ref() == Some(value)
                            || n.effective.end.as_ref() == Some(value))
                    {
                        n.evidence.insert(row.id.clone());
                    }
                }
            }
            period.evidence_ids = n.evidence.clone();
            period.effective = n.effective;
            let source_examples = examples.select(&period.source_ids, policy::MAX_EXAMPLES);
            let mut p = Prediction {
                id: String::new(), revision: String::new(), domain: n.domain, semantic_slot: n.slot,
                subjects: n.subjects, period, candidates: n.candidates,
                derivation: Derivation { input_hash: fingerprint(&(&n.evidence, VERSION))?,
                    dependencies: n.evidence.iter().filter_map(|id| index.evidence.get(id)).flat_map(|r| r.dependencies.iter().cloned()).collect(),
                    policy_version: VERSION.into(), model_version: model.into(), prompt_version: policy::COMPARISON.into() },
                wording: String::new(), detail: "Source-backed prediction; observed time is separate from stated effective time.".into(),
                source_examples,
            };
            p.id = p.semantic_id()?;
            for c in &mut p.candidates {
                c.id = format!(
                    "candidate-{}",
                    fingerprint(&(
                        &p.id,
                        c.predicate,
                        c.subject.semantic_key(),
                        c.object.as_ref().map(SubjectRef::semantic_key),
                        &c.value
                    ))?
                );
            }
            let roster = p.candidates.clone();
            for c in &mut p.candidates {
                c.compatible_with = roster
                    .iter()
                    .filter(|other| {
                        other.id != c.id && relationships::compatible(c.predicate, other.predicate)
                    })
                    .map(|other| other.id.clone())
                    .collect();
            }
            output.push(p);
        }
    }
    relationships::rank_all(&mut output, &index.evidence)?;
    for p in &output {
        p.validate(&index.evidence)?;
    }
    Ok(output)
}
fn date_rows(index: &EvidenceIndex) -> BTreeMap<String, Vec<&EvidenceRecord>> {
    let mut lookup = BTreeMap::<String, Vec<&EvidenceRecord>>::new();
    for row in index
        .evidence
        .values()
        .filter(|r| matches!(r.feature, EvidenceFeature::Date { .. }))
    {
        for source in &row.root_sources {
            lookup.entry(source.clone()).or_default().push(row);
        }
    }
    lookup
}
fn stated_period(
    dates: &BTreeMap<String, Vec<&EvidenceRecord>>,
    row: &EvidenceRecord,
    subject: &SubjectRef,
    domain: &str,
) -> Period {
    let mut starts = BTreeMap::new();
    let mut ends = BTreeMap::new();
    for source in row
        .root_sources
        .iter()
        .flat_map(|s| dates.get(s).into_iter().flatten())
    {
        if let EvidenceFeature::Date {
            value,
            subject: Some(s),
            role,
        } = &source.feature
        {
            if s != subject || !known(value) {
                continue;
            }
            let start = role == "effective_start" || role == &format!("{domain}_start");
            let end = role == "effective_end" || role == &format!("{domain}_end");
            if start {
                starts.insert(fingerprint(value).unwrap_or_default(), value.clone());
            }
            if end {
                ends.insert(fingerprint(value).unwrap_or_default(), value.clone());
            }
        }
    }
    // Conflicting printed bounds are not silently resolved by capture recency.
    Period {
        start: (starts.len() == 1).then(|| starts.into_values().next().unwrap()),
        end: (ends.len() == 1).then(|| ends.into_values().next().unwrap()),
    }
}

fn enrich_literal_features(index: &mut EvidenceIndex, include_projected: bool) -> Result<()> {
    let originals: Vec<_> = index
        .evidence
        .values()
        .filter(|r| r.producer_version != PROPAGATED || include_projected)
        .cloned()
        .collect();
    for row in &originals {
        if let EvidenceFeature::LiteralField {
            field,
            literal,
            subject,
            document_role,
            ..
        } = &row.feature
        {
            if field == "name"
                && let Some(e) = index.entities.get_mut(&subject.id)
            {
                let alias = Alias {
                    literal: literal.clone(),
                    normalized: normalize_name(literal),
                    evidence_ids: BTreeSet::from([row.id.clone()]),
                    dependencies: BTreeSet::from([dependency(row)]),
                };
                if !e.aliases.contains(&alias) {
                    e.aliases.push(alias);
                    e.aliases.sort_by(|a, b| {
                        (&a.normalized, &a.literal).cmp(&(&b.normalized, &b.literal))
                    });
                }
                e.entity_revision =
                    fingerprint(&(&e.subject, &e.aliases, &e.source_subject_links))?;
            }
            if matches!(field.as_str(), "employer" | "enrolled_at")
                && matches!(document_role.as_str(), "holder" | "employee" | "student")
                && let Some(source) = row.root_sources.first()
            {
                let org = organization(index, source, literal, row)?;
                index.insert(derived(
                    row,
                    EvidenceFeature::Statement {
                        predicate: if field == "employer" {
                            Predicate::EmployedBy
                        } else {
                            Predicate::EnrolledAt
                        },
                        subject: subject.clone(),
                        object: Some(org),
                        polarity: Polarity::Positive,
                        literal: literal.clone(),
                        speaker: None,
                    },
                    VERSION,
                ))?;
            }
            if matches!(
                field.as_str(),
                "date_of_birth"
                    | "wedding_date"
                    | "birthday_window"
                    | "anniversary_window"
                    | "birthday_celebration"
                    | "anniversary_celebration"
                    | "effective_start"
                    | "effective_end"
                    | "employment_start"
                    | "employment_end"
                    | "education_start"
                    | "education_end"
            ) {
                index.insert(derived(
                    row,
                    EvidenceFeature::Date {
                        value: parse_date_literal(literal),
                        subject: Some(subject.clone()),
                        role: field.clone(),
                    },
                    VERSION,
                ))?;
            }
        }
    }
    Ok(())
}

fn literal_candidates(
    index: &EvidenceIndex,
    nominations: &mut BTreeMap<String, Nomination>,
) -> Result<()> {
    let dates = date_rows(index);
    for row in index.evidence.values() {
        match &row.feature {
            EvidenceFeature::LiteralField {
                field,
                literal,
                subject,
                document_role,
                ..
            } => {
                // An issuer's footer contact is retained in evidence, never attached
                // as the holder's contact. Unknown subject roles stay source-local.
                if matches!(field.as_str(), "phone" | "email")
                    && !matches!(
                        document_role.as_str(),
                        "holder" | "recipient" | "employee" | "student" | "named_person"
                    )
                {
                    continue;
                }
                let (domain, predicate) = match field.as_str() {
                    "job_title" => ("work_education", Predicate::JobTitle),
                    "qualification" => ("work_education", Predicate::Qualification),
                    "employment_status" | "employment_record" | "education_record"
                    | "institution" => ("work_education", Predicate::IdentityField),
                    "name"
                    | "identifier_value"
                    | "identifier_type"
                    | "identifier_issuer"
                    | "documentary_address"
                    | "phone"
                    | "email" => ("identity", Predicate::IdentityField),
                    "occasion" => ("dates", Predicate::Occasion),
                    _ => continue,
                };
                nominate(
                    nominations,
                    domain,
                    field,
                    predicate,
                    subject.clone(),
                    None,
                    CandidateValue::Literal {
                        field: field.clone(),
                        value: literal.clone(),
                        document_role: document_role.clone(),
                    },
                    stated_period(
                        &dates,
                        row,
                        subject,
                        if matches!(
                            field.as_str(),
                            "qualification" | "education_record" | "institution"
                        ) {
                            "education"
                        } else if domain == "work_education" {
                            "employment"
                        } else {
                            "identity"
                        },
                    ),
                    BTreeSet::from([row.id.clone()]),
                    BTreeSet::new(),
                    row.binding,
                )?;
            }
            EvidenceFeature::Statement {
                predicate,
                subject,
                object,
                polarity,
                ..
            } if matches!(
                predicate,
                Predicate::EmployedBy
                    | Predicate::EnrolledAt
                    | Predicate::WorksAtSite
                    | Predicate::StudiesAtSite
                    | Predicate::LivesAt
                    | Predicate::PlannedTravel
            ) =>
            {
                let domain = match predicate {
                    Predicate::EmployedBy | Predicate::EnrolledAt => "work_education",
                    Predicate::PlannedTravel => "travel",
                    _ => "places",
                };
                let slot = serde_json::to_value(predicate)?
                    .as_str()
                    .unwrap()
                    .to_string();
                let (support, opposition) = match polarity {
                    Polarity::Positive => (BTreeSet::from([row.id.clone()]), BTreeSet::new()),
                    Polarity::Negative => (BTreeSet::new(), BTreeSet::from([row.id.clone()])),
                    Polarity::Neutral => continue,
                };
                nominate(
                    nominations,
                    domain,
                    &slot,
                    *predicate,
                    subject.clone(),
                    object.clone(),
                    CandidateValue::Role,
                    stated_period(
                        &dates,
                        row,
                        subject,
                        if *predicate == Predicate::EnrolledAt {
                            "education"
                        } else {
                            "employment"
                        },
                    ),
                    support,
                    opposition,
                    row.binding,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Minimal circular Gregorian window across explicit celebrant dates. Party
/// shifts add seven days on each side; unrelated seasonal recurrence is excluded.
pub fn recurring_window(values: &[DateValue]) -> Option<DateValue> {
    let mut years = BTreeSet::new();
    let mut days = BTreeSet::new();
    for value in values {
        if let DateValue::Day {
            year,
            month,
            day,
            calendar,
            ..
        } = value
        {
            if calendar != "gregorian" {
                return None;
            }
            years.insert(*year);
            days.insert(NaiveDate::from_ymd_opt(2000, (*month).into(), (*day).into())?.ordinal0());
        }
    }
    if years.len() < 2 || days.is_empty() {
        return None;
    }
    let days: Vec<_> = days.into_iter().collect();
    let (gap_index, gap) = (0..days.len())
        .map(|i| (i, (days[(i + 1) % days.len()] + 366 - days[i]) % 366))
        .max_by_key(|(i, gap)| (*gap, std::cmp::Reverse(*i)))?;
    let width = if days.len() == 1 { 0 } else { 366 - gap };
    if width > 21 {
        return None;
    }
    let start_day = (days[(gap_index + 1) % days.len()] + 366 - 7) % 366;
    let end_day = (days[gap_index] + 7) % 366;
    let start = NaiveDate::from_yo_opt(2000, start_day + 1)?;
    let end = NaiveDate::from_yo_opt(2000, end_day + 1)?;
    Some(DateValue::RecurringWindow {
        start: MonthDay {
            month: start.month() as u8,
            day: start.day() as u8,
        },
        end: MonthDay {
            month: end.month() as u8,
            day: end.day() as u8,
        },
        wraps_year: start_day > end_day,
        calendar: "gregorian".into(),
        conversion_provenance: Some(
            "explicit-celebrant-dates;gregorian-leap-calendar;party-shift-7-days-v1".into(),
        ),
    })
}

fn dates(index: &mut EvidenceIndex, nominations: &mut BTreeMap<String, Nomination>) -> Result<()> {
    let rows: Vec<_> = index.evidence.values().cloned().collect();
    let mut celebrations = BTreeMap::<(SubjectRef, String), Vec<EvidenceRecord>>::new();
    for row in &rows {
        let EvidenceFeature::Date {
            value,
            subject: Some(subject),
            role,
        } = &row.feature
        else {
            continue;
        };
        let predicate = match role.as_str() {
            "date_of_birth" => Predicate::DateOfBirth,
            "wedding_date" => Predicate::WeddingDate,
            "birthday_window" if matches!(value, DateValue::RecurringWindow { .. }) => {
                Predicate::BirthdayWindow
            }
            "anniversary_window" if matches!(value, DateValue::RecurringWindow { .. }) => {
                Predicate::AnniversaryWindow
            }
            "birthday_celebration" | "anniversary_celebration" => {
                celebrations
                    .entry((subject.clone(), role.clone()))
                    .or_default()
                    .push(row.clone());
                Predicate::Occasion
            }
            _ => continue,
        };
        nominate(
            nominations,
            "dates",
            role,
            predicate,
            subject.clone(),
            None,
            CandidateValue::Date {
                value: value.clone(),
            },
            Period::default(),
            BTreeSet::from([row.id.clone()]),
            BTreeSet::new(),
            row.binding,
        )?;
    }
    for ((subject, role), rows) in celebrations {
        let values: Vec<_> = rows
            .iter()
            .filter_map(|r| {
                if let EvidenceFeature::Date { value, .. } = &r.feature {
                    Some(value.clone())
                } else {
                    None
                }
            })
            .collect();
        let Some(value) = recurring_window(&values) else {
            continue;
        };
        let mut combined = rows[0].clone();
        combined.feature = EvidenceFeature::Date {
            value: value.clone(),
            subject: Some(subject.clone()),
            role: if role == "birthday_celebration" {
                "birthday_window"
            } else {
                "anniversary_window"
            }
            .into(),
        };
        combined.producer_version = VERSION.into();
        for row in &rows {
            combined.sources.extend(row.sources.iter().cloned());
            combined
                .root_sources
                .extend(row.root_sources.iter().cloned());
            combined.copy_units.extend(row.copy_units.iter().cloned());
            combined
                .episode_units
                .extend(row.episode_units.iter().cloned());
            combined.dependencies.insert(dependency(row));
            combined.binding = combined.binding.min(row.binding);
            if row.transcription == TranscriptionQuality::UncertainOcr {
                combined.transcription = TranscriptionQuality::UncertainOcr;
            }
        }
        let binding = combined.binding;
        let id = index.insert(combined)?;
        let (slot, predicate) = if role == "birthday_celebration" {
            ("birthday_window", Predicate::BirthdayWindow)
        } else {
            ("anniversary_window", Predicate::AnniversaryWindow)
        };
        nominate(
            nominations,
            "dates",
            slot,
            predicate,
            subject,
            None,
            CandidateValue::Date { value },
            Period::default(),
            BTreeSet::from([id]),
            BTreeSet::new(),
            binding,
        )?;
    }
    Ok(())
}

fn spatial(
    index: &mut EvidenceIndex,
    nominations: &mut BTreeMap<String, Nomination>,
) -> Result<()> {
    let inventory = crate::model::Inventory {
        format: crate::model::FORMAT.into(),
        run_id: String::new(),
        snapshot: String::new(),
        complete: true,
        coverage: Default::default(),
        assets: index.sources.values().cloned().collect(),
        issues: vec![],
    };
    let units = crate::evidence_units::build(&inventory);
    let mut by_source = BTreeMap::<String, Vec<EvidenceRecord>>::new();
    for row in index
        .evidence
        .values()
        .filter(|r| r.producer_version != VERSION)
    {
        if matches!(
            row.feature,
            EvidenceFeature::Context {
                feature: ContextFeature::ScenePresence
                    | ContextFeature::DomesticScene
                    | ContextFeature::WorkplaceScene
                    | ContextFeature::EducationalScene,
                ..
            }
        ) {
            for source in &row.root_sources {
                by_source
                    .entry(source.clone())
                    .or_default()
                    .push(row.clone());
            }
        }
    }
    let mut canonical = BTreeMap::<String, BTreeSet<SubjectRef>>::new();
    for row in index.evidence.values() {
        if let EvidenceFeature::Context {
            feature: ContextFeature::GeographicRecurrence,
            subjects,
            polarity: Polarity::Positive,
        } = &row.feature
        {
            for subject in subjects.iter().filter(|s| s.kind == SubjectKind::Place) {
                for source in &row.root_sources {
                    canonical
                        .entry(source.clone())
                        .or_default()
                        .insert(subject.clone());
                }
            }
        }
    }
    for site in &units.places {
        let mut partitions = BTreeMap::<SubjectRef, BTreeSet<String>>::new();
        let mut fallback_sources = BTreeSet::new();
        for source in &site.source_ids {
            match canonical.get(source) {
                Some(places) if places.len() == 1 => {
                    partitions
                        .entry(places.first().unwrap().clone())
                        .or_default()
                        .insert(source.clone());
                }
                None => {
                    fallback_sources.insert(source.clone());
                }
                _ => {} // Ambiguous spatial attribution remains unresolved.
            }
        }
        if !fallback_sources.is_empty() {
            let place = entity(
                index,
                SubjectKind::Place,
                site.id.clone(),
                format!("Location {:.4}, {:.4}", site.anchor[0], site.anchor[1]),
                EntityOrigin::Geographic,
                None,
            )?;
            partitions.insert(place, fallback_sources);
        }
        for (place, allowed_sources) in partitions {
            for period in &site.periods {
                let mut grouped = BTreeMap::<(SubjectRef, String), Vec<EvidenceRecord>>::new();
                for source in period
                    .source_ids
                    .iter()
                    .filter(|s| allowed_sources.contains(*s))
                {
                    for row in by_source.get(source).into_iter().flatten() {
                        if let EvidenceFeature::Context {
                            feature,
                            subjects,
                            polarity: Polarity::Positive,
                        } = &row.feature
                        {
                            for subject in subjects.iter().filter(|s| s.kind == SubjectKind::Person)
                            {
                                let kind = match feature {
                                    ContextFeature::ScenePresence => "visit",
                                    ContextFeature::DomesticScene => "home",
                                    ContextFeature::WorkplaceScene => "work",
                                    _ => continue,
                                };
                                let mut linked = derived(
                                    row,
                                    EvidenceFeature::Context {
                                        feature: *feature,
                                        subjects: vec![subject.clone(), place.clone()],
                                        polarity: Polarity::Positive,
                                    },
                                    VERSION,
                                );
                                linked.id = linked.content_id()?;
                                grouped
                                    .entry((subject.clone(), kind.into()))
                                    .or_default()
                                    .push(linked);
                            }
                        }
                    }
                }
                for ((subject, kind), rows) in grouped {
                    let episodes: BTreeSet<_> =
                        rows.iter().flat_map(|r| &r.episode_units).collect();
                    let days: BTreeSet<_> = rows
                        .iter()
                        .flat_map(|r| &r.root_sources)
                        .filter_map(|s| index.sources.get(s)?.capture_day.clone())
                        .collect();
                    if kind != "visit" && (episodes.len() < 2 || days.len() < 3) {
                        continue;
                    }
                    let binding = rows.iter().map(|r| r.binding).min().unwrap();
                    let support = rows
                        .into_iter()
                        .map(|r| index.insert(r))
                        .collect::<Result<BTreeSet<_>>>()?;
                    let predicate = match kind.as_str() {
                        "home" => Predicate::LivesAt,
                        "work" => Predicate::WorksAtSite,
                        _ => Predicate::Visits,
                    };
                    // Stable provider period separates returns after a long gap; no end
                    // of residence/employment is inferred from the absence itself.
                    nominate(
                        nominations,
                        "places",
                        &format!("site-role/{}", period.id),
                        predicate,
                        subject,
                        Some(place.clone()),
                        CandidateValue::Role,
                        Period::default(),
                        support,
                        BTreeSet::new(),
                        binding,
                    )?;
                }
            }
        }
    }
    for episode in units.episodes.iter().filter(|e| e.away_candidate) {
        let trip = entity(
            index,
            SubjectKind::Episode,
            episode.id.clone(),
            format!("Observed travel {}–{}", episode.first, episode.last),
            EntityOrigin::Episode,
            None,
        )?;
        let mut attendance = BTreeMap::<SubjectRef, BTreeSet<String>>::new();
        for source in &episode.source_ids {
            for row in by_source.get(source).into_iter().flatten() {
                if let EvidenceFeature::Context {
                    feature: ContextFeature::ScenePresence,
                    subjects,
                    polarity: Polarity::Positive,
                } = &row.feature
                {
                    for subject in subjects {
                        let id = index.insert(derived(
                            row,
                            EvidenceFeature::Context {
                                feature: ContextFeature::ScenePresence,
                                subjects: vec![subject.clone(), trip.clone()],
                                polarity: Polarity::Positive,
                            },
                            VERSION,
                        ))?;
                        attendance.entry(subject.clone()).or_default().insert(id);
                    }
                }
            }
        }
        for (subject, support) in attendance {
            nominate(
                nominations,
                "travel",
                "episode-attendance",
                Predicate::TravelAttendance,
                subject,
                Some(trip.clone()),
                CandidateValue::Association {
                    status: "observed_appearance".into(),
                },
                Period::default(),
                support,
                BTreeSet::new(),
                BindingReliability::SourceBound,
            )?;
        }
    }
    Ok(())
}

/// Names nominate bounded alternatives; corroboration is required before any
/// proposed field propagation. Evidence-created aliases cannot use display names.
fn associations(
    index: &mut EvidenceIndex,
    previous: &[Prediction],
    model: &str,
) -> Result<Vec<Prediction>> {
    let mut names = BTreeMap::<String, BTreeSet<String>>::new();
    let mut fields = BTreeMap::<String, BTreeMap<(String, String), Vec<EvidenceRecord>>>::new();
    for row in index
        .evidence
        .values()
        .filter(|r| r.producer_version != PROPAGATED)
    {
        if let EvidenceFeature::LiteralField {
            field,
            literal,
            normalized,
            subject,
            ..
        } = &row.feature
        {
            let value = normalized
                .clone()
                .unwrap_or_else(|| normalize_name(literal));
            fields
                .entry(subject.id.clone())
                .or_default()
                .entry((field.clone(), value.clone()))
                .or_default()
                .push(row.clone());
            if field == "name" && !value.is_empty() {
                names.entry(value).or_default().insert(subject.id.clone());
            }
        }
    }
    for e in index.entities.values() {
        for alias in &e.aliases {
            if !alias.evidence_ids.is_empty() {
                names
                    .entry(alias.normalized.clone())
                    .or_default()
                    .insert(e.subject.id.clone());
            }
        }
    }
    let mut pairs = BTreeSet::new();
    let mut degree = BTreeMap::<String, usize>::new();
    for ids in names.into_values() {
        let ids: Vec<_> = ids.into_iter().collect();
        for (position, a) in ids.iter().enumerate() {
            for b in ids.iter().skip(position + 1).take(MAX_LINK_NEIGHBORS) {
                if degree.get(a).copied().unwrap_or(0) >= MAX_LINK_NEIGHBORS
                    || degree.get(b).copied().unwrap_or(0) >= MAX_LINK_NEIGHBORS
                {
                    continue;
                }
                if pairs.insert((a.clone(), b.clone())) {
                    *degree.entry(a.clone()).or_default() += 1;
                    *degree.entry(b.clone()).or_default() += 1;
                }
            }
        }
    }
    let mut nominations = BTreeMap::new();
    for (a, b) in pairs {
        let (Some(left), Some(right), Some(lf), Some(rf)) = (
            index.entities.get(&a),
            index.entities.get(&b),
            fields.get(&a),
            fields.get(&b),
        ) else {
            continue;
        };
        if left.subject.kind != right.subject.kind {
            continue;
        }
        let matching: Vec<_> = lf
            .iter()
            .filter(|(key, _)| {
                rf.contains_key(*key)
                    && matches!(
                        key.0.as_str(),
                        "name"
                            | "date_of_birth"
                            | "identifier_value"
                            | "documentary_address"
                            | "employer"
                            | "institution"
                    )
            })
            .collect();
        if matching.is_empty() {
            continue;
        }
        let corroborated = matching.iter().any(|(key, _)| key.0 != "name");
        let mut rows: Vec<_> = matching
            .iter()
            .flat_map(|(key, rows)| rows.iter().chain(rf[*key].iter()))
            .collect();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        rows.dedup_by(|a, b| a.id == b.id);
        let mut combined = rows[0].clone();
        combined.feature = EvidenceFeature::Context {
            feature: ContextFeature::IdentityCorroboration,
            subjects: vec![left.subject.clone(), right.subject.clone()],
            polarity: Polarity::Positive,
        };
        combined.producer_version = "document-association-v1".into();
        combined.binding = if corroborated {
            BindingReliability::ProposedMultisignal
        } else {
            BindingReliability::Ambiguous
        };
        for row in rows {
            combined.sources.extend(row.sources.iter().cloned());
            combined
                .root_sources
                .extend(row.root_sources.iter().cloned());
            combined.copy_units.extend(row.copy_units.iter().cloned());
            combined
                .episode_units
                .extend(row.episode_units.iter().cloned());
            combined.dependencies.insert(dependency(row));
            if row.transcription == TranscriptionQuality::UncertainOcr {
                combined.transcription = TranscriptionQuality::UncertainOcr;
            }
        }
        let subject = left.subject.clone();
        let object = right.subject.clone();
        let binding = combined.binding;
        let id = index.insert(combined)?;
        nominate(
            &mut nominations,
            "identity",
            "document-subject-association",
            Predicate::SameSubjectAs,
            subject,
            Some(object),
            CandidateValue::Association {
                status: if corroborated {
                    "proposed_multisignal"
                } else {
                    "name_only_unresolved"
                }
                .into(),
            },
            Period::default(),
            BTreeSet::from([id]),
            BTreeSet::new(),
            binding,
        )?;
    }
    materialize(index, previous, nominations, model)
}

fn propagate(index: &mut EvidenceIndex, links: &[Prediction]) -> Result<()> {
    let mut originals = BTreeMap::<String, Vec<EvidenceRecord>>::new();
    for row in index
        .evidence
        .values()
        .filter(|r| r.producer_version != PROPAGATED)
    {
        if let EvidenceFeature::LiteralField { subject, .. } = &row.feature {
            originals
                .entry(subject.id.clone())
                .or_default()
                .push(row.clone());
        }
    }
    for link in links {
        for c in link
            .candidates
            .iter()
            .filter(|c| c.binding == BindingReliability::ProposedMultisignal)
        {
            let Some(other) = &c.object else {
                continue;
            };
            for (source, target) in [(&c.subject, other), (other, &c.subject)] {
                if !index
                    .entities
                    .get(&target.id)
                    .is_some_and(|e| e.origin == EntityOrigin::FaceCluster)
                {
                    continue;
                }
                for row in originals.get(&source.id).into_iter().flatten() {
                    let EvidenceFeature::LiteralField {
                        field,
                        literal,
                        normalized,
                        subject,
                        document_role,
                    } = &row.feature
                    else {
                        continue;
                    };
                    if subject != source || field == "name" {
                        continue;
                    }
                    let mut proposed = derived(
                        row,
                        EvidenceFeature::LiteralField {
                            field: field.clone(),
                            literal: literal.clone(),
                            normalized: normalized.clone(),
                            subject: target.clone(),
                            document_role: document_role.clone(),
                        },
                        PROPAGATED,
                    );
                    proposed.binding = proposed
                        .binding
                        .min(BindingReliability::ProposedMultisignal);
                    proposed.dependencies.insert(Dependency {
                        id: link.id.clone(),
                        revision: link.revision.clone(),
                        kind: DependencyKind::Predicted,
                    });
                    index.insert(proposed)?;
                }
            }
        }
    }
    Ok(())
}

pub fn derive(
    index: &mut EvidenceIndex,
    previous: &[Prediction],
    model: &str,
) -> Result<Vec<Prediction>> {
    enrich_literal_features(index, false)?;
    let mut predictions = associations(index, previous, model)?;
    propagate(index, &predictions)?;
    enrich_literal_features(index, true)?;
    let mut nominations = BTreeMap::new();
    literal_candidates(index, &mut nominations)?;
    dates(index, &mut nominations)?;
    spatial(index, &mut nominations)?;
    predictions.extend(materialize(index, previous, nominations, model)?);
    refresh_wording(index, &mut predictions);
    for domain in ["identity", "work_education", "places", "travel", "dates"] {
        let mut examined = BTreeMap::<String, BTreeSet<String>>::new();
        for p in predictions.iter().filter(|p| p.domain == domain) {
            for subject in &p.subjects {
                examined
                    .entry(subject.id.clone())
                    .or_default()
                    .extend(p.period.source_ids.iter().cloned());
            }
        }
        for e in index.entities.values_mut() {
            let count = examined.get(&e.subject.id).map_or(0, BTreeSet::len);
            e.coverage.insert(
                domain.into(),
                DomainCoverage {
                    state: if count == 0 {
                        CoverageState::NoEvidence
                    } else {
                        CoverageState::Assessed
                    },
                    reason: if count == 0 {
                        "No attributable evidence in examined sources"
                    } else {
                        "Saved source evidence assessed; proposed attribution remains uncertain"
                    }
                    .into(),
                    examined_sources: count,
                },
            );
        }
    }
    index.providers.insert(
        "life_domains".into(),
        ProviderState::Available {
            version: VERSION.into(),
        },
    );
    index.revision = index.analytical_revision()?;
    Ok(predictions)
}

pub fn date_label(value: &DateValue) -> String {
    match value {
        DateValue::Day {
            year, month, day, ..
        } => format!("{year:04}-{month:02}-{day:02}"),
        DateValue::Month { year, month, .. } => format!("{year:04}-{month:02}"),
        DateValue::Year { year, .. } => year.to_string(),
        DateValue::RecurringWindow { start, end, .. } => format!(
            "around {:02}-{:02} to {:02}-{:02} each year",
            start.month, start.day, end.month, end.day
        ),
        DateValue::Unknown { literal, .. } => {
            literal.clone().unwrap_or_else(|| "date unknown".into())
        }
    }
}
pub fn refresh_wording(index: &EvidenceIndex, predictions: &mut [Prediction]) {
    for p in predictions
        .iter_mut()
        .filter(|p| p.derivation.policy_version == VERSION)
        .filter(|p| {
            !p.derivation
                .dependencies
                .iter()
                .any(|d| d.kind == DependencyKind::UserCorrection)
        })
    {
        p.wording = p
            .candidates
            .iter()
            .filter(|c| c.leading)
            .map(|c| {
                let object = c
                    .object
                    .as_ref()
                    .and_then(|o| index.entities.get(&o.id))
                    .map(|e| e.display_label.as_str())
                    .unwrap_or("unresolved subject");
                match &c.value {
                    CandidateValue::Literal { field, value, .. } => {
                        format!("{}: {value}", field.replace('_', " "))
                    }
                    CandidateValue::Date { value } => format!(
                        "{}: {}",
                        match c.predicate {
                            Predicate::DateOfBirth => "Recorded date of birth",
                            Predicate::WeddingDate => "Recorded wedding date",
                            Predicate::BirthdayWindow => "Likely birthday",
                            Predicate::AnniversaryWindow => "Likely anniversary",
                            _ => "Celebration date",
                        },
                        date_label(value)
                    ),
                    _ => format!(
                        "{} · {object}",
                        match c.predicate {
                            Predicate::EmployedBy => "Employment recorded",
                            Predicate::EnrolledAt => "Enrolment recorded",
                            Predicate::LivesAt => "Possible home",
                            Predicate::WorksAtSite => "Possible workplace",
                            Predicate::StudiesAtSite => "Study location recorded",
                            Predicate::Visits => "Observed visits",
                            Predicate::TravelAttendance => "Observed travel appearance",
                            Predicate::PlannedTravel => "Planned travel",
                            Predicate::SameSubjectAs
                                if c.binding == BindingReliability::Ambiguous =>
                                "Possible same-name subject",
                            Predicate::SameSubjectAs => "Proposed identity association",
                            _ => "Source-backed association",
                        }
                    ),
                }
            })
            .collect::<Vec<_>>()
            .join(" · ");
    }
}
