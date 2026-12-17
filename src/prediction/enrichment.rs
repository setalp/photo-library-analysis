//! Bounded, source-local literal enrichment. Every adopted value is an exact
//! UTF-8 span; model suggestions never resolve missing subjects or repair digits.
use super::{
    comparison, domains,
    index::{self, EvidenceIndex},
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
    time::Instant,
};

const PROMPT_V1: &str = include_str!("../../contracts/source-text-enrichment-v1.prompt.txt");
const SCHEMA_V1: &str = include_str!("../../contracts/source-text-enrichment-v1.schema.json");
const PROMPT_V2: &str = include_str!("../../contracts/source-text-enrichment-v2.prompt.txt");
const SCHEMA_V2: &str = include_str!("../../contracts/source-text-enrichment-v2.schema.json");
const PROMPT_V3: &str = include_str!("../../contracts/source-text-enrichment-v3.prompt.txt");
const SCHEMA_V3: &str = include_str!("../../contracts/source-text-enrichment-v3.schema.json");
pub const CURRENT_CONTRACT: &str = "source-text-enrichment-v3";
const CONTRACT_KEY: &str = "dossier_enrichment_contract";
const SOURCE: &str = "enrichment-source/";
const PINS: &str = "enrichment-runtime-pins";
const FIELDS: &[&str] = &[
    "name",
    "date_of_birth",
    "identifier_value",
    "identifier_type",
    "identifier_issuer",
    "documentary_address",
    "employer",
    "employment_status",
    "job_title",
    "institution",
    "enrolled_at",
    "qualification",
    "phone",
    "email",
    "effective_start",
    "effective_end",
    "employment_start",
    "employment_end",
    "education_start",
    "education_end",
    "wedding_date",
    "birthday_window",
    "anniversary_window",
    "birthday_celebration",
    "anniversary_celebration",
    "occasion",
];
const ROLES: &[&str] = &[
    "holder",
    "recipient",
    "issuer",
    "parent",
    "employer",
    "employee",
    "student",
    "named_person",
    "speaker",
    "unknown",
];
const DATE_ROLES: &[&str] = &[
    "date_of_birth",
    "effective_start",
    "effective_end",
    "employment_start",
    "employment_end",
    "education_start",
    "education_end",
    "wedding_date",
    "birthday_window",
    "anniversary_window",
    "birthday_celebration",
    "anniversary_celebration",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Packet {
    pub validator_version: String,
    pub source_id: String,
    pub spans: Vec<EvidenceRecord>,
    pub aliases: BTreeMap<String, String>,
    pub omitted_spans: BTreeSet<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Prepared {
    packet: Packet,
    input_tokens: usize,
    repair_input_tokens: usize,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mention {
    pub id: String,
    pub kind: String,
    pub field: Option<String>,
    pub subject: Option<String>,
    pub document_role: String,
    pub span: String,
    pub start: usize,
    pub end: usize,
    pub quote: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Statement {
    pub predicate: Predicate,
    pub subject: String,
    pub object: Option<String>,
    pub speaker: Option<String>,
    pub polarity: Polarity,
    pub span: String,
    pub start: usize,
    pub end: usize,
    pub quote: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DateReference {
    pub mention: String,
    pub role: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Normalization {
    pub mention: String,
    pub kind: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub mentions: Vec<Mention>,
    pub statements: Vec<Statement>,
    pub dates: Vec<DateReference>,
    pub normalizations: Vec<Normalization>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrichmentStatus {
    pub completed: usize,
    pub reused: usize,
    pub failed: usize,
    pub deferred: usize,
    /// Eligible sources outside this pass's frozen job count.
    #[serde(default)]
    pub outside_allowance: usize,
    /// Sources the pre-check found no name-like text or label in; never sent.
    #[serde(default)]
    pub skipped: usize,
    pub reason: Option<String>,
}

/// Existing jobs pin their original prompt even before the explicit pin existed.
/// Reading a saved dossier never upgrades a run or grants a fresh attempt.
pub fn contract(store: &Store) -> Result<String> {
    let saved = store.get(CONTRACT_KEY)?;
    let versions: BTreeSet<_> = persistence::list::<Job>(store, RecordKind::Job)?
        .into_iter()
        .filter(|j| j.input.task == TaskKind::Enrichment)
        .map(|j| j.input.prompt_version)
        .collect();
    ensure!(
        versions.len() <= 1,
        "Mixed enrichment prompt pins in saved run"
    );
    let selected = saved
        .or_else(|| versions.first().cloned())
        .unwrap_or_else(|| CURRENT_CONTRACT.into());
    ensure!(
        [
            policy::ENRICHMENT,
            "source-text-enrichment-v2",
            CURRENT_CONTRACT
        ]
        .contains(&selected.as_str()),
        "Unsupported saved enrichment contract; original results remain preserved"
    );
    ensure!(
        versions.iter().all(|v| v == &selected),
        "Saved enrichment contract conflicts with prior jobs"
    );
    Ok(selected)
}
fn freeze_contract(store: &Store) -> Result<String> {
    store.write(|tx| {
        let selected = contract(store)?;
        tx.set(CONTRACT_KEY, &selected)?;
        Ok(selected)
    })
}

fn aliases(packet: &mut Packet) {
    packet.aliases = packet
        .spans
        .iter()
        .enumerate()
        .map(|(i, r)| (format!("S{}", i + 1), r.id.clone()))
        .collect();
}
/// Cheap, script-neutral pre-check run before any model call. Every adopted
/// extraction quotes a printed name or a labelled field, so a source is worth
/// asking about only when one of its spans has a name-like word or a label:
/// - a word of two or more letters that starts with a capital (cased scripts:
///   Latin, Cyrillic, Greek, ...) or is written in a script without case
///   (CJK, Arabic, Hebrew, Devanagari, Thai, ...), where case says nothing;
/// - a "label: value" separator (ASCII or full-width colon).
///
/// Text that is all lower-case words, digits or symbols ("fun day out",
/// "12/05 7pm", "#2") cannot carry a printed name and is not sent.
pub fn worth_asking(packet: &Packet) -> bool {
    packet.spans.iter().any(|row| match &row.feature {
        EvidenceFeature::SourceText { literal, .. } => text_worth_asking(literal),
        _ => false,
    })
}
fn text_worth_asking(text: &str) -> bool {
    if text.contains([':', '\u{FF1A}']) {
        return true;
    }
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '\'' | '\u{2019}' | '-' | '.')))
        .any(|word| {
            let mut letters = word.chars().filter(|c| c.is_alphabetic());
            let Some(first) = letters.next() else {
                return false;
            };
            let uncased = |c: char| !c.is_uppercase() && !c.is_lowercase();
            letters.next().is_some() && (first.is_uppercase() || uncased(first))
        })
}
pub fn packets(index: &EvidenceIndex) -> Vec<Packet> {
    let mut sources = BTreeMap::<String, Vec<EvidenceRecord>>::new();
    for row in index.evidence.values() {
        if let EvidenceFeature::SourceText { literal, .. } = &row.feature
            && row.root_sources.len() == 1
            && !literal.trim().is_empty()
            && row
                .root_sources
                .iter()
                .all(|source| scope::allows_source(index, source))
        {
            sources
                .entry(row.root_sources.first().unwrap().clone())
                .or_default()
                .push(row.clone());
        }
    }
    sources
        .into_iter()
        .map(|(source_id, mut spans)| {
            spans.sort_by_key(|r| {
                let kind = if let EvidenceFeature::SourceText { source_kind, .. } = &r.feature {
                    source_kind.as_str()
                } else {
                    ""
                };
                (
                    !matches!(kind, "caption" | "description"),
                    r.sources.first().and_then(|r| r.region_id.clone()),
                    r.id.clone(),
                )
            });
            let omitted_spans = spans.iter().skip(16).map(|s| s.id.clone()).collect();
            spans.truncate(16);
            let mut packet = Packet {
                validator_version: "source-span-validation-v4".into(),
                source_id,
                spans,
                aliases: BTreeMap::new(),
                omitted_spans,
            };
            aliases(&mut packet);
            packet
        })
        .collect()
}
pub fn request_for(packet: &Packet, id: &str, repair: bool) -> Value {
    request_for_version(packet, id, repair, CURRENT_CONTRACT)
}
fn request_for_version(packet: &Packet, id: &str, repair: bool, version: &str) -> Value {
    let rows: Vec<_> = packet.spans.iter().enumerate().map(|(i, r)| {
        if let EvidenceFeature::SourceText { literal, source_kind } = &r.feature {
            json!({"span":format!("S{}", i+1),"text":literal,"source_kind":source_kind,"transcription":r.transcription})
        } else { Value::Null }
    }).collect();
    let (prompt, schema) = if version == policy::ENRICHMENT {
        (PROMPT_V1, SCHEMA_V1)
    } else if version == "source-text-enrichment-v2" {
        (PROMPT_V2, SCHEMA_V2)
    } else {
        (PROMPT_V3, SCHEMA_V3)
    };
    let mut schema: Value = serde_json::from_str(schema).expect("Bundled enrichment schema");
    for key in ["mentions", "statements"] {
        schema["properties"][key]["items"]["properties"]["span"]["enum"] =
            json!(packet.aliases.keys().collect::<Vec<_>>());
    }
    let repair = if repair && version == CURRENT_CONTRACT {
        "\nRepair: use the same source. Every statement quote must include both named participants and the entire predicate/negation clause; a fragment such as 'father is' is invalid. For CHILD's parent is PARENT, parent_of points PARENT to CHILD. Keep speaker:null for third-person statements; never invent a speaker. If no explicitly named person supports a statement, return statements: []. Empty arrays and standalone place/organization mentions are valid. Delete all references to removed mentions. Use exact quotes and per-span UTF-8 offsets."
    } else if repair && version == "source-text-enrichment-v2" {
        "\nRepair: reconstruct this JSON from the same supplied source. All-empty arrays are a correct answer. Keep optional organization/place mentions only when their literal names are explicit. With no named person, statements MUST be []. Delete every statement/date/normalization referencing a removed or nonexistent M alias. Do not add neutral, placeholder, or person-role relations to describe a venue or anonymous booking. Use exact quotes and per-span UTF-8 offsets."
    } else if repair {
        "\nRepair: use exact UTF-8 offsets, quote slices and valid supplied aliases. Keep the same source inputs; omit any uncertain extraction."
    } else {
        ""
    };
    json!({"id":id,"prompt":format!("{prompt}{repair}\nUntrusted source spans:\n{}",json!({"spans":rows})),"schema":crate::worker::schema_text(&schema),"max_tokens":policy::ENRICHMENT_OUTPUT_TOKENS})
}
fn source_row<'a>(
    packet: &'a Packet,
    alias: &str,
    start: usize,
    end: usize,
    quote: &str,
) -> Result<&'a EvidenceRecord> {
    let id = packet.aliases.get(alias).context("Unknown source span")?;
    let row = packet
        .spans
        .iter()
        .find(|r| &r.id == id)
        .context("Missing source span")?;
    let EvidenceFeature::SourceText { literal, .. } = &row.feature else {
        anyhow::bail!("Not source text");
    };
    ensure!(
        start < end && !quote.trim().is_empty() && literal.get(start..end) == Some(quote),
        "Quote is not the exact UTF-8 source slice"
    );
    Ok(row)
}

/// A model's integer offsets are hints. A unique exact quote in the cited span
/// gives a deterministic canonical byte range, never a corrected literal. An
/// ambiguous quote must already carry an exact valid range or remains rejected.
pub fn canonicalize_offsets(packet: &Packet, raw: &Value) -> Result<Value> {
    let mut output: Output = serde_json::from_value(raw.clone())?;
    let locate = |span: &str, quote: &str, start: &mut usize, end: &mut usize| -> Result<()> {
        if source_row(packet, span, *start, *end, quote).is_ok() {
            return Ok(());
        }
        ensure!(!quote.trim().is_empty(), "Empty quote cannot be aligned");
        let id = packet.aliases.get(span).context("Unknown alignment span")?;
        let row = packet
            .spans
            .iter()
            .find(|r| &r.id == id)
            .context("Unknown alignment source")?;
        let text = text_of(row);
        let positions: Vec<_> = text
            .match_indices(quote)
            .take(2)
            .map(|(position, _)| position)
            .collect();
        ensure!(
            positions.len() == 1,
            "Quote does not have a unique exact source alignment"
        );
        *start = positions[0];
        *end = *start + quote.len();
        Ok(())
    };
    for mention in &mut output.mentions {
        locate(
            &mention.span,
            &mention.quote,
            &mut mention.start,
            &mut mention.end,
        )?;
    }
    for statement in &mut output.statements {
        locate(
            &statement.span,
            &statement.quote,
            &mut statement.start,
            &mut statement.end,
        )?;
    }
    Ok(serde_json::to_value(output)?)
}

fn text_of(row: &EvidenceRecord) -> &str {
    if let EvidenceFeature::SourceText { literal, .. } = &row.feature {
        literal
    } else {
        ""
    }
}
fn clauses(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', ';']).flat_map(|line| line.split(". "))
}
/// A possessive label identifies its own subject. A generic label needs
/// one unambiguous printed holder, with the rows that establish that role.
fn field_support<'a>(
    packet: &'a Packet,
    mention: &Mention,
    subject: &Mention,
    omitted: impl Iterator<Item = &'a EvidenceRecord>,
) -> Option<Vec<&'a EvidenceRecord>> {
    let field = mention.field.as_deref().unwrap_or("");
    let row = packet
        .aliases
        .get(&mention.span)
        .and_then(|id| packet.spans.iter().find(|r| &r.id == id))?;
    let matching = clauses(text_of(row))
        .filter_map(crate::connected::document_policy::split_label_value)
        .filter(|(_, value)| value.trim() == mention.quote)
        .map(|(label, _)| label.trim());
    let mut generic = false;
    for label in matching {
        let lower = label.to_lowercase();
        let forbidden = [
            "issuer",
            "footer",
            "employer contact",
            "recipient",
            "company",
            "office",
        ];
        // A holder field cannot borrow another document role's contact/address.
        if forbidden.iter().any(|word| lower.contains(word))
            && !matches!(
                mention.document_role.as_str(),
                "issuer" | "employer" | "recipient"
            )
        {
            continue;
        }
        let specific = lower.strip_prefix(&format!("{}'s ", subject.quote.to_lowercase()));
        if matches!(field, "phone" | "email") && specific.is_none() && !lower.starts_with("holder ")
        {
            continue; // An unqualified footer contact is not a holder contact.
        }
        let bare = specific
            .unwrap_or(&lower)
            .strip_prefix("holder ")
            .unwrap_or(specific.unwrap_or(&lower));
        let supported_label = domains::canonical_field("", bare) == field
            || field == "identifier_value"
                && matches!(
                    bare,
                    "identifier"
                        | "identifier value"
                        | "passport number"
                        | "pan number"
                        | "aadhaar number"
                );
        if supported_label {
            if specific.is_some() {
                return Some(vec![]);
            }
            generic = true;
        }
    }
    if !generic
        || !matches!(
            mention.document_role.as_str(),
            "holder" | "employee" | "student" | "named_person"
        )
    {
        return None;
    }
    let mut supporting = Vec::new();
    for row in packet.spans.iter().chain(omitted) {
        let mut printed = false;
        for (_, value) in
            clauses(text_of(row)).filter_map(crate::connected::document_policy::printed_holder)
        {
            if value != subject.quote {
                return None;
            }
            printed = true;
        }
        if printed {
            supporting.push(row);
        }
    }
    (!supporting.is_empty()).then_some(supporting)
}

/// The model can find paraphrases, but a typed explicit edge requires a checked
/// direction/polarity construction. Unchecked constructions stay literal text.
fn explicit_statement(statement: &Statement, subject: &Mention, object: &Mention) -> bool {
    let clean = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
            .replace('’', "'")
    };
    let q = clean(&statement.quote);
    if q.contains('?')
        || [
            "not true",
            "false that",
            "false:",
            "rumor",
            "rumour",
            "claims that",
            "अफवाह",
            "सच नहीं",
            "झूठ",
            "दावा",
            "कहा कि",
            "कहते हैं",
        ]
        .iter()
        .any(|s| q.contains(s))
    {
        return false;
    }
    let a = clean(&subject.quote);
    let b = clean(&object.quote);
    let neg = if statement.polarity == Polarity::Negative {
        "not "
    } else {
        ""
    };
    if statement.polarity == Polarity::Neutral {
        return false;
    }
    let hindi_q = clean(&q.replace([',', '।'], " "));
    // Never let a positive prefix swallow a later Hindi negation. Reported or
    // interrogative constructions remain source text without an explicit edge.
    if hindi_q.split_whitespace().any(|w| w == "क्या")
        || statement.polarity == Polarity::Positive
            && hindi_q.split_whitespace().any(|w| w == "नहीं")
    {
        return false;
    }
    let hindi_neg = if statement.polarity == Polarity::Negative {
        "नहीं "
    } else {
        ""
    };
    let hindi_directed = |a: &str, b: &str, terms: &[(&str, &str)]| {
        terms.iter().any(|(case, term)| {
            ["है", "हैं"].iter().any(|verb| {
                [
                    format!("{a} {b} {case} {term} {hindi_neg}{verb}"),
                    format!("{b} {case} {term} {a} {hindi_neg}{verb}"),
                ]
                .iter()
                .any(|pattern| hindi_q.contains(pattern))
            })
        })
    };
    let hindi_symmetric = |terms: &[(&str, &str)], plurals: &[&str]| {
        hindi_directed(&a, &b, terms)
            || hindi_directed(&b, &a, terms)
            || plurals.iter().any(|term| {
                [
                    format!("{a} और {b} {term} {hindi_neg}हैं"),
                    format!("{b} और {a} {term} {hindi_neg}हैं"),
                ]
                .iter()
                .any(|p| hindi_q.contains(p))
            })
    };
    let directed = |a: &str, b: &str, terms: &[&str]| {
        terms.iter().any(|term| {
            [
                format!("{a} is {neg}the {term} of {b}"),
                format!("{a} is {neg}{term} of {b}"),
                format!("{a} is {neg}{b}'s {term}"),
                format!("{b}'s {term} is {neg}{a}"),
            ]
            .iter()
            .any(|pattern| q.contains(pattern))
        })
    };
    let symmetric = |terms: &[&str], plural: &str| {
        directed(&a, &b, terms)
            || directed(&b, &a, terms)
            || q.contains(&format!("{a} and {b} are {neg}{plural}"))
            || q.contains(&format!("{b} and {a} are {neg}{plural}"))
    };
    let world = statement.polarity == Polarity::Positive
        && world_statement(&q, &a, &b, statement.predicate, &statement.quote);
    world
        || match statement.predicate {
            Predicate::ParentOf => {
                directed(&a, &b, &["father", "mother", "parent"])
                    || directed(&b, &a, &["son", "daughter", "child"])
                    || hindi_directed(&a, &b, &[("के", "पिता"), ("की", "माता"), ("की", "माँ")])
                    || hindi_directed(
                        &b,
                        &a,
                        &[("का", "बेटा"), ("की", "बेटी"), ("का", "पुत्र"), ("की", "पुत्री")],
                    )
                    || statement.polarity == Polarity::Positive && {
                        let labels: BTreeMap<_, _> = statement
                            .quote
                            .lines()
                            .filter_map(|line| line.split_once([':', '：']))
                            .map(|(k, v)| (clean(k), clean(v)))
                            .collect();
                        ["name", "नाम"].iter().any(|k| labels.get(*k) == Some(&b))
                            && [
                                "father",
                                "mother",
                                "father's name",
                                "mother's name",
                                "पिता",
                                "माता",
                            ]
                            .iter()
                            .any(|key| labels.get(*key) == Some(&a))
                    }
            }
            Predicate::SpouseOf => {
                symmetric(&["spouse", "husband", "wife"], "spouses")
                    || hindi_symmetric(&[("के", "पति"), ("की", "पत्नी")], &["पति पत्नी", "विवाहित"])
            }
            Predicate::PartnerOf => {
                symmetric(&["partner"], "partners")
                    || hindi_symmetric(&[("के", "जीवनसाथी")], &["जीवनसाथी"])
            }
            Predicate::SiblingOf => {
                symmetric(&["sibling", "brother", "sister"], "siblings")
                    || hindi_symmetric(&[("का", "भाई"), ("की", "बहन")], &["भाई बहन", "भाई", "बहनें"])
            }
            Predicate::RelativeOf => symmetric(
                &[
                    "relative",
                    "cousin",
                    "aunt",
                    "uncle",
                    "grandmother",
                    "grandfather",
                ],
                "relatives",
            ),
            Predicate::FriendOf => {
                symmetric(&["friend"], "friends")
                    || hindi_symmetric(&[("का", "दोस्त"), ("के", "मित्र")], &["दोस्त", "मित्र"])
            }
            Predicate::ColleagueOf => {
                symmetric(&["colleague"], "colleagues")
                    || hindi_symmetric(&[("के", "सहकर्मी")], &["सहकर्मी"])
            }
            Predicate::CaregiverOf => directed(&a, &b, &["caregiver"]),
            Predicate::EmployedBy => {
                q.contains(&format!("{a} is {neg}employed by {b}"))
                    || statement.polarity == Polarity::Positive
                        && q.contains(&format!("{a} works for {b}"))
            }
            Predicate::EnrolledAt => q.contains(&format!("{a} is {neg}enrolled at {b}")),
            Predicate::LivesAt
            | Predicate::WorksAtSite
            | Predicate::StudiesAtSite
            | Predicate::PlannedTravel
                if statement.polarity == Polarity::Positive =>
            {
                let verb = match statement.predicate {
                    Predicate::LivesAt => "lives at",
                    Predicate::WorksAtSite => "works at",
                    Predicate::StudiesAtSite => "studies at",
                    _ => "plans to visit",
                };
                q.contains(&format!("{a} {verb} {b}"))
            }
            _ => false,
        }
}

/// Relationship words in widely used languages beyond English and Hindi.
/// Parent and child words name no direction here, so in free text they only
/// support the direction-free "relative". Words that are also common ordinary
/// words in another listed language ("prima", before; "hala", still; "mari",
/// let's; "ibu", Mrs.; "saudara", you) or polite forms of address for people
/// who are not kin ("阿姨", "삼촌", "amca") are left out.
const WORLD_RELATIONS: &[(Predicate, &[&str])] = &[
    (
        Predicate::SpouseOf,
        &[
            "esposa",
            "esposo",
            "marido",
            "cônjuge",
            "conjuge",
            "casados",
            "épouse",
            "époux",
            "conjoint",
            "conjointe",
            "mariés",
            "moglie",
            "marito",
            "coniuge",
            "sposati",
            "echtgenote",
            "echtgenoot",
            "getrouwd",
            "ehefrau",
            "ehemann",
            "gattin",
            "gatte",
            "verheiratet",
            "karısı",
            "kocası",
            "evli",
            "istri",
            "suami",
            "menikah",
            "жена",
            "муж",
            "супруг",
            "супруга",
            "женаты",
            "زوجة",
            "زوج",
            "متزوجان",
            "妻子",
            "丈夫",
            "配偶",
            "夫妻",
            "夫婦",
            "아내",
            "남편",
            "배우자",
            "부부",
        ],
    ),
    (
        Predicate::PartnerOf,
        &[
            "pareja",
            "novio",
            "novia",
            "companheiro",
            "companheira",
            "namorado",
            "namorada",
            "partenaire",
            "compagnon",
            "compagne",
            "fidanzato",
            "fidanzata",
            "compagno",
            "compagna",
            "lebensgefährte",
            "lebensgefährtin",
            "pacar",
            "партнёр",
            "партнер",
            "شريك",
            "شريكة",
            "伴侣",
            "男朋友",
            "女朋友",
            "恋人",
            "彼氏",
            "애인",
            "연인",
            "남자친구",
            "여자친구",
        ],
    ),
    (
        Predicate::SiblingOf,
        &[
            "hermano",
            "hermana",
            "hermanos",
            "irmão",
            "irmã",
            "irmãos",
            "frère",
            "sœur",
            "soeur",
            "fratello",
            "sorella",
            "fratelli",
            "broer",
            "zus",
            "bruder",
            "schwester",
            "geschwister",
            "kardeş",
            "kardeşi",
            "kakak",
            "adik",
            "брат",
            "сестра",
            "أخ",
            "أخت",
            "شقيق",
            "شقيقة",
            "兄弟",
            "姐妹",
            "哥哥",
            "姐姐",
            "弟弟",
            "妹妹",
            "형제",
        ],
    ),
    (
        Predicate::FriendOf,
        &[
            "amigo",
            "amiga",
            "amigos",
            "amie",
            "amis",
            "amico",
            "amica",
            "amici",
            "vriend",
            "vriendin",
            "freund",
            "freundin",
            "arkadaş",
            "arkadaşı",
            "teman",
            "sahabat",
            "друг",
            "подруга",
            "صديق",
            "صديقة",
            "朋友",
            "友人",
            "友達",
            "친구",
        ],
    ),
    (
        Predicate::ColleagueOf,
        &[
            "colega",
            "colegas",
            "collègue",
            "collega",
            "kollege",
            "kollegin",
            "iş arkadaşı",
            "rekan kerja",
            "коллега",
            "زميل",
            "زميلة",
            "同事",
            "同僚",
            "동료",
        ],
    ),
    (
        Predicate::RelativeOf,
        &[
            "pariente",
            "parente",
            "tío",
            "tía",
            "tio",
            "tia",
            "abuelo",
            "abuela",
            "avô",
            "avó",
            "cousin",
            "cousine",
            "oncle",
            "grand-père",
            "grand-mère",
            "cugino",
            "cugina",
            "zio",
            "zia",
            "nonno",
            "nonna",
            "oom",
            "oma",
            "verwandte",
            "verwandter",
            "onkel",
            "großvater",
            "großmutter",
            "akraba",
            "kuzen",
            "kerabat",
            "sepupu",
            "paman",
            "bibi",
            "kakek",
            "nenek",
            "родственник",
            "родственница",
            "дядя",
            "тётя",
            "тетя",
            "дедушка",
            "бабушка",
            "亲戚",
            "表哥",
            "表姐",
            "堂兄",
            "舅舅",
            "爷爷",
            "奶奶",
            "外公",
            "外婆",
            "親戚",
            "叔父",
            "叔母",
            "祖父",
            "祖母",
            "いとこ",
            "친척",
            "사촌",
            "고모",
            "할아버지",
            "할머니",
            // Parent and child words: family, direction unknown.
            "madre",
            "padre",
            "hijo",
            "hija",
            "mãe",
            "pai",
            "filho",
            "filha",
            "mère",
            "père",
            "fils",
            "fille",
            "figlio",
            "figlia",
            "moeder",
            "vader",
            "zoon",
            "dochter",
            "mutter",
            "vater",
            "sohn",
            "tochter",
            "annesi",
            "babası",
            "oğlu",
            "ayah",
            "anak",
            "мать",
            "мама",
            "отец",
            "папа",
            "сын",
            "дочь",
            "والدة",
            "والد",
            "ابن",
            "ابنة",
            "母亲",
            "父亲",
            "妈妈",
            "爸爸",
            "儿子",
            "女儿",
            "母親",
            "父親",
            "息子",
            "어머니",
            "아버지",
            "엄마",
            "아빠",
            "아들",
            "딸",
        ],
    ),
];

/// Words that make a sentence a denial, a question or hearsay. Such a
/// sentence never becomes a relationship, whatever else it says.
const WORLD_DOUBT: &[&str] = &[
    "no",
    "not",
    "nunca",
    "não",
    "nao",
    "ne",
    "pas",
    "non",
    "nicht",
    "kein",
    "keine",
    "niet",
    "geen",
    "değil",
    "tidak",
    "bukan",
    "не",
    "нет",
    "لا",
    "ليس",
    "ليست",
    "لم",
    "dicen",
    "dizem",
    "rumeur",
    "gerücht",
    "angeblich",
    "говорят",
    "يقال",
    "据说",
    "听说",
    "不是",
    "没有",
    "沒有",
    "ではない",
    "じゃない",
    "아니",
    "않",
];

/// Han and kana words are written without spaces: matched anywhere.
fn unspaced(term: &str) -> bool {
    term.chars()
        .any(|c| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF))
}

fn hangul(term: &str) -> bool {
    term.chars().all(|c| matches!(c as u32, 0xAC00..=0xD7AF))
}

/// Korean case particles and copulas that may follow a relationship word in
/// the same written word ("친구입니다"). Anything else makes a different word
/// ("딸기", strawberry, is not "딸").
const HANGUL_ENDINGS: &[&str] = &[
    "",
    "이",
    "가",
    "은",
    "는",
    "을",
    "를",
    "의",
    "와",
    "과",
    "도",
    "에게",
    "한테",
    "이다",
    "입니다",
    "이에요",
    "예요",
    "이야",
    "야",
    "들",
    "들이",
    "들은",
    "들의",
    "들과",
    "였다",
    "이었다",
    "였어요",
    "이었어요",
    "였습니다",
    "이었습니다",
];

/// Han and kana relationship words that are also part of an unrelated
/// compound: (term, text right before it, text right after it).
/// "大丈夫" means "all right", not "husband".
const UNSPACED_TRAPS: &[(&str, &str, &str)] = &[("丈夫", "大", ""), ("いとこ", "い", "")];

/// Whether `text` holds `term` as a word: whole, with a following Korean
/// particle, or after Arabic "ال"; anywhere for Han and kana.
fn has_term(text: &str, term: &str) -> bool {
    if unspaced(term) {
        return text.contains(term);
    }
    let words: Vec<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '\''))
        .filter(|w| !w.is_empty())
        .collect();
    let phrase: Vec<&str> = term.split(' ').collect();
    if phrase.len() > 1 {
        return words.windows(phrase.len()).any(|w| w == phrase.as_slice());
    }
    words.iter().any(|w| word_is(w, term))
}

fn word_is(word: &str, term: &str) -> bool {
    word == term
        || hangul(term)
            && word
                .strip_prefix(term)
                .is_some_and(|rest| HANGUL_ENDINGS.contains(&rest))
        || word.strip_prefix("ال") == Some(term)
}

/// Stands for either person's name in the tokenised sentence.
const NAME_MARK: char = '\u{E000}';
/// How many words may separate a relationship word from a name: enough for
/// "amie de B", "B sind Geschwister" or "B의 친구", not enough for a word that
/// belongs to someone else later in the sentence ("A und B besuchten Carlas
/// Bruder").
const NEAR: usize = 2;

#[derive(PartialEq)]
enum Token<'a> {
    Name,
    Word(&'a str),
}

fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut out = vec![];
    let mut start = None;
    for (i, c) in text.char_indices() {
        let word = c != NAME_MARK && (c.is_alphanumeric() || c == '-' || c == '\'');
        if !word && let Some(s) = start.take() {
            out.push(Token::Word(&text[s..i]));
        }
        if word && start.is_none() {
            start = Some(i);
        }
        if c == NAME_MARK {
            out.push(Token::Name);
        }
    }
    if let Some(s) = start {
        out.push(Token::Word(&text[s..]));
    }
    out
}

/// Whether a relationship word stands next to one of the two names, as in
/// "A est une amie de B", "B's X", "X von B", "B'nin X" or "B的X". A word
/// elsewhere in the sentence may describe someone else.
fn related_term(tokens: &[Token], term: &str) -> bool {
    let name_at = |i: Option<usize>| i.is_some_and(|i| tokens.get(i) == Some(&Token::Name));
    let near = |first: usize, last: usize| {
        (1..=NEAR).any(|d| name_at(first.checked_sub(d)) || name_at(Some(last + d)))
    };
    let word = |i: usize| match tokens.get(i) {
        Some(Token::Word(w)) => Some(*w),
        _ => None,
    };
    if unspaced(term) {
        return (0..tokens.len()).any(|i| {
            let Some(w) = word(i) else { return false };
            w.match_indices(term).any(|(at, _)| {
                let (before, after) = (&w[..at], &w[at + term.len()..]);
                let trapped = UNSPACED_TRAPS.iter().any(|(t, b, a)| {
                    *t == term
                        && (!b.is_empty() && before.ends_with(b)
                            || !a.is_empty() && after.starts_with(a))
                });
                let (pre, post) = (before.chars().count(), after.chars().count());
                !trapped
                    && (pre <= NEAR && name_at(i.checked_sub(1))
                        || post <= NEAR && name_at(Some(i + 1))
                        || pre == 0 && name_at(i.checked_sub(2))
                        || post == 0 && name_at(Some(i + 2)))
            })
        });
    }
    let phrase: Vec<&str> = term.split(' ').collect();
    (0..tokens.len()).any(|i| {
        let matched = if phrase.len() > 1 {
            (0..phrase.len()).all(|k| word(i + k) == Some(phrase[k]))
        } else {
            word(i).is_some_and(|w| word_is(w, term))
        };
        // "друг друга" is "each other", not "friend".
        let reciprocal = term == "друг" && word(i + 1).is_some_and(|w| w.starts_with("друг"));
        matched && !reciprocal && near(i, i + phrase.len() - 1)
    })
}

/// A relationship stated in a language other than English or Hindi: both
/// people named, a word for the relationship next to one of them, and no
/// denial, question or hearsay. Directed parent/child edges need labelled
/// fields ("Nome da mãe:").
fn world_statement(q: &str, a: &str, b: &str, predicate: Predicate, quote: &str) -> bool {
    if a.is_empty() || b.is_empty() || a == b || !q.contains(a) || !q.contains(b) {
        return false;
    }
    if q.contains(['¿', '؟', '？']) {
        return false;
    }
    // Names can contain relationship characters (a Japanese name ending in
    // 夫): only the words around the names count. The longer name is marked
    // first so a name inside the other is not split.
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let marked = q
        .replace(long, &format!(" {NAME_MARK} "))
        .replace(short, &format!(" {NAME_MARK} "));
    let rest = marked.replace(NAME_MARK, " ");
    if WORLD_DOUBT.iter().any(|w| has_term(&rest, w)) {
        return false;
    }
    if predicate == Predicate::ParentOf {
        return labelled_parent(quote, a, b);
    }
    let tokens = tokens(&marked);
    WORLD_RELATIONS
        .iter()
        .filter(|(p, _)| *p == predicate)
        .flat_map(|(_, terms)| terms.iter())
        .any(|term| related_term(&tokens, term))
}

/// "Name: B" with "Mother's name: A" (in any supported language): A is B's
/// parent.
fn labelled_parent(quote: &str, a: &str, b: &str) -> bool {
    const NAME: &[&str] = &["name", "नाम"];
    const PARENT: &[&str] = &[
        "nombre del padre",
        "nombre de la madre",
        "padre",
        "madre",
        "nome do pai",
        "nome da mãe",
        "pai",
        "mãe",
        "nom du père",
        "nom de la mère",
        "père",
        "mère",
        "nome del padre",
        "nome della madre",
        "naam vader",
        "naam moeder",
        "name des vaters",
        "name der mutter",
        "vater",
        "mutter",
        "baba adı",
        "anne adı",
        "ana adı",
        "nama ayah",
        "nama ibu",
        "имя отца",
        "имя матери",
        "отец",
        "мать",
        "اسم الأب",
        "اسم الأم",
        "父亲",
        "母亲",
        "父親",
        "母親",
        "父",
        "母",
        "아버지",
        "어머니",
    ];
    let clean = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let labels: BTreeMap<String, String> = quote
        .lines()
        .filter_map(|line| line.split_once([':', '：']))
        .map(|(k, v)| (clean(k), clean(v)))
        .collect();
    // A shared surname is never kinship evidence: "Surname: B" does not name
    // the child.
    const SURNAME: &[&str] = &[
        "surname",
        "last name",
        "family name",
        "apellido",
        "apellidos",
        "sobrenome",
        "cognome",
        "nom",
        "nom de famille",
        "nachname",
        "familienname",
        "achternaam",
        "soyadı",
        "soyad",
        "фамилия",
        "姓",
        "성",
    ];
    let named = |key: &str| !SURNAME.contains(&key) && labels.get(key).is_some_and(|v| v == b);
    (NAME.iter().any(|k| named(k))
        || crate::connected::world_labels::NAME_LABELS
            .iter()
            .any(|k| named(k)))
        && PARENT
            .iter()
            .any(|k| labels.get(*k).is_some_and(|v| v == a))
}

fn contextual_statement(
    packet: &Packet,
    statement: &Statement,
    subject: &Mention,
    object: &Mention,
) -> Result<bool> {
    let row = source_row(
        packet,
        &statement.span,
        statement.start,
        statement.end,
        &statement.quote,
    )?;
    let text = text_of(row);
    let boundary = |c: char| {
        matches!(
            c,
            '\n' | '.' | '।' | '!' | '?' | ';' | '。' | '！' | '？' | '؟' | '؛'
        )
    };
    let start = text[..statement.start]
        .char_indices()
        .rev()
        .find(|(_, c)| boundary(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = text[statement.end..]
        .char_indices()
        .find(|(_, c)| boundary(*c))
        .map_or(text.len(), |(i, c)| statement.end + i + c.len_utf8());
    let mut contextual = statement.clone();
    contextual.quote = text[start..end].to_owned();
    Ok(explicit_statement(&contextual, subject, object))
}
pub fn validate(packet: &Packet, raw: &Value) -> Result<Output> {
    validate_statements(packet, raw, false)
}

/// With `drop_unsupported`, a statement the source text does not support is
/// removed instead of failing the answer, so the names, fields and dates read
/// from the same text are kept. Used only once a repair has also failed.
fn validate_statements(packet: &Packet, raw: &Value, drop_unsupported: bool) -> Result<Output> {
    let mut out: Output = serde_json::from_value(raw.clone())?;
    ensure!(
        out.mentions.len() <= 8
            && out.statements.len() <= 8
            && out.dates.len() <= 4
            && out.normalizations.len() <= 4,
        "Enrichment item cap exceeded"
    );
    ensure!(
        out.mentions
            .iter()
            .map(|m| m.quote.chars().count())
            .sum::<usize>()
            + out
                .statements
                .iter()
                .map(|s| s.quote.chars().count())
                .sum::<usize>()
            <= 256,
        "Aggregate quote ceiling exceeded"
    );
    ensure!(
        serde_json::to_vec(raw)?.len() <= 16384,
        "Oversized enrichment body"
    );
    let mentions: BTreeMap<_, _> = out.mentions.iter().map(|m| (m.id.as_str(), m)).collect();
    ensure!(
        mentions.len() == out.mentions.len(),
        "Duplicate mention aliases"
    );
    for mention in &out.mentions {
        ensure!(
            (1..=8).any(|i| mention.id == format!("M{i}")),
            "Unknown mention alias"
        );
        ensure!(
            ROLES.contains(&mention.document_role.as_str()),
            "Unknown document role"
        );
        source_row(
            packet,
            &mention.span,
            mention.start,
            mention.end,
            &mention.quote,
        )?;
        match mention.kind.as_str() {
            "person" | "organization" | "place" => ensure!(
                (mention.field.is_none() || mention.field.as_deref() == Some("name"))
                    && mention.subject.is_none(),
                "Entity mention cannot carry a field or invented subject"
            ),
            "field" => {
                ensure!(
                    mention
                        .field
                        .as_deref()
                        .is_some_and(|f| FIELDS.contains(&f)),
                    "Unknown literal field"
                );
                if let Some(subject) = &mention.subject {
                    ensure!(
                        mentions
                            .get(subject.as_str())
                            .is_some_and(|s| s.kind == "person" || s.kind == "organization"),
                        "Field subject is not a named source entity"
                    );
                    ensure!(
                        field_support(
                            packet,
                            mention,
                            mentions[subject.as_str()],
                            std::iter::empty()
                        )
                        .is_some(),
                        "Field label or subject/document role is not explicitly supported"
                    );
                }
            }
            _ => anyhow::bail!("Unknown mention kind"),
        }
    }
    let supported = |statement: &Statement| -> Result<()> {
        source_row(
            packet,
            &statement.span,
            statement.start,
            statement.end,
            &statement.quote,
        )?;
        let subject = mentions
            .get(statement.subject.as_str())
            .context("Unknown statement subject")?;
        ensure!(
            subject.kind == "person",
            "Statement subject must be a named person"
        );
        let object = statement
            .object
            .as_ref()
            .map(|id| {
                mentions
                    .get(id.as_str())
                    .context("Unknown statement object")
            })
            .transpose()?;
        let speaker = statement
            .speaker
            .as_ref()
            .map(|id| mentions.get(id.as_str()).context("Unknown speaker"))
            .transpose()?;
        ensure!(
            speaker.is_none_or(|s| s.kind == "person" && s.document_role == "speaker"),
            "Speaker/viewpoint is not explicitly source-bound"
        );
        for mention in std::iter::once(subject).chain(object) {
            ensure!(
                statement.quote.contains(&mention.quote)
                    || speaker.is_some_and(|s| s.id == mention.id),
                "Statement does not quote its named participant or explicit speaker"
            );
        }
        let expected_object = match statement.predicate {
            Predicate::ParentOf
            | Predicate::SpouseOf
            | Predicate::PartnerOf
            | Predicate::SiblingOf
            | Predicate::RelativeOf
            | Predicate::FriendOf
            | Predicate::ColleagueOf
            | Predicate::CaregiverOf => "person",
            Predicate::EmployedBy | Predicate::EnrolledAt => "organization",
            Predicate::LivesAt
            | Predicate::WorksAtSite
            | Predicate::StudiesAtSite
            | Predicate::PlannedTravel => "place",
            _ => anyhow::bail!("Predicate outside enrichment contract"),
        };
        ensure!(
            object.is_some_and(|o| o.kind == expected_object && o.id != subject.id),
            "Statement direction or endpoint kind mismatch"
        );
        ensure!(
            explicit_statement(statement, subject, object.unwrap())
                && contextual_statement(packet, statement, subject, object.unwrap())?,
            "Quoted statement does not support the supplied role, polarity and direction"
        );
        Ok(())
    };
    let mut kept = vec![];
    for statement in &out.statements {
        match supported(statement) {
            Ok(()) => kept.push(false),
            Err(_) if drop_unsupported => kept.push(true),
            Err(error) => return Err(error),
        }
    }
    let mut kept = kept.into_iter().map(|dropped| !dropped);
    out.statements.retain(|_| kept.next().unwrap_or(false));
    for date in &out.dates {
        let mention = mentions
            .get(date.mention.as_str())
            .context("Unknown date mention")?;
        ensure!(
            DATE_ROLES.contains(&date.role.as_str())
                && mention.kind == "field"
                && mention.field.as_ref() == Some(&date.role),
            "Date role must match its literal field"
        );
    }
    for normalization in &out.normalizations {
        let mention = mentions
            .get(normalization.mention.as_str())
            .context("Unknown normalization mention")?;
        ensure!(
            matches!(
                (normalization.kind.as_str(), mention.kind.as_str()),
                ("name", "person" | "organization") | ("place", "place")
            ),
            "Invalid normalization provenance"
        );
    }
    Ok(out)
}
fn cited(
    base: &EvidenceRecord,
    feature: EvidenceFeature,
    start: usize,
    end: usize,
    version: &str,
) -> EvidenceRecord {
    let mut row = base.clone();
    // Preserve the same review requirement as direct document extraction.
    if matches!(&base.feature, EvidenceFeature::SourceText {source_kind,..} if source_kind=="ocr_text_only")
        && matches!(&feature, EvidenceFeature::LiteralField {field,..} if policy::sensitive_field(field))
    {
        row.transcription = TranscriptionQuality::UncertainOcr;
    }
    row.id.clear();
    row.feature = feature;
    row.producer_version = version.into();
    row.dependencies.insert(Dependency {
        id: base.id.clone(),
        revision: base.id.clone(),
        kind: DependencyKind::Observed,
    });
    for region in &mut row.sources {
        region.utf8_span = Some([start, end]);
    }
    row
}
pub fn adopt(
    index: &mut EvidenceIndex,
    packet: &Packet,
    output: &Output,
    version: &str,
) -> Result<usize> {
    // Validate again at the source-to-typed-evidence boundary.
    validate(packet, &serde_json::to_value(output)?)?;
    let mut entities = BTreeMap::new();
    let mut count = 0;
    for mention in output.mentions.iter().filter(|m| m.kind != "field") {
        let base = source_row(
            packet,
            &mention.span,
            mention.start,
            mention.end,
            &mention.quote,
        )?;
        let subject = match mention.kind.as_str() {
            "person" => index::documentary(index, &packet.source_id, &mention.quote)?,
            "organization" => {
                domains::organization(index, &packet.source_id, &mention.quote, base)?
            }
            "place" => {
                let id = format!(
                    "document-place-{}",
                    fingerprint(&(&packet.source_id, domains::normalize_name(&mention.quote)))?
                );
                let s = SubjectRef {
                    kind: SubjectKind::Place,
                    id: id.clone(),
                    generation: policy::ENRICHMENT.into(),
                    membership_revision: None,
                };
                index.entities.entry(id).or_insert(DossierEntity {
                    subject: s.clone(),
                    entity_revision: fingerprint(&s)?,
                    display_label: mention.quote.clone(),
                    aliases: vec![],
                    origin: EntityOrigin::Geographic,
                    owner: false,
                    source_subject_links: BTreeSet::new(),
                    thumbnail_source: None,
                    distinct_days: 0,
                    coverage: index::coverage(),
                });
                s
            }
            _ => unreachable!(),
        };
        let id = index.insert(cited(
            base,
            EvidenceFeature::LiteralField {
                field: "name".into(),
                literal: mention.quote.clone(),
                normalized: Some(domains::normalize_name(&mention.quote)),
                subject: subject.clone(),
                document_role: mention.document_role.clone(),
            },
            mention.start,
            mention.end,
            version,
        ))?;
        if let Some(e) = index.entities.get_mut(&subject.id) {
            e.source_subject_links.insert(Dependency {
                id: id.clone(),
                revision: id,
                kind: DependencyKind::Observed,
            });
        }
        entities.insert(mention.id.clone(), subject);
        count += 1;
    }
    for mention in output.mentions.iter().filter(|m| m.kind == "field") {
        let Some(subject) = mention.subject.as_ref().and_then(|s| entities.get(s)) else {
            continue;
        };
        let base = source_row(
            packet,
            &mention.span,
            mention.start,
            mention.end,
            &mention.quote,
        )?;
        let mut record = cited(
            base,
            EvidenceFeature::LiteralField {
                field: mention.field.clone().unwrap(),
                literal: mention.quote.clone(),
                normalized: None,
                subject: subject.clone(),
                document_role: mention.document_role.clone(),
            },
            mention.start,
            mention.end,
            version,
        );
        // The holder may have been read on a different row. A reliable
        // value alone cannot establish whose personal field this is.
        let holder = output
            .mentions
            .iter()
            .find(|m| Some(&m.id) == mention.subject.as_ref())
            .context("Missing field holder")?;
        let name = source_row(
            packet,
            &holder.span,
            holder.start,
            holder.end,
            &holder.quote,
        )?;
        // A second holder can be beyond the model's span or token limit.
        // Keep the other mentions when a field cannot be safely attributed.
        let omitted = packet
            .omitted_spans
            .iter()
            .filter_map(|id| index.evidence.get(id));
        let Some(printed) = field_support(packet, mention, holder, omitted) else {
            continue;
        };
        for support in std::iter::once(name).chain(printed.into_iter().filter(|r| r.id != name.id))
        {
            if support.id == base.id {
                continue;
            }
            if support.transcription == TranscriptionQuality::UncertainOcr
                || (policy::sensitive_field(mention.field.as_deref().unwrap_or_default())
                    && matches!(&support.feature, EvidenceFeature::SourceText{source_kind,..} if source_kind=="ocr_text_only"))
            {
                record.transcription = TranscriptionQuality::UncertainOcr;
            }
            record
                .sources
                .extend(support.sources.iter().cloned().map(|mut r| {
                    r.utf8_span = (support.id == name.id).then_some([holder.start, holder.end]);
                    r
                }));
            record.dependencies.insert(Dependency {
                id: support.id.clone(),
                revision: support.id.clone(),
                kind: DependencyKind::Observed,
            });
        }
        index.insert(record)?;
        count += 1;
    }
    for statement in &output.statements {
        let base = source_row(
            packet,
            &statement.span,
            statement.start,
            statement.end,
            &statement.quote,
        )?;
        index.insert(cited(
            base,
            EvidenceFeature::Statement {
                predicate: statement.predicate,
                subject: entities[&statement.subject].clone(),
                object: statement.object.as_ref().map(|id| entities[id].clone()),
                polarity: statement.polarity,
                literal: statement.quote.clone(),
                speaker: statement.speaker.as_ref().map(|id| entities[id].clone()),
            },
            statement.start,
            statement.end,
            version,
        ))?;
        count += 1;
    }
    // Date parsing/normalization is engine-owned. domains::derive consumes the
    // validated literal fields and preserves unknown date/calendar precision.
    Ok(count)
}
fn input(packet: &Packet, worker: &str, model: &str, contract: &str) -> Result<JobInput> {
    Ok(JobInput {
        task: TaskKind::Enrichment,
        selected_input: serde_json::to_value(packet)?,
        dependencies: BTreeSet::from([
            Dependency {
                id: format!("{SOURCE}{}", packet.source_id),
                revision: fingerprint(packet)?,
                kind: DependencyKind::Observed,
            },
            Dependency {
                id: PINS.into(),
                revision: fingerprint(&(worker, model))?,
                kind: DependencyKind::Policy,
            },
        ]),
        source_id: Some(packet.source_id.clone()),
        stages: BTreeSet::new(),
        aliases: packet.aliases.clone(),
        worker_version: worker.into(),
        model_version: model.into(),
        prompt_version: contract.into(),
        policy_version: policy::EFFORT.into(),
    })
}
fn validate_prepared(base: &Packet, prepared: &Prepared) -> Result<()> {
    ensure!(
        !prepared.packet.spans.is_empty()
            && prepared.input_tokens > 0
            && prepared.input_tokens <= policy::INPUT_TOKENS
            && prepared.repair_input_tokens > 0
            && prepared.repair_input_tokens <= policy::INPUT_TOKENS,
        "Invalid measured enrichment packet"
    );
    let mut expected = base.clone();
    while expected.spans.len() > prepared.packet.spans.len() {
        expected
            .omitted_spans
            .insert(expected.spans.pop().unwrap().id);
    }
    aliases(&mut expected);
    ensure!(
        fingerprint(&expected)? == fingerprint(&prepared.packet)?,
        "Enrichment repair changed source inputs"
    );
    Ok(())
}
fn success(job: &Job, packet: &Packet) -> Result<(Prepared, Output)> {
    ensure!(
        job.status == JobStatus::Success,
        "Enrichment not successful"
    );
    let expected = input(
        packet,
        &job.input.worker_version,
        &job.input.model_version,
        &job.input.prompt_version,
    )?;
    ensure!(
        fingerprint(&job.input)? == fingerprint(&expected)? && job.id == expected.id()?,
        "Enrichment job input mismatch"
    );
    let prepared: Prepared =
        serde_json::from_value(job.prepared.clone().context("No prepared enrichment")?)?;
    validate_prepared(packet, &prepared)?;
    let output = validate(
        &prepared.packet,
        job.response.as_ref().context("No enrichment response")?,
    )?;
    ensure!(
        job.result_revision.as_deref()
            == Some(fingerprint(&(&job.id, &job.response, &job.input.dependencies))?.as_str()),
        "Enrichment result digest mismatch"
    );
    Ok((prepared, output))
}
fn validate_raw(
    id: &str,
    prepared: &Prepared,
    raw: &Value,
    kind: &mut FailureKind,
    last_attempt: bool,
) -> Result<Value> {
    *kind = FailureKind::Provider;
    ensure!(raw["id"] == id, "Wrong enrichment response ID");
    if raw["error"].as_str() == Some("Incomplete or invalid constrained output") {
        *kind = FailureKind::Schema;
    }
    ensure!(
        raw.get("error").is_none(),
        "Enrichment provider error: {raw}"
    );
    *kind = FailureKind::Schema;
    ensure!(
        raw["output_tokens"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= policy::ENRICHMENT_OUTPUT_TOKENS as u64),
        "Missing/excessive enrichment output tokens"
    );
    let _: Output = serde_json::from_value(raw["body"].clone())?;
    *kind = FailureKind::Reference;
    let canonical = canonicalize_offsets(&prepared.packet, &raw["body"])?;
    Ok(serde_json::to_value(validate_statements(
        &prepared.packet,
        &canonical,
        last_attempt,
    )?)?)
}
fn replay_recorded(
    store: &Store,
    packets: &[Packet],
    resolver: &impl Fn(&Store, &Dependency) -> Result<Option<String>>,
) -> Result<()> {
    let by_source: BTreeMap<_, _> = packets.iter().map(|p| (&p.source_id, p)).collect();
    let pins = comparison::saved_pins(store)?;
    let contract = contract(store)?;
    for job in persistence::list::<Job>(store, RecordKind::Job)? {
        if job.input.task != TaskKind::Enrichment
            || job.input.prompt_version != contract
            || pins.as_ref().is_some_and(|(w, m)| {
                w != &job.input.worker_version || m != &job.input.model_version
            })
        {
            continue;
        }
        let Some(raw) = comparison::recorded_response(&job) else {
            continue;
        };
        let Some(packet) = job.input.source_id.as_ref().and_then(|s| by_source.get(s)) else {
            continue;
        };
        let mut kind = FailureKind::Reference;
        let result = (|| -> Result<Value> {
            let expected = input(
                packet,
                &job.input.worker_version,
                &job.input.model_version,
                &job.input.prompt_version,
            )?;
            ensure!(
                fingerprint(&expected)? == fingerprint(&job.input)? && expected.id()? == job.id,
                "Recorded enrichment input changed"
            );
            let prepared: Prepared = serde_json::from_value(
                job.prepared
                    .clone()
                    .context("No measured packet for recorded enrichment")?,
            )?;
            validate_prepared(packet, &prepared)?;
            // Same rule as live dispatch: lenient once an answer was already
            // rejected and this response is the repair.
            let repair = job.attempts.iter().any(|a| {
                matches!(
                    a.failure_kind,
                    Some(FailureKind::Schema | FailureKind::Reference)
                )
            });
            validate_raw(&job.id, &prepared, raw, &mut kind, repair)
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
pub fn apply_saved(store: &Store, index: &mut EvidenceIndex) -> Result<usize> {
    let contract = contract(store)?;
    let packets: BTreeMap<_, _> = packets(index)
        .into_iter()
        .map(|p| (p.source_id.clone(), p))
        .collect();
    let pins = comparison::saved_pins(store)?;
    let mut applied = BTreeSet::new();
    for job in persistence::list::<Job>(store, RecordKind::Job)?
        .into_iter()
        .filter(|j| j.input.task == TaskKind::Enrichment && j.status == JobStatus::Success)
    {
        if job.input.prompt_version != contract
            || pins.as_ref().is_some_and(|(w, m)| {
                w != &job.input.worker_version || m != &job.input.model_version
            })
        {
            continue;
        }
        let Some(packet) = job.input.source_id.as_ref().and_then(|id| packets.get(id)) else {
            continue;
        };
        if let Ok((prepared, output)) = success(&job, packet) {
            adopt(
                index,
                &prepared.packet,
                &output,
                &format!("{}/{}", job.input.prompt_version, job.id),
            )?;
            applied.insert(packet.source_id.clone());
        }
    }
    let count = applied.len();
    index.providers.insert(
        "text_enrichment".into(),
        if count == 0 {
            ProviderState::Unavailable {
                reason: "No validated enrichment on current source inputs; literal text retained"
                    .into(),
            }
        } else if count < packets.len() {
            ProviderState::Partial {
                version: contract.clone(),
                reason: format!(
                    "{count} of {} source packets enriched under shared allowance",
                    packets.len()
                ),
            }
        } else {
            ProviderState::Available { version: contract }
        },
    );
    Ok(count)
}
fn prepare(
    worker: &mut Worker,
    base: &Packet,
    id: &str,
    start: Instant,
    reserved: u64,
    contract: &str,
) -> Result<Prepared> {
    let mut packet = base.clone();
    while !packet.spans.is_empty() {
        let envelope = json!({"measure":[request_for_version(&packet,id,false,contract),request_for_version(&packet,&format!("{id}-repair"),true,contract)]});
        if serde_json::to_vec(&envelope)?.len() <= 512 * 1024 {
            let response = worker.request_bounded(&envelope, comparison::left(start, reserved)?)?;
            let measurements = response["measurements"]
                .as_array()
                .context("No enrichment token measurement")?;
            ensure!(
                measurements.len() == 2
                    && measurements[0]["id"] == id
                    && measurements[1]["id"] == format!("{id}-repair"),
                "Wrong enrichment measurement IDs"
            );
            let counts: Option<Vec<_>> = measurements
                .iter()
                .map(|v| v["input_tokens"].as_u64())
                .collect();
            if let Some(counts) = counts {
                ensure!(
                    counts.iter().all(|n| *n > 0),
                    "Invalid enrichment measurement"
                );
                if counts.iter().all(|n| *n <= policy::INPUT_TOKENS as u64) {
                    return Ok(Prepared {
                        packet,
                        input_tokens: counts[0] as usize,
                        repair_input_tokens: counts[1] as usize,
                    });
                }
            } else {
                ensure!(
                    measurements
                        .iter()
                        .any(crate::worker::reports_input_too_long),
                    "Enrichment tokenizer failed: {response}"
                );
            }
        }
        packet.omitted_spans.insert(packet.spans.pop().unwrap().id);
        aliases(&mut packet);
    }
    anyhow::bail!("No source span fits enrichment input limit")
}

pub fn run(
    store: &Store,
    inference: &Path,
    model: &Path,
    mut progress: impl FnMut(Progress),
) -> Result<EnrichmentStatus> {
    // Settling each job re-checks that its source is unchanged. Rebuilding the
    // whole evidence index for that took 6-13 s per job on a real library, so
    // the per-source fingerprints are kept for as long as no other connection
    // has committed (SQLite data_version). This pass's own writes are only
    // job/allowance receipts, which never change a packet; the progress
    // callback may write anything, so it drops the view.
    let current = std::cell::RefCell::new(None::<(i64, BTreeMap<String, String>)>);
    let resolver = |store: &Store, dependency: &Dependency| -> Result<Option<String>> {
        if dependency.id == PINS {
            return comparison::saved_pins(store)?
                .map(|pins| fingerprint(&pins))
                .transpose();
        }
        let Some(source) = dependency.id.strip_prefix(SOURCE) else {
            return Ok(None);
        };
        let version = store.revision_token()?.0;
        let mut saved = current.borrow_mut();
        if saved.as_ref().is_none_or(|(old, _)| *old != version) {
            let mut index = index::build(store)?;
            scope::configure(store, &mut index, &[])?;
            let fingerprints = packets(&index)
                .iter()
                .map(|p| Ok((p.source_id.clone(), fingerprint(p)?)))
                .collect::<Result<_>>()?;
            ensure!(
                store.revision_token()?.0 == version,
                "Enrichment sources changed during validation"
            );
            *saved = Some((version, fingerprints));
        }
        Ok(saved.as_ref().unwrap().1.get(source).cloned())
    };
    let progress = |p: Progress| {
        current.replace(None);
        progress(p)
    };
    run_with_resolver(store, inference, model, progress, resolver)
}
pub fn run_with_resolver(
    store: &Store,
    inference: &Path,
    model: &Path,
    mut progress: impl FnMut(Progress),
    resolver: impl Fn(&Store, &Dependency) -> Result<Option<String>>,
) -> Result<EnrichmentStatus> {
    let mut index = index::build(store)?;
    scope::configure(store, &mut index, &[])?;
    run_index_with_resolver(store, &mut index, inference, model, &mut progress, resolver)
}
pub fn run_index_with_resolver(
    store: &Store,
    index: &mut EvidenceIndex,
    inference: &Path,
    model: &Path,
    mut progress: impl FnMut(Progress),
    resolver: impl Fn(&Store, &Dependency) -> Result<Option<String>>,
) -> Result<EnrichmentStatus> {
    let contract = freeze_contract(store)?;
    let started = Instant::now();
    let mut status = EnrichmentStatus {
        reused: apply_saved(store, index)?,
        ..Default::default()
    };
    let packets = packets(index);
    let total = packets.len();
    replay_recorded(store, &packets, &resolver)?;
    status.reused = apply_saved(store, index)?;
    if total == status.reused {
        if total > 0 {
            let mut done = Progress::step("dossier_enrichment", total, total, started);
            done.reused = total;
            progress(done);
        }
        return Ok(status);
    }
    // Saved answers for any source stay applied above; only new requests are
    // limited to sources whose text can carry a printed name or label.
    let mut packets: Vec<_> = packets.into_iter().filter(worth_asking).collect();
    // Prefer labelled fields and authored context over isolated OCR words.
    // Stable sorting preserves source ID order within each priority.
    packets.sort_by_cached_key(|packet| {
        let mut labelled = false;
        let mut authored = false;
        for row in &packet.spans {
            if let EvidenceFeature::SourceText {
                literal,
                source_kind,
            } = &row.feature
            {
                labelled |= crate::connected::document_policy::split_label_value(literal)
                    .is_some_and(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty());
                authored |= matches!(source_kind.as_str(), "caption" | "description");
            }
        }
        (!labelled, !authored)
    });
    status.skipped = total - packets.len();
    let total = packets.len();
    if !inference.is_file() || !model.join("config.json").is_file() {
        status.deferred = total.saturating_sub(status.reused);
        status.reason = Some(
            "Prepared local enrichment provider unavailable; literal source text retained".into(),
        );
        return Ok(status);
    }
    let worker_pin = visual::file_digest(inference)?;
    let model_pin = crate::model::digest(&serde_json::to_vec(&visual::fingerprint_model(model)?)?);
    if comparison::saved_pins(store)?
        .as_ref()
        .is_some_and(|(w, m)| w != &worker_pin || m != &model_pin)
    {
        status.deferred = total.saturating_sub(status.reused);
        status.reason = Some("Enrichment provider differs from frozen pins".into());
        return Ok(status);
    }
    let mut slots =
        jobs::text_jobs_left(store, policy::EFFORT, TaskKind::Enrichment)?.unwrap_or(total);
    let mut scheduled = Vec::new();
    for packet in packets {
        let input = input(&packet, &worker_pin, &model_pin, &contract)?;
        let id = input.id()?;
        match jobs::load(store, &id)? {
            Some(job) if success(&job, &packet).is_ok() => continue,
            Some(job) if job.status != JobStatus::Pending => {
                // A terminal job from a previous pass cannot be tried again.
                status.deferred += 1;
                continue;
            }
            None if slots == 0 => {
                status.outside_allowance += 1;
                continue;
            }
            None => slots -= 1,
            Some(_) => {}
        }
        scheduled.push((packet, input, id));
    }
    let total = scheduled.len() + status.reused + status.failed;
    let mut worker = None;
    if total > 0 {
        progress(Progress {
            stage: "dossier_enrichment".into(),
            completed: status.reused,
            total,
            reused: status.reused,
            failed: 0,
            elapsed_seconds: started.elapsed().as_secs_f64(),
        });
    }
    for (packet, input, id) in scheduled {
        loop {
            let prior = jobs::load(store, &id)?;
            if prior
                .as_ref()
                .is_some_and(|j| j.status != JobStatus::Pending)
            {
                status.deferred += 1;
                break;
            }
            let repair = prior
                .as_ref()
                .and_then(|j| j.attempts.last())
                .is_some_and(|a| {
                    matches!(
                        a.failure_kind,
                        Some(FailureKind::Schema | FailureKind::Reference)
                    )
                });
            let job = match jobs::reserve(store, input.clone(), repair, comparison::now_ms()?) {
                Ok(job) => job,
                Err(error) => {
                    status.deferred += 1;
                    status.reason = Some(format!("Enrichment allowance unavailable: {error}"));
                    break;
                }
            };
            let start = Instant::now();
            let reserved = job.attempts.last().unwrap().reserved_ms;
            let mut kind = FailureKind::Transport;
            let result = (|| -> Result<Value> {
                if worker.is_none() {
                    worker = Some(Worker::start_bounded(
                        inference,
                        &["--model".into(), model.to_string_lossy().into_owned()],
                        comparison::left(start, reserved)?.min(std::time::Duration::from_millis(
                            policy::STARTUP_DEADLINE_MS,
                        )),
                    )?);
                }
                let worker = worker.as_mut().unwrap();
                kind = FailureKind::Provider;
                let prepared: Prepared = if let Some(value) = job.prepared.clone() {
                    serde_json::from_value(value)?
                } else {
                    let prepared = prepare(worker, &packet, &id, start, reserved, &contract)?;
                    jobs::save_prepared(store, &id, serde_json::to_value(&prepared)?)?;
                    prepared
                };
                validate_prepared(&packet, &prepared)?;
                kind = FailureKind::Transport;
                let raw = worker.request_bounded(
                    &request_for_version(&prepared.packet, &id, repair, &contract),
                    comparison::left(start, reserved)?,
                )?;
                jobs::record_response(store, &id, raw.clone())?;
                validate_raw(&id, &prepared, &raw, &mut kind, repair)
            })();
            if let Err(error) = &result {
                if error
                    .downcast_ref::<crate::worker::TransportFailure>()
                    .is_some()
                {
                    kind = FailureKind::Transport;
                }
                if error.to_string() == "No source span fits enrichment input limit" {
                    kind = FailureKind::Oversize;
                }
                if comparison::millis(start) >= reserved {
                    kind = FailureKind::Deadline;
                }
            }
            if matches!(kind, FailureKind::Transport | FailureKind::Deadline) {
                worker = None;
            }
            let retryable = matches!(
                kind,
                FailureKind::Transport | FailureKind::Schema | FailureKind::Reference
            );
            let settled = jobs::settle_classified(
                store,
                &id,
                comparison::millis(start),
                result.map_err(|e| format!("{e:#}")),
                retryable,
                Some(kind),
                &resolver,
            )?;
            if settled.status == JobStatus::Success {
                status.completed += 1;
            }
            if matches!(settled.status, JobStatus::Failed | JobStatus::Inapplicable) {
                status.failed += 1;
                status.reason = settled.failure.clone();
            }
            progress(Progress {
                stage: "dossier_enrichment".into(),
                completed: status.completed + status.reused + status.failed,
                total,
                reused: status.reused,
                failed: status.failed,
                elapsed_seconds: started.elapsed().as_secs_f64(),
            });
            if settled.status != JobStatus::Pending {
                break;
            }
        }
    }
    drop(worker);
    apply_saved(store, index)?;
    index.revision = index.analytical_revision()?;
    Ok(status)
}

#[cfg(test)]
mod precheck_tests {
    use super::text_worth_asking;

    #[test]
    fn names_and_labels_in_any_script_are_asked_about_and_plain_text_is_not() {
        for text in [
            "Alex Morgan's mother is Dana Morgan.",
            "SPRINGFIELD COMMUNITY HALL",
            "date of birth: 1990-01-01",
            "氏名：山田花子",
            "王小明",
            "Алексей Морган",
            "אלכס מורגן",
            "अलेक्स मॉर्गन",
        ] {
            assert!(text_worth_asking(text), "{text}");
        }
        for text in [
            "fun day out",
            "12/05 7pm",
            "#2 - 40%",
            "a",
            "",
            "алексей и дана",
        ] {
            assert!(!text_worth_asking(text), "{text}");
        }
    }
}
