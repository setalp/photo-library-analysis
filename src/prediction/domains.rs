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

/// Countries (as the bundled place names spell them) whose documents print
/// numeric dates month first. Most of the world prints day first.
const MONTH_FIRST: &[&str] = &[
    "United States",
    "Philippines",
    "Micronesia",
    "Marshall Islands",
    "Palau",
    "American Samoa",
    "Guam",
    "Northern Mariana Islands",
    "Puerto Rico",
    "U.S. Virgin Islands",
    "Belize",
];

/// Whether a document photographed at `source` most likely prints numeric
/// dates month first: from the country where it was taken, otherwise from
/// the country of most of the library's located photos. Callers reading
/// many dates share one [`DateOrder`] instead.
#[cfg(test)]
pub(crate) fn month_first(
    sources: &BTreeMap<String, crate::model::Asset>,
    source: Option<&str>,
) -> bool {
    DateOrder::default().month_first(sources, source)
}

/// The country of a photo's own, unconflicted location.
fn photo_country(asset: &crate::model::Asset) -> Option<String> {
    asset
        .gps
        .filter(|_| !asset.gps_conflict)
        .and_then(|[lat, lon]| crate::localities::resolve(lat, lon))
        .map(|place| place.country)
}

/// Whether most of the library's located photos are from a country that
/// writes numeric dates month first.
fn library_month_first(sources: &BTreeMap<String, crate::model::Asset>) -> bool {
    // Up to 500 located photos spread evenly over the library, so one trip
    // early in the id order cannot decide it.
    let located: Vec<_> = sources
        .values()
        .filter(|a| a.gps.is_some() && !a.gps_conflict)
        .collect();
    let step = located.len().div_ceil(500).max(1);
    let mut counts = BTreeMap::<String, usize>::new();
    for country in located.into_iter().step_by(step).filter_map(photo_country) {
        *counts.entry(country).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .is_some_and(|(country, _)| MONTH_FIRST.contains(&country.as_str()))
}

/// [`month_first`] for many documents of one library: the library's usual
/// country is worked out once, the first time a document without its own
/// location needs it. Use one per pass over an unchanged set of sources.
#[derive(Default)]
pub(crate) struct DateOrder {
    library: std::cell::OnceCell<bool>,
}

impl DateOrder {
    pub(crate) fn month_first(
        &self,
        sources: &BTreeMap<String, crate::model::Asset>,
        source: Option<&str>,
    ) -> bool {
        match source.and_then(|s| sources.get(s)).and_then(photo_country) {
            Some(country) => MONTH_FIRST.contains(&country.as_str()),
            None => *self.library.get_or_init(|| library_month_first(sources)),
        }
    }
}

/// Zero of each common decimal-digit script (Unicode `Nd` blocks of ten).
const DIGIT_ZEROS: [u32; 36] = [
    0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6, 0x0D66,
    0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90,
    0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
];

/// The text with every decimal digit, in any script (Arabic-Indic,
/// Devanagari, Bengali, full-width and so on), written as an ASCII digit.
pub(crate) fn ascii_digits(text: &str) -> String {
    text.chars()
        .map(|c| {
            let code = c as u32;
            DIGIT_ZEROS
                .iter()
                .find(|zero| (**zero..**zero + 10).contains(&code))
                .and_then(|zero| char::from_digit(code - zero, 10))
                .unwrap_or(c)
        })
        .collect()
}

/// Numeric day, month and four-digit year separated by `/`, `-` or `.`, in
/// the order the document's country uses, or the other order when only that
/// one is a valid date. A year written first ("1990.02.01", "1990. 2. 1.")
/// is always year, month, day. Years outside 1900-2060 are left alone: Bikram
/// Sambat (now 208x) and Hijri (now 14xx) dates are not Gregorian.
fn numeric_day(text: &str, month_first: bool) -> Option<NaiveDate> {
    let text = text.trim().strip_suffix('.').unwrap_or(text.trim());
    let parts: Vec<&str> = text.split(['/', '-', '.']).map(str::trim).collect();
    let [a, b, c] = parts.as_slice() else {
        return None;
    };
    if ![a, b, c]
        .iter()
        .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let short = |p: &str| p.len() <= 2;
    let gregorian = |year: &str| {
        year.parse::<i32>()
            .ok()
            .filter(|y| year.len() == 4 && (1900..=2060).contains(y))
    };
    if short(a) && short(b) {
        let year = gregorian(c)?;
        let (a, b): (u32, u32) = (a.parse().ok()?, b.parse().ok()?);
        let (day_first, other) = (
            NaiveDate::from_ymd_opt(year, b, a),
            NaiveDate::from_ymd_opt(year, a, b),
        );
        return if month_first {
            other.or(day_first)
        } else {
            day_first.or(other)
        };
    }
    if short(b) && short(c) {
        return NaiveDate::from_ymd_opt(gregorian(a)?, b.parse().ok()?, c.parse().ok()?);
    }
    None
}

/// "1990年2月1日" (Chinese, Japanese) or "1990년 2월 1일" (Korean).
fn cjk_day(text: &str) -> Option<NaiveDate> {
    let numbers: Vec<u32> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let marked = (text.contains('年') && text.contains('月') && text.contains('日'))
        || (text.contains('년') && text.contains('월') && text.contains('일'));
    match numbers.as_slice() {
        [year, month, day] if marked && *year >= 1900 => {
            NaiveDate::from_ymd_opt(*year as i32, *month, *day)
        }
        _ => None,
    }
}

/// A day, a month written as a word and a four-digit year in a common
/// European language: "12. März 1985", "12 de março de 1985", "1er mai 1990".
fn named_month_day(text: &str) -> Option<NaiveDate> {
    const MONTHS: [&[&str]; 12] = [
        &["jan", "ene", "janv", "gen", "ocak", "januari"],
        &["feb", "fev", "fév", "févr", "fevr", "şubat", "februari"],
        &[
            "mar", "mär", "maart", "marz", "märz", "março", "marzo", "mars", "mart", "maret",
        ],
        &["apr", "abr", "avr", "nisan", "april"],
        &["may", "mai", "mayo", "maio", "mag", "mei", "mayıs"],
        &["jun", "juin", "junio", "junho", "giu", "haziran", "juni"],
        &["jul", "juil", "julio", "julho", "lug", "temmuz", "juli"],
        &["aug", "ago", "août", "aout", "agosto", "ağustos", "agustus"],
        &[
            "sep",
            "set",
            "sept",
            "septiembre",
            "setembro",
            "settembre",
            "eylül",
        ],
        &[
            "oct", "okt", "out", "octubre", "outubro", "ottobre", "octobre", "ekim", "oktober",
        ],
        &[
            "nov",
            "noviembre",
            "novembro",
            "novembre",
            "kasım",
            "november",
        ],
        &[
            "dec",
            "dic",
            "dez",
            "déc",
            "diciembre",
            "dezembro",
            "dicembre",
            "décembre",
            "aralık",
            "dezember",
            "desember",
        ],
    ];
    // Letters compared without case, accents or the dotted/dotless i, so
    // "NİSAN", "ARALIK" and "Eylül" all match.
    let fold = |word: &str| -> String {
        word.to_lowercase()
            .chars()
            .filter(|c| *c != '\u{307}')
            .map(|c| match c {
                'ı' | 'í' | 'ì' | 'î' | 'ï' => 'i',
                'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
                'é' | 'è' | 'ê' | 'ë' => 'e',
                'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
                'ú' | 'ù' | 'û' | 'ü' => 'u',
                'ç' => 'c',
                'ğ' => 'g',
                'ş' | 'ș' => 's',
                'ñ' => 'n',
                other => other,
            })
            .collect()
    };
    let month_of = |word: &str| {
        let word = fold(word);
        MONTHS.iter().position(|names| {
            names.iter().any(|n| {
                let n = fold(n);
                word == n || (n.chars().count() >= 3 && word.starts_with(&n))
            })
        })
    };
    // "MAR/MARS" on a bilingual document is one month in two languages:
    // the first names it, and the second, if it names one, the same month.
    let month = |word: &str| match word.split_once('/') {
        None => month_of(word),
        Some((first, second)) if !second.contains('/') => {
            let month = month_of(first)?;
            month_of(second).is_none_or(|m| m == month).then_some(month)
        }
        Some(_) => None,
    };
    let read = |separators: &[char]| -> Option<NaiveDate> {
        let words: Vec<&str> = text
            .split(|c: char| c.is_whitespace() || separators.contains(&c))
            .filter(|w| {
                !w.is_empty() && !matches!(w.to_lowercase().as_str(), "de" | "del" | "of" | "the")
            })
            .collect();
        let [d, m, y] = words.as_slice() else {
            return None;
        };
        let day: u32 = d
            .trim_end_matches(|c: char| c.is_alphabetic())
            .parse()
            .ok()?;
        let year: i32 = y.parse().ok().filter(|y| (1900..=2060).contains(y))?;
        NaiveDate::from_ymd_opt(year, month(m)? as u32 + 1, day)
    };
    read(&['.', ',', '/', '-']).or_else(|| read(&['.', ',', '-']))
}

/// The date in a bilingual or labelled literal such as
/// "जन्म तिथि/DOB: 05/08/1990". A literal holding two dates (a period, or
/// issue and expiry) is not one date and is left alone.
fn labelled_numeric_day(text: &str, month_first: bool) -> Option<NaiveDate> {
    let mut dates = text
        .split(|c: char| c.is_whitespace() || c == ':')
        .filter_map(|part| numeric_day(part, month_first));
    let date = dates.next()?;
    dates.next().is_none().then_some(date)
}

/// Deterministic Gregorian parser. Missing digits and unconverted calendars
/// retain the complete literal rather than guessing.
pub fn parse_date_literal(literal: &str) -> DateValue {
    parse_date_in(literal, false)
}

/// As [`parse_date_literal`], reading numeric dates month first when the
/// document comes from a country that writes them so.
pub fn parse_date_in(literal: &str, month_first: bool) -> DateValue {
    let digits = ascii_digits(literal);
    let text = digits.trim();
    if let Some(date) =
        numeric_day(text, month_first).or_else(|| labelled_numeric_day(text, month_first))
    {
        return day(date);
    }
    if let Some(date) = cjk_day(text).or_else(|| named_month_day(text)) {
        return day(date);
    }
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
            // "%Y" also takes a two-digit year ("12-Mar-85" as the year 85):
            // read it as two digits, in the usual century window.
            // A two-digit year first ("05/06/03") could as well be a day:
            // left unread rather than guessed.
            if date.year() < 100 {
                if format.starts_with("%Y") {
                    continue;
                }
                if let Ok(date) = NaiveDate::parse_from_str(text, &format.replace("%Y", "%y")) {
                    return day(date);
                }
                continue;
            }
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
    /// What the reader is told this rests on, ahead of the photo counts.
    reason: String,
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
) -> Result<String> {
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
        reason: String::new(),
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
    Ok(key)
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
                id: String::new(),
                revision: String::new(),
                domain: n.domain,
                semantic_slot: n.slot,
                subjects: n.subjects,
                period,
                candidates: n.candidates,
                derivation: Derivation {
                    input_hash: fingerprint(&(&n.evidence, VERSION))?,
                    dependencies: n
                        .evidence
                        .iter()
                        .filter_map(|id| index.evidence.get(id))
                        .flat_map(|r| r.dependencies.iter().cloned())
                        .collect(),
                    policy_version: VERSION.into(),
                    model_version: model.into(),
                    prompt_version: policy::COMPARISON.into(),
                },
                wording: String::new(),
                detail: n.reason.clone(),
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
                        other.id != c.id && relationships::compatible_candidates(c, other)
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
    let period = Period {
        start: (starts.len() == 1).then(|| starts.into_values().next().unwrap()),
        end: (ends.len() == 1).then(|| ends.into_values().next().unwrap()),
    };
    // A misread pair that ends before it starts is dropped whole: neither
    // date can be trusted, and one bad document must not stop the report.
    if period.validate().is_err() {
        return Period {
            start: None,
            end: None,
        };
    }
    period
}

fn enrich_literal_features(index: &mut EvidenceIndex, include_projected: bool) -> Result<()> {
    // Inserting evidence rows leaves the sources unchanged.
    let order = DateOrder::default();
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
                        value: parse_date_in(
                            literal,
                            order.month_first(
                                &index.sources,
                                row.root_sources.first().map(String::as_str),
                            ),
                        ),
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

/// An ID number's letters and digits, in any script, upper-cased, with
/// digits of every script written as ASCII: the same number printed with or
/// without spaces or dashes, or in another script's digits, gives one key.
fn id_key(literal: &str) -> String {
    ascii_digits(literal)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_uppercase)
        .collect()
}

/// Each person's ID-number keys mapped to the key of the finding they belong
/// to. Keys of the same length (six or more characters) that differ in one
/// character are one number
/// read two ways (a misread digit): they share the key read most often, so
/// the readings compete in one finding instead of making two.
fn identifier_keys(index: &EvidenceIndex) -> BTreeMap<(SubjectRef, String), String> {
    let mut counts = BTreeMap::<(SubjectRef, String), usize>::new();
    for row in index.evidence.values() {
        if let EvidenceFeature::LiteralField {
            field,
            literal,
            subject,
            ..
        } = &row.feature
            && field == "identifier_value"
        {
            *counts
                .entry((subject.clone(), id_key(literal)))
                .or_default() += 1;
        }
    }
    // Short keys differing in one character are too often two different
    // numbers to merge.
    let misread = |a: &str, b: &str| {
        a.chars().count() >= 6
            && a.chars().count() == b.chars().count()
            && a.chars().zip(b.chars()).filter(|(x, y)| x != y).count() == 1
    };
    // Most-read first, so each key joins the most-read reading near it.
    let mut ranked: Vec<_> = counts.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let mut out = BTreeMap::new();
    let mut leaders: Vec<&(SubjectRef, String)> = vec![];
    for (key, _) in ranked {
        let leader = leaders
            .iter()
            .find(|l| l.0 == key.0 && misread(&l.1, &key.1))
            .copied();
        match leader {
            Some(leader) => {
                out.insert(key.clone(), leader.1.clone());
            }
            None => {
                leaders.push(key);
                out.insert(key.clone(), key.1.clone());
            }
        }
    }
    out
}

/// A short digest standing for an ID-number key in a finding's slot, so the
/// number itself is not repeated in slots sent to the comparison model or
/// exported.
fn identifier_slot(key: &str) -> String {
    crate::model::digest(key.as_bytes())[..12].to_string()
}

fn literal_candidates(
    index: &EvidenceIndex,
    nominations: &mut BTreeMap<String, Nomination>,
) -> Result<()> {
    let dates = date_rows(index);
    let id_keys = identifier_keys(index);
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
                if matches!(
                    field.as_str(),
                    "phone" | "email" | "payment_card" | "bank_account"
                ) && !matches!(
                    document_role.as_str(),
                    "holder" | "recipient" | "employee" | "student" | "named_person"
                ) {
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
                    | "email"
                    | "payment_card"
                    | "bank_account" => ("identity", Predicate::IdentityField),
                    "occasion" => ("dates", Predicate::Occasion),
                    _ => continue,
                };
                // Different ID numbers (a national ID and a driving licence,
                // say) are separate findings, not rival readings of one; a
                // number read one character differently stays a rival reading.
                let slot = if field == "identifier_value" {
                    id_keys
                        .get(&(subject.clone(), id_key(literal)))
                        .filter(|key| !key.is_empty())
                        .map_or_else(
                            || field.clone(),
                            |key| format!("identifier_value/{}", identifier_slot(key)),
                        )
                } else {
                    field.clone()
                };
                nominate(
                    nominations,
                    domain,
                    &slot,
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

/// The year of the library's latest dated photo: no one in it was born later.
/// Read from the photos, not the clock, so a rerun gives the same answer.
fn latest_year(index: &EvidenceIndex) -> i32 {
    index
        .sources
        .values()
        .filter(|a| !a.date_conflict)
        .filter_map(|a| a.capture_day.as_deref()?.get(..4)?.parse().ok())
        .max()
        .unwrap_or(9999)
}

/// A birth year a living library owner or their people could have.
fn plausible_birth(value: &DateValue, this_year: i32) -> Option<bool> {
    match value {
        DateValue::Day { year, .. }
        | DateValue::Month { year, .. }
        | DateValue::Year { year, .. } => Some((1900..=this_year).contains(year)),
        _ => None,
    }
}

fn dates(index: &mut EvidenceIndex, nominations: &mut BTreeMap<String, Nomination>) -> Result<()> {
    let rows: Vec<_> = index.evidence.values().cloned().collect();
    let this_year = latest_year(index);
    // People with a readable, plausible date of birth: an unreadable one for
    // them ("01/03/1090", a misread year) adds nothing.
    let dated: BTreeSet<SubjectRef> = rows
        .iter()
        .filter_map(|row| match &row.feature {
            EvidenceFeature::Date {
                value,
                subject: Some(subject),
                role,
            } if role == "date_of_birth" && plausible_birth(value, this_year) == Some(true) => {
                Some(subject.clone())
            }
            _ => None,
        })
        .collect();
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
            "date_of_birth" if plausible_birth(value, this_year) == Some(false) => continue,
            "date_of_birth"
                if plausible_birth(value, this_year).is_none() && dated.contains(subject) =>
            {
                continue;
            }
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

/// Yearly dates and major events from how busy the library is (see
/// `photo_dates`). A yearly date is kept only when it matches the owner's
/// documented date of birth or one of the owner's closest people is in its
/// photos in several years; an event only when two of them are there.
fn photo_dates(
    index: &mut EvidenceIndex,
    nominations: &mut BTreeMap<String, Nomination>,
) -> Result<()> {
    use super::photo_dates as pd;
    let Some(scope) = index.scope.clone() else {
        return Ok(());
    };
    let Some(owner) = scope.owner.clone() else {
        return Ok(());
    };
    let empty = BTreeSet::new();
    let own = index.appearances.get(&owner.id).unwrap_or(&empty);
    // The owner's closest people: the five named people most often in
    // photos with them.
    let mut ranked: Vec<(usize, &String)> = scope
        .named_subject_ids
        .iter()
        .filter(|id| **id != owner.id)
        .filter_map(|id| Some((index.appearances.get(id)?.intersection(own).count(), id)))
        .filter(|(n, _)| *n > 0)
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let close: BTreeMap<String, BTreeSet<String>> = ranked
        .iter()
        .take(5)
        .map(|(_, id)| {
            let days = index.appearances[*id]
                .iter()
                .filter_map(|s| index.sources.get(s))
                .filter(|a| !a.date_conflict)
                .filter_map(|a| a.capture_day.clone())
                .collect();
            ((*id).clone(), days)
        })
        .collect();
    let name = |id: &String| {
        index
            .entities
            .get(id)
            .map(|e| e.display_label.clone())
            .unwrap_or_else(|| "someone close to you".into())
    };
    // Month and day of the owner's documented, plausible date of birth.
    let birthdays: BTreeSet<(u32, u32)> = index
        .evidence
        .values()
        .filter_map(|row| match &row.feature {
            EvidenceFeature::Date {
                value: DateValue::Day {
                    year, month, day, ..
                },
                subject: Some(subject),
                role,
            } if role == "date_of_birth"
                && subject == &owner
                && (1900..=latest_year(index)).contains(year) =>
            {
                Some((u32::from(*month), u32::from(*day)))
            }
            _ => None,
        })
        .collect();
    let counts = pd::day_counts(&index.sources);
    // Photos of each day the counts used, for citing: never a screenshot, a
    // scan or a hand-typed date the count left out. A day cites a photo
    // showing someone close first, then a camera-dated one.
    let counted = pd::counted(&index.sources);
    let with_close: BTreeSet<&String> = close
        .keys()
        .filter_map(|id| index.appearances.get(id))
        .flatten()
        .collect();
    let mut by_day = BTreeMap::<String, Vec<&crate::model::Asset>>::new();
    for asset in index
        .sources
        .values()
        .filter(|a| counted.contains_key(&a.id))
    {
        if let Some(day) = &asset.capture_day {
            by_day.entry(day.clone()).or_default().push(asset);
        }
    }
    let cite = |days: &[String]| -> Vec<crate::model::Asset> {
        let photos: Vec<_> = days
            .iter()
            .filter_map(|d| {
                by_day.get(d)?.iter().min_by_key(|a| {
                    (
                        !with_close.contains(&a.id),
                        !counted.get(&a.id).copied().unwrap_or(false),
                        a.id.clone(),
                    )
                })
            })
            .map(|a| (*a).clone())
            .collect();
        let step = photos.len().div_ceil(12).max(1);
        photos.into_iter().step_by(step).collect()
    };
    let units = crate::evidence_units::build(&crate::model::Inventory {
        format: crate::model::FORMAT.into(),
        run_id: String::new(),
        snapshot: String::new(),
        complete: true,
        coverage: Default::default(),
        assets: index.sources.values().cloned().collect(),
        issues: vec![],
    });
    let mut planned = vec![];
    for date in pd::yearly(&counts) {
        let center = NaiveDate::from_ymd_opt(2000, date.month, date.day).unwrap();
        let near = |(m, d): &(u32, u32)| {
            NaiveDate::from_ymd_opt(2000, *m, *d).is_some_and(|b| {
                let gap = (b - center).num_days().rem_euclid(366);
                gap.min(366 - gap) <= 2
            })
        };
        let (start, end) = (
            center - chrono::Duration::days(1),
            center + chrono::Duration::days(1),
        );
        let value = DateValue::RecurringWindow {
            start: MonthDay {
                month: start.month() as u8,
                day: start.day() as u8,
            },
            end: MonthDay {
                month: end.month() as u8,
                day: end.day() as u8,
            },
            wraps_year: start.year() != end.year(),
            calendar: "gregorian".into(),
            conversion_provenance: Some(format!("{};busy-photo-days", pd::VERSION)),
        };
        let busier = format!(
            "Your photos are far busier around this date in {} different years",
            date.years
        );
        // Each yearly date is its own finding; a birthday window joins the
        // owner's one birthday finding.
        let (slot, predicate, subject, reason) = if birthdays.iter().any(near) {
            (
                "birthday_window".to_string(),
                Predicate::BirthdayWindow,
                owner.clone(),
                format!("{busier}, and it matches the date of birth on your documents."),
            )
        } else if let Some((id, years)) = pd::person_of(&date, &close) {
            (
                format!("recurring_date/{:02}-{:02}", date.month, date.day),
                Predicate::Occasion,
                // A date in the owner's life; the reason names who is there.
                owner.clone(),
                format!(
                    "{busier}, with {} in them in {years} of those years: perhaps a birthday or an anniversary. A pattern in your photos, not a confirmed date.",
                    name(id)
                ),
            )
        } else {
            continue;
        };
        planned.push((
            slot,
            predicate,
            subject,
            value,
            reason,
            date.busy_days.clone(),
        ));
    }
    for event in pd::events(&pd::event_counts(&index.sources))
        .into_iter()
        .filter(|e| pd::people_at(e, &close).len() >= 2)
        .take(pd::max_events())
    {
        let people: Vec<String> = pd::people_at(&event, &close)
            .into_iter()
            .map(name)
            .collect();
        let peak = NaiveDate::parse_from_str(&event.peak, "%Y-%m-%d")?;
        let value = DateValue::Day {
            year: peak.year(),
            month: peak.month() as u8,
            day: peak.day() as u8,
            calendar: "gregorian".into(),
            source_offset: None,
        };
        let days: Vec<String> = by_day
            .range(event.first.clone()..=event.last.clone())
            .map(|(d, _)| d.clone())
            .collect();
        let reason = format!(
            "One of your busiest stretches of photos ({} photos, {}), with {} in them. A major event, not a confirmed occasion.",
            event.photos,
            day_span(&event.first, &event.last),
            people.join(" and ")
        );
        // Each event is its own finding, keyed by its first day.
        planned.push((
            format!("major_event/{}", event.first),
            Predicate::Occasion,
            owner.clone(),
            value,
            reason,
            days,
        ));
    }
    let planned: Vec<_> = planned
        .into_iter()
        .map(|(slot, predicate, subject, value, reason, days)| {
            (slot, predicate, subject, value, reason, cite(&days))
        })
        .collect();
    for (slot, predicate, subject, value, reason, cited) in planned {
        let Some(first) = cited.first() else { continue };
        // The evidence role is the kind of finding, without its key.
        let role = slot.split('/').next().unwrap_or(&slot);
        let feature = EvidenceFeature::Date {
            value: value.clone(),
            subject: Some(subject.clone()),
            role: role.into(),
        };
        let mut record = index::row(
            first,
            feature.clone(),
            pd::VERSION,
            &units,
            BindingReliability::ProposedMultisignal,
        );
        for asset in &cited[1..] {
            let more = index::row(
                asset,
                feature.clone(),
                pd::VERSION,
                &units,
                BindingReliability::ProposedMultisignal,
            );
            record.sources.extend(more.sources);
            record.root_sources.extend(more.root_sources);
            record.copy_units.extend(more.copy_units);
            record.episode_units.extend(more.episode_units);
            record.observed.end = more.observed.end;
        }
        let id = index.insert(record)?;
        let key = nominate(
            nominations,
            "dates",
            &slot,
            predicate,
            subject,
            None,
            CandidateValue::Date { value },
            Period::default(),
            BTreeSet::from([id]),
            BTreeSet::new(),
            BindingReliability::ProposedMultisignal,
        )?;
        // A finding already backed by documents or another yearly date keeps
        // its reason; this one is added to it.
        if let Some(n) = nominations.get_mut(&key)
            && !n.reason.contains(&reason)
        {
            if !n.reason.is_empty() {
                n.reason.push(' ');
            }
            n.reason.push_str(&reason);
        }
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
    let bases = super::routine::bases(&index.sources, &units);
    let owner = index.scope.as_ref().and_then(|s| s.owner.clone());
    // A trip is an away stretch whose located photos are mostly beyond the
    // local distance of that period's home and workplace.
    let far = |episode: &&crate::evidence_units::Episode| {
        let located: Vec<bool> = episode
            .source_ids
            .iter()
            .filter_map(|id| index.sources.get(id))
            .filter(|a| !a.gps_conflict)
            .filter_map(|a| {
                Some(super::routine::local(
                    &bases,
                    a.capture_day.as_deref()?,
                    a.gps?,
                ))
            })
            .collect();
        !located.is_empty() && located.iter().filter(|l| !**l).count() * 2 > located.len()
    };
    let trips: Vec<_> = units
        .episodes
        .iter()
        .filter(|e| e.away_candidate)
        .filter(far)
        .cloned()
        .collect();
    let trip_ids: BTreeSet<String> = trips.iter().map(|e| e.id.clone()).collect();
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
                site_label(site.anchor),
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
                    // A one-day stop near that period's home or workplace is
                    // everyday life, not a place visited.
                    // A one-day stop on a listed trip is part of that trip.
                    let on_trip = period.source_ids.iter().all(|s| {
                        units
                            .source_units
                            .get(s)
                            .is_some_and(|u| trip_ids.contains(&u.episode_id))
                    });
                    if kind == "visit"
                        && days.len() < 2
                        && (on_trip
                            || super::routine::near_base(&bases, &period.first, site.anchor)
                                == Some(true))
                    {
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
    for episode in &trips {
        let trip = entity(
            index,
            SubjectKind::Episode,
            episode.id.clone(),
            trip_label(index, episode),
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
        // Without an analysed photo of the owner there, the library's own
        // located photos of the trip still say the owner went: the owner
        // usually holds the camera. A rough guess, needing two days or five
        // photos. Photos a partner or a shared album brought in were taken
        // on someone else's camera, so they never count.
        let mut gps_trip = None;
        if let Some(owner) = owner.as_ref() {
            let mut located: Vec<_> = episode
                .source_ids
                .iter()
                .filter_map(|id| index.sources.get(id))
                .filter(|a| a.gps.is_some() && !a.gps_conflict && !a.date_conflict)
                .filter(|a| crate::metadata::provenance(a) == crate::metadata::Provenance::Own)
                .filter(|a| a.capture_day.is_some())
                .cloned()
                .collect();
            located.sort_by(|a, b| (&a.capture_day, &a.id).cmp(&(&b.capture_day, &b.id)));
            let days: BTreeSet<_> = located
                .iter()
                .filter_map(|a| a.capture_day.as_ref())
                .collect();
            if days.len() >= 2 || located.len() >= 5 {
                let step = located.len().div_ceil(12).max(1);
                let mut cited: Vec<&crate::model::Asset> =
                    located.iter().step_by(step).chain(located.last()).collect();
                cited.dedup_by(|a, b| a.id == b.id);
                let feature = EvidenceFeature::Context {
                    feature: ContextFeature::GeographicRecurrence,
                    subjects: vec![owner.clone(), trip.clone()],
                    polarity: Polarity::Positive,
                };
                let mut record = index::row(
                    cited[0],
                    feature.clone(),
                    TRIP_VERSION,
                    &units,
                    BindingReliability::ProposedMultisignal,
                );
                for asset in &cited[1..] {
                    let more = index::row(
                        asset,
                        feature.clone(),
                        TRIP_VERSION,
                        &units,
                        BindingReliability::ProposedMultisignal,
                    );
                    record.sources.extend(more.sources);
                    record.root_sources.extend(more.root_sources);
                    record.copy_units.extend(more.copy_units);
                    record.episode_units.extend(more.episode_units);
                    record.observed.end = more.observed.end;
                }
                gps_trip = Some((owner.clone(), index.insert(record)?));
            }
        }
        // The owner's located photos join any analysed photo of them there.
        let mut binding = BTreeMap::new();
        if let Some((owner, id)) = gps_trip {
            attendance.entry(owner.clone()).or_default().insert(id);
            binding.insert(owner, BindingReliability::ProposedMultisignal);
        }
        for (subject, support) in attendance {
            let binding = binding
                .get(&subject)
                .copied()
                .unwrap_or(BindingReliability::SourceBound);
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
                binding,
            )?;
        }
    }
    gps_routine_guess(index, &units, nominations)
}

/// Opens a place finding's own statement of how often photos were taken
/// there; the reader then adds no count of the photos it cites.
pub const STATED_BASIS: &str = "Photos taken here on";

/// Trips guessed from the library's located photos alone.
const TRIP_VERSION: &str = "gps-trip-guess-v1";

/// Guess-first policy: where the library's photos keep being taken says where
/// its owner lives and works, period by period, even when no analysed photo
/// shows the owner there (see `routine`). Each base is named from the offline
/// map as its own site.
fn gps_routine_guess(
    index: &mut EvidenceIndex,
    units: &crate::evidence_units::EvidenceUnits,
    nominations: &mut BTreeMap<String, Nomination>,
) -> Result<()> {
    let Some(owner) = index.scope.as_ref().and_then(|s| s.owner.clone()) else {
        return Ok(());
    };
    for base in super::routine::bases(&index.sources, units) {
        let (predicate, slot) = match base.kind {
            super::routine::Kind::Home => (Predicate::LivesAt, "gps-routine-home"),
            super::routine::Kind::Work => (Predicate::WorksAtSite, "gps-routine-work"),
        };
        let slot = format!("{slot}/{}", &base.first[..4]);
        let site_id = super::routine::site_id(&base);
        let place = match index.entities.get(&site_id) {
            Some(entity) => entity.subject.clone(),
            None => entity(
                index,
                SubjectKind::Place,
                site_id,
                site_label(base.anchor),
                EntityOrigin::Geographic,
                None,
            )?,
        };
        let sources = base.source_ids;
        // Cite a bounded, evenly spread set of the days seen there.
        let step = sources.len().div_ceil(12).max(1);
        let mut cited: Vec<_> = sources
            .iter()
            .step_by(step)
            .chain(sources.last())
            .filter_map(|id| index.sources.get(id))
            .collect();
        cited.sort_by(|a, b| (&a.capture_day, &a.id).cmp(&(&b.capture_day, &b.id)));
        cited.dedup_by(|a, b| a.id == b.id);
        let Some(first) = cited.first() else {
            continue;
        };
        let mut record = index::row(
            first,
            EvidenceFeature::Context {
                feature: ContextFeature::GeographicRecurrence,
                subjects: vec![owner.clone(), place.clone()],
                polarity: Polarity::Positive,
            },
            super::routine::VERSION,
            units,
            BindingReliability::ProposedMultisignal,
        );
        for asset in &cited[1..] {
            let more = index::row(
                asset,
                record.feature.clone(),
                super::routine::VERSION,
                units,
                BindingReliability::ProposedMultisignal,
            );
            record.sources.extend(more.sources);
            record.root_sources.extend(more.root_sources);
            record.copy_units.extend(more.copy_units);
            record.episode_units.extend(more.episode_units);
            // Cited photos are in date order, so the last one closes the period.
            record.observed.end = more.observed.end;
        }
        let id = index.insert(record)?;
        let key = nominate(
            nominations,
            "places",
            &format!("site-role/{slot}"),
            predicate,
            owner.clone(),
            Some(place),
            CandidateValue::Role,
            Period::default(),
            BTreeSet::from([id]),
            BTreeSet::new(),
            BindingReliability::ProposedMultisignal,
        )?;
        if let Some(n) = nominations.get_mut(&key) {
            let years = if base.first[..4] == base.last[..4] {
                format!("in {}", &base.first[..4])
            } else {
                format!("between {} and {}", &base.first[..4], &base.last[..4])
            };
            n.reason = format!(
                "{STATED_BASIS} {} days {years}, {}. Guessed from where your photos are taken, not confirmed.",
                base.days,
                match base.kind {
                    super::routine::Kind::Home =>
                        "more than anywhere else, often in the evening, at night or at weekends",
                    super::routine::Kind::Work => "mostly in working hours on working days",
                }
            );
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
    owner_holder_guess(index, &fields, &mut nominations)?;
    materialize(index, previous, nominations, model)
}

pub(super) const DISPUTED_HOLDER: &str = "conflicting_document_birth_dates";
/// Association status of the guess that a documentary holder is the owner.
pub const OWNER_HOLDER_GUESS: &str = "owner_guess_most_frequent_holder";

/// Words of a typed or printed name that never tell one person from another:
/// how people refer to themselves at the review, and common titles. Lower
/// case with accents folded, as `name_words` compares them. Words that are
/// also given names ("Yo", "Moi", "Dame", "Sig") are not here.
const NOT_NAME_WORDS: &[&str] = &[
    "me", "myself", "you", "ich", "mr", "mrs", "ms", "miss", "mx", "dr", "prof", "sir", "mme",
    "mlle", "herr", "frau", "sra", "srta", "sigra", "dott", "shri", "smt",
];

/// Self-references that are also given names: alone they are no name ("Yo"),
/// beside other words a name word ("Yo Tanaka").
const SELF_WORDS_ALONE: &[&str] = &["moi", "yo"];

/// The words of a name that identify a person, folded so "José" is "JOSE" on
/// a card, without self-references and titles, and its single-letter
/// initials apart.
fn name_words(name: &str) -> (BTreeSet<String>, BTreeSet<char>) {
    let mut words = BTreeSet::new();
    let mut initials = BTreeSet::new();
    for word in crate::connected::document_policy::fold(&normalize_name(name)).split_whitespace() {
        let mut chars = word.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_lowercase() => {
                initials.insert(c);
            }
            _ if NOT_NAME_WORDS.contains(&word) => {}
            _ => {
                words.insert(word.to_string());
            }
        }
    }
    (words, initials)
}

/// Guess-first policy: people keep their own documents. The name that holds the
/// most saved documents (or matches the name the owner typed) is proposed as
/// the library owner, so its recorded fields can describe them.
fn owner_holder_guess(
    index: &mut EvidenceIndex,
    fields: &BTreeMap<String, BTreeMap<(String, String), Vec<EvidenceRecord>>>,
    nominations: &mut BTreeMap<String, Nomination>,
) -> Result<()> {
    struct Holder {
        name: String,
        words: BTreeSet<String>,
        initials: BTreeSet<char>,
        sources: BTreeSet<String>,
        personal: bool,
        subject: SubjectRef,
    }
    let Some(owner) = index.scope.as_ref().and_then(|s| s.owner.clone()) else {
        return Ok(());
    };
    let Some(owner_entity) = index.entities.get(&owner.id) else {
        return Ok(());
    };
    // The owner already has fields of their own (an assigned or bound document).
    if fields.get(&owner.id).is_some_and(|rows| !rows.is_empty()) {
        return Ok(());
    }
    // Every other word of the typed name counts, short ones too ("Jo", "Li").
    // "Me", "You" and titles say nothing; an initial ("Alex J Morgan") needs a
    // word starting with it. A typed name with nothing left is no name.
    let (mut owner_words, owner_initials) = name_words(&owner_entity.display_label);
    let typed =
        crate::connected::document_policy::fold(&normalize_name(&owner_entity.display_label));
    if owner_words.len() == 1
        && owner_initials.is_empty()
        && owner_words
            .iter()
            .all(|w| SELF_WORDS_ALONE.contains(&w.as_str()))
    {
        owner_words.clear();
    }
    // A title and a surname ("Mrs Morgan") name a family, not the owner: no
    // document is guessed theirs by it. A lone word first ("Morgan", "Alex
    // (me)") may be a given name and stays.
    let first = typed
        .split_whitespace()
        .find(|w| !["me", "myself", "you"].contains(w));
    if owner_words.len() == 1
        && owner_initials.is_empty()
        && first != owner_words.first().map(String::as_str)
    {
        return Ok(());
    }
    let carries_owner = |h: &Holder| {
        !owner_words.is_empty()
            && owner_words.is_subset(&h.words)
            && owner_initials.iter().all(|i| {
                h.initials.contains(i)
                    || h.words
                        .iter()
                        .any(|w| !owner_words.contains(w) && w.starts_with(*i))
            })
    };
    // Other people named at the review: a document under one of their names
    // is theirs, never a guess for the owner.
    let others: Vec<BTreeSet<String>> = index
        .scope
        .as_ref()
        .map(|s| s.named_subject_ids.clone())
        .unwrap_or_default()
        .iter()
        .filter(|id| **id != owner.id)
        .filter_map(|id| index.entities.get(id))
        .filter(|e| e.origin == EntityOrigin::FaceCluster)
        .map(|e| name_words(&e.display_label).0)
        .filter(|w| !w.is_empty())
        .collect();
    // A holder already associated with another person by name settles every
    // document under the same name.
    let mut settled: BTreeSet<String> = BTreeSet::new();
    for nomination in nominations.values() {
        if nomination.subjects.iter().any(|s| {
            s != &owner
                && index
                    .entities
                    .get(&s.id)
                    .is_some_and(|e| e.origin == EntityOrigin::FaceCluster)
        }) {
            settled.extend(nomination.subjects.iter().map(|s| s.id.clone()));
        }
    }
    // Each source creates its own documentary holder.
    let mut holders = Vec::new();
    let mut settled_names = BTreeSet::new();
    for (id, rows) in fields {
        let Some(entity) = index
            .entities
            .get(id)
            .filter(|e| e.origin == EntityOrigin::Documentary)
        else {
            continue;
        };
        let Some(name) = rows
            .iter()
            .filter(|(key, readings)| {
                key.0 == "name"
                    && !key.1.is_empty()
                    && readings
                        .iter()
                        .any(|row| row.transcription != TranscriptionQuality::UncertainOcr)
            })
            .map(|(key, _)| key.1.clone())
            .min()
        else {
            continue;
        };
        if settled.contains(id) {
            settled_names.insert(name.clone());
        }
        let (words, initials) = name_words(&name);
        if words.is_empty() {
            continue;
        }
        holders.push(Holder {
            name,
            words,
            initials,
            sources: rows
                .values()
                .flatten()
                .flat_map(|row| row.root_sources.iter().cloned())
                .collect(),
            personal: rows.keys().any(|key| {
                matches!(
                    key.0.as_str(),
                    "date_of_birth" | "identifier_value" | "documentary_address"
                )
            }),
            subject: entity.subject.clone(),
        });
    }
    holders.retain(|h| !settled_names.contains(&h.name));
    // A relative's name on a document makes it theirs, unless the document
    // carries more of the owner's name than the relative's ("Alex James
    // Morgan" typed, "Alex Morgan" a parent named at the review).
    holders.retain(|h| {
        !others.iter().any(|o| {
            (*o == h.words || (o.len() >= 2 && o.is_subset(&h.words)))
                && !(carries_owner(h) && (h.words == owner_words || !owner_words.is_subset(o)))
        })
    });
    let chosen: Vec<SubjectRef> = if owner_words.is_empty() {
        // Without a typed name to weigh against, any reviewed person's name
        // on a document, a given name alone included, makes it theirs.
        holders.retain(|h| !others.iter().any(|o| o.is_subset(&h.words)));
        // Only an owner who typed no name gets a guess from counts alone, by
        // spelling: at least two documents and a clear lead over the
        // runner-up, since one stray document is as likely someone else's.
        let mut groups = BTreeMap::<&str, (BTreeSet<&String>, bool, Vec<SubjectRef>)>::new();
        for h in &holders {
            let group = groups.entry(&h.name).or_default();
            group.0.extend(&h.sources);
            group.1 |= h.personal;
            group.2.push(h.subject.clone());
        }
        let mut scored: Vec<_> = groups
            .into_values()
            .map(|(sources, personal, subjects)| ((sources.len(), personal), subjects))
            .collect();
        scored.sort_by_key(|a| std::cmp::Reverse(a.0));
        let Some((best, subjects)) = scored.first().cloned() else {
            return Ok(());
        };
        if best.0 < 2 || scored.get(1).is_some_and(|next| next.0 == best) {
            return Ok(());
        }
        subjects
    } else {
        // Only the owner's whole name decides. A shared surname or given name
        // is as likely a relative's, and a name the documents do not carry
        // in full means they are someone else's, however many there are.
        let candidates: Vec<&Holder> = holders.iter().filter(|h| carries_owner(h)).collect();
        // Names nested in one another are one person spelled more or less
        // fully ("Alex", "Alex Morgan", "Alex James Morgan"): each longest
        // spelling gathers the shorter ones it contains.
        let mut people: Vec<&BTreeSet<String>> = candidates
            .iter()
            .map(|h| &h.words)
            .filter(|w| {
                !candidates
                    .iter()
                    .any(|o| w.is_subset(&o.words) && **w != o.words)
            })
            .collect();
        people.sort();
        people.dedup();
        let members = |person: &BTreeSet<String>| -> Vec<&Holder> {
            candidates
                .iter()
                .copied()
                .filter(|h| h.words.is_subset(person))
                .collect()
        };
        // People compared by the documents only they can hold: two different
        // fuller names ("Alex Morgan", "Alex Lee") need one with at least
        // twice the documents of the next to be a guess.
        let mut scored: Vec<_> = people
            .iter()
            .map(|person| {
                let own: Vec<_> = members(person)
                    .into_iter()
                    .filter(|h| people.iter().filter(|p| h.words.is_subset(p)).count() == 1)
                    .collect();
                let sources: BTreeSet<_> = own.iter().flat_map(|h| &h.sources).collect();
                ((sources.len(), own.iter().any(|h| h.personal)), *person)
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        let Some(&(best, person)) = scored.first() else {
            return Ok(());
        };
        let close = |score: &(usize, bool)| score.0 * 2 > best.0;
        if scored.get(1).is_some_and(|next| close(&next.0)) {
            // Unclear whose fuller name it is ("ALEX JAMES MORGAN" and a
            // misread "ALEX JAMFS MORGAN"): the spellings every close name
            // contains ("ALEX MORGAN", the typed name) stay the owner's.
            let tied: Vec<_> = scored
                .iter()
                .filter(|(score, _)| close(score))
                .map(|(_, person)| *person)
                .collect();
            candidates
                .iter()
                .filter(|h| tied.iter().all(|p| h.words.is_subset(p)))
                .map(|h| h.subject.clone())
                .collect()
        } else {
            members(person)
                .into_iter()
                .map(|h| h.subject.clone())
                .collect()
        }
    };
    // A repeated name can belong to several people, even on one photo.
    // Keep the conflicting dates reviewable without transferring the other
    // holders' identifiers, addresses or employment to the owner.
    let subjects: BTreeSet<_> = chosen.iter().collect();
    let year = latest_year(index);
    let dates: Vec<_> = index
        .evidence
        .values()
        .filter_map(|row| match &row.feature {
            EvidenceFeature::Date {
                subject: Some(s),
                role,
                value,
            } if subjects.contains(s)
                && row.transcription != TranscriptionQuality::UncertainOcr
                && role == "date_of_birth"
                && plausible_birth(value, year) == Some(true) =>
            {
                Some(value)
            }
            _ => None,
        })
        .collect();
    let disputed = dates.iter().enumerate().any(|(i, a)| {
        dates[i + 1..]
            .iter()
            .any(|b| relationships::conflicting_dates(a, b))
    });
    let binding = if disputed {
        BindingReliability::Ambiguous
    } else {
        BindingReliability::ProposedMultisignal
    };
    for holder in chosen {
        let mut rows: Vec<_> = fields[&holder.id].values().flatten().collect();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        rows.dedup_by(|a, b| a.id == b.id);
        let mut combined = rows[0].clone();
        combined.feature = EvidenceFeature::Context {
            feature: ContextFeature::IdentityCorroboration,
            subjects: vec![holder.clone(), owner.clone()],
            polarity: Polarity::Positive,
        };
        combined.producer_version = "owner-holder-guess-v1".into();
        combined.binding = binding;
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
        }
        let id = index.insert(combined)?;
        nominate(
            nominations,
            "identity",
            "document-subject-association",
            Predicate::SameSubjectAs,
            holder,
            Some(owner.clone()),
            CandidateValue::Association {
                status: if disputed {
                    DISPUTED_HOLDER
                } else {
                    OWNER_HOLDER_GUESS
                }
                .into(),
            },
            Period::default(),
            BTreeSet::from([id]),
            BTreeSet::new(),
            binding,
        )?;
    }
    Ok(())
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
        for c in &link.candidates {
            let disputed = relationships::disputed_holder(c);
            if !disputed && c.binding != BindingReliability::ProposedMultisignal {
                continue;
            }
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
                    // Only the owner guess carries the holder's name across.
                    let owner_guess = matches!(&c.value,
                        CandidateValue::Association { status } if status == OWNER_HOLDER_GUESS);
                    if subject != source
                        || (disputed && field != "date_of_birth")
                        || (field == "name" && !owner_guess)
                    {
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
                    proposed.binding = proposed.binding.min(c.binding);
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
    photo_dates(index, &mut nominations)?;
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

/// A coordinate's nearest bundled locality ("Near Springfield, Examplia"),
/// or the coordinate itself where none is close.
fn site_label(anchor: [f64; 2]) -> String {
    crate::localities::resolve(anchor[0], anchor[1])
        .map(|place| place.label)
        .unwrap_or_else(|| format!("Location {:.4}, {:.4}", anchor[0], anchor[1]))
}

/// "Springfield, Examplia · 4 Mar – 9 Mar 2021": the locality most of the
/// trip's located photos are nearest to, then its dates.
fn trip_label(index: &EvidenceIndex, episode: &crate::evidence_units::Episode) -> String {
    let mut votes = BTreeMap::<String, usize>::new();
    for gps in episode
        .source_ids
        .iter()
        .filter_map(|id| index.sources.get(id)?.gps)
    {
        if let Some(place) = crate::localities::resolve(gps[0], gps[1]) {
            let name = if place.region.is_empty() || place.region == place.locality {
                place.locality
            } else {
                format!("{}, {}", place.locality, place.region)
            };
            *votes.entry(name).or_default() += 1;
        }
    }
    let dates = day_span(&episode.first, &episode.last);
    match votes
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
    {
        Some((place, _)) => format!("{place} · {dates}"),
        None => format!("Away · {dates}"),
    }
}

/// "5 Jun 2020", "4 Mar – 9 Mar 2021" or "28 Dec 2021 – 2 Jan 2022".
pub fn day_span(first: &str, last: &str) -> String {
    let parse = |d: &str| NaiveDate::parse_from_str(d.get(..10).unwrap_or(d), "%Y-%m-%d").ok();
    match (parse(first), parse(last)) {
        (Some(a), Some(b)) if a == b => a.format("%-d %b %Y").to_string(),
        (Some(a), Some(b)) if a.year() == b.year() => {
            format!("{} – {}", a.format("%-d %b"), b.format("%-d %b %Y"))
        }
        (Some(a), Some(b)) => format!("{} – {}", a.format("%-d %b %Y"), b.format("%-d %b %Y")),
        _ if first == last => first.into(),
        _ => format!("{first} – {last}"),
    }
}

/// Spelled the way a person writes it: "ALEX MORGAN" reads "Alex Morgan".
/// Mixed-case text is left alone.
pub(crate) fn readable_case(text: &str) -> String {
    if text.chars().any(char::is_lowercase) || !text.chars().any(char::is_uppercase) {
        return text.into();
    }
    text.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or(String::new(), |first| {
                first
                    .to_uppercase()
                    .chain(chars.flat_map(char::to_lowercase))
                    .collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// "4 Mar": a day and month written so no reader takes it the other way round.
fn day_month(month: u8, day: u8) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let name = MONTHS
        .get(usize::from(month).wrapping_sub(1))
        .unwrap_or(&"?");
    format!("{day} {name}")
}

pub fn date_label(value: &DateValue) -> String {
    match value {
        DateValue::Day {
            year, month, day, ..
        } => format!("{year:04}-{month:02}-{day:02}"),
        DateValue::Month { year, month, .. } => format!("{year:04}-{month:02}"),
        DateValue::Year { year, .. } => year.to_string(),
        DateValue::RecurringWindow { start, end, .. } => {
            let (from, to) = (
                day_month(start.month, start.day),
                day_month(end.month, end.day),
            );
            if from == to {
                format!("around {from} each year")
            } else {
                format!("around {from} to {to} each year")
            }
        }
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
        if p.candidates.iter().any(relationships::disputed_holder) {
            p.wording = "Document ownership unresolved".into();
            continue;
        }
        if relationships::birth_conflict(p, &index.evidence) {
            p.wording = "Date of birth unresolved. The documents give conflicting dates.".into();
            continue;
        }
        let slot = p.semantic_slot.clone();
        // A fact about the owner that is not bound to the owner's own source
        // (carried over from documents only guessed to be theirs) says so.
        let owners = index
            .scope
            .as_ref()
            .and_then(|s| s.owner.as_ref())
            .is_some_and(|o| p.subjects.contains(o));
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
                        let value = if field.contains("name") {
                            readable_case(value)
                        } else {
                            value.clone()
                        };
                        // Every field carried over from documents only guessed
                        // to be the owner's says so.
                        let guessed = owners && c.binding < BindingReliability::SourceBound;
                        let probably = |text: String| {
                            if guessed {
                                format!("{text} (probably yours)")
                            } else {
                                text
                            }
                        };
                        probably(match field.as_str() {
                            "name" | "full_name" | "holder_name" => {
                                format!("Name on your documents: {value}")
                            }
                            "identifier_value" => format!("ID number: {value}"),
                            "payment_card" => format!("Payment card number: {value}"),
                            "bank_account" => format!("Bank account number: {value}"),
                            "documentary_address" => {
                                format!("Address on a document{}: {value}", document_year(index, c))
                            }
                            _ => format!("{}: {value}", sentence_case(&field.replace('_', " "))),
                        })
                    }
                    CandidateValue::Date { value } => format!(
                        "{}: {}{}",
                        match c.predicate {
                            Predicate::DateOfBirth => "Recorded date of birth",
                            Predicate::WeddingDate => "Recorded wedding date",
                            Predicate::BirthdayWindow => "Likely birthday",
                            Predicate::AnniversaryWindow => "Likely anniversary",
                            Predicate::Occasion if slot.starts_with("major_event") => {
                                "Major event"
                            }
                            Predicate::Occasion if slot.starts_with("recurring_date") => {
                                "Yearly date"
                            }
                            _ => "Celebration date",
                        },
                        date_label(value),
                        if matches!(c.predicate, Predicate::DateOfBirth | Predicate::WeddingDate)
                            && owners
                            && c.binding < BindingReliability::SourceBound
                        {
                            " (probably yours)"
                        } else {
                            ""
                        }
                    ),
                    _ => format!(
                        "{} · {object}{}",
                        match c.predicate {
                            Predicate::EmployedBy => "Employment recorded",
                            Predicate::EnrolledAt => "Enrolment recorded",
                            Predicate::LivesAt => "Possible home",
                            Predicate::WorksAtSite => "Possible workplace",
                            Predicate::StudiesAtSite => "Study location recorded",
                            Predicate::Visits => "Visited",
                            Predicate::TravelAttendance => "Trip",
                            Predicate::PlannedTravel => "Planned travel",
                            Predicate::SameSubjectAs
                                if matches!(&c.value, CandidateValue::Association { status }
                                    if status == OWNER_HOLDER_GUESS) =>
                                "Probably your documents (best guess)",
                            Predicate::SameSubjectAs
                                if c.binding == BindingReliability::Ambiguous =>
                                "Possible same-name subject",
                            Predicate::SameSubjectAs => "Proposed identity association",
                            _ => "Source-backed association",
                        },
                        // Employment and study read from documents only
                        // guessed to be the owner's.
                        if owners
                            && matches!(c.predicate, Predicate::EmployedBy | Predicate::EnrolledAt)
                            && c.binding < BindingReliability::SourceBound
                        {
                            " (probably yours)"
                        } else {
                            ""
                        }
                    ),
                }
            })
            .fold(Vec::<String>::new(), |mut kept, piece| {
                // Two documents spelling one name in different case are one
                // finding, not two.
                if !kept
                    .iter()
                    .any(|k| k.to_lowercase() == piece.to_lowercase())
                {
                    kept.push(piece);
                }
                kept
            })
            .join(" · ");
    }
}

/// When the document behind a finding was photographed, so an old address
/// is not read as the current home: " (photographed in 2019)".
fn document_year(index: &EvidenceIndex, candidate: &Candidate) -> String {
    let years: BTreeSet<&str> = candidate
        .support
        .iter()
        .filter_map(|id| index.evidence.get(id))
        .flat_map(|row| row.root_sources.iter())
        .filter_map(|source| index.sources.get(source)?.capture_day.as_deref()?.get(..4))
        .collect();
    match (years.first(), years.last()) {
        (Some(a), Some(b)) if a == b => format!(" (photographed in {a})"),
        (Some(a), Some(b)) => format!(" (photographed {a}–{b})"),
        _ => String::new(),
    }
}

fn sentence_case(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

#[cfg(test)]
mod locale_tests {
    use super::super::routine::workday;
    use super::*;

    #[test]
    fn a_misread_birth_year_is_not_a_birth_date() {
        let day = |year| DateValue::Day {
            year,
            month: 3,
            day: 1,
            calendar: "gregorian".into(),
            source_offset: None,
        };
        assert_eq!(plausible_birth(&day(1990), 2026), Some(true));
        assert_eq!(plausible_birth(&day(1090), 2026), Some(false));
        assert_eq!(plausible_birth(&day(2031), 2026), Some(false));
        let unread = DateValue::Unknown {
            literal: Some("01/03/1090".into()),
            calendar: None,
        };
        assert_eq!(plausible_birth(&unread, 2026), None);
    }
    use crate::model::{Asset, Metadata};

    fn photo(id: &str, gps: Option<[f64; 2]>) -> (String, Asset) {
        let asset = Asset {
            id: id.into(),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: None,
            capture_utc: None,
            date_conflict: false,
            gps,
            gps_conflict: false,
            origin: "camera".into(),
        };
        (id.into(), asset)
    }

    #[test]
    fn numeric_dates_follow_the_documents_country() {
        let sources: BTreeMap<_, _> = [
            photo("new-york", Some([40.7128, -74.0060])),
            photo("paris", Some([48.8566, 2.3522])),
            photo("unlocated", None),
        ]
        .into();
        assert!(month_first(&sources, Some("new-york")));
        assert!(!month_first(&sources, Some("paris")));
        let day = |month_first| match parse_date_in("03/04/1990", month_first) {
            DateValue::Day { month, day, .. } => (month, day),
            other => panic!("{other:?}"),
        };
        assert_eq!(day(true), (3, 4)); // 4 March in the United States
        assert_eq!(day(false), (4, 3)); // 3 April almost everywhere else
        // Only one reading is a real date: it wins in either country.
        assert!(matches!(
            parse_date_in("25/12/1990", true),
            DateValue::Day {
                month: 12,
                day: 25,
                ..
            }
        ));
        // A document photo without GPS follows the library's usual country.
        let american: BTreeMap<_, _> = [
            photo("a", Some([40.71, -74.0])),
            photo("b", Some([34.05, -118.24])),
            photo("scan", None),
        ]
        .into();
        assert!(month_first(&american, Some("scan")));
    }

    #[test]
    fn working_days_follow_the_countrys_weekend() {
        use chrono::Weekday::{Fri, Sun};
        let country = |lat, lon| crate::localities::resolve(lat, lon).unwrap().country;
        let riyadh = country(24.7136, 46.6753);
        assert!(workday(&riyadh, Sun) && !workday(&riyadh, Fri));
        let london = country(51.5074, -0.1278);
        assert!(!workday(&london, Sun) && workday(&london, Fri));
    }

    #[test]
    fn written_dates_in_other_languages_are_read() {
        for text in [
            "12. März 1985",
            "12 de março de 1985",
            "12 de marzo de 1985",
            "12 mars 1985",
            "12 marzo 1985",
            "12 maart 1985",
            "12 Mart 1985",
            "1985年3月12日",
            "1985년 3월 12일",
            "12 March 1985",
        ] {
            assert!(
                matches!(
                    parse_date_literal(text),
                    DateValue::Day {
                        year: 1985,
                        month: 3,
                        day: 12,
                        ..
                    }
                ),
                "{text}"
            );
        }
        assert!(matches!(
            parse_date_literal("1er mai 1990"),
            DateValue::Day {
                month: 5,
                day: 1,
                ..
            }
        ));
        // Japanese era years are not Gregorian: kept as written.
        assert!(matches!(
            parse_date_literal("平成2年2月1日"),
            DateValue::Unknown { .. }
        ));
    }

    #[test]
    fn yearly_dates_name_the_month() {
        let window = |m1, d1, m2, d2| DateValue::RecurringWindow {
            start: MonthDay { month: m1, day: d1 },
            end: MonthDay { month: m2, day: d2 },
            wraps_year: m2 < m1,
            calendar: "gregorian".into(),
            conversion_provenance: None,
        };
        assert_eq!(date_label(&window(3, 4, 3, 4)), "around 4 Mar each year");
        assert_eq!(
            date_label(&window(12, 30, 1, 2)),
            "around 30 Dec to 2 Jan each year"
        );
    }
}
