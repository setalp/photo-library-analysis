//! One vocabulary for routing and field-role validation. Labels admit a source;
//! they never establish ownership or make a model's quoted value true.
use serde::Serialize;
pub const VERSION: &str = "atlas-document-routing-6";
pub struct Field {
    pub kind: &'static str,
    pub domain: &'static str,
    pub anchors: &'static [&'static str],
    pub literal_labels: &'static [&'static str],
}
pub const FIELDS: &[Field] = &[
    Field {
        kind: "identification",
        literal_labels: &[
            "passport number",
            "passport no",
            "aadhaar number",
            "aadhaar no",
            "aadhar number",
            "permanent account number",
            "pan number",
            "vid",
            "आधार संख्या",
            "पासपोर्ट संख्या",
            "पैन नंबर",
        ],
        domain: "identity",
        anchors: &[
            "permanent account",
            "passport",
            "aadhaar",
            "aadhar",
            "pan",
            "vid",
            "enrollment no",
            "आधार",
            "पासपोर्ट",
            "पैन",
        ],
    },
    Field {
        kind: "birth_date",
        literal_labels: &[
            "date of birth",
            "birth date",
            "dob",
            "जन्म तिथि",
            "जन्म तारीख",
            "जन्मतिथि",
        ],
        domain: "identity",
        anchors: &["birth", "dob", "जन्म", "जन्मतिथि"],
    },
    Field {
        kind: "address",
        literal_labels: &[
            "address",
            "mailing address",
            "residential address",
            "permanent address",
            "current address",
            "पता",
            "स्थायी पता",
        ],
        domain: "identity",
        anchors: &["address", "पता", "property located at", "premises at"],
    },
    Field {
        kind: "employment",
        literal_labels: &[
            "employment status",
            "occupation",
            "designation",
            "job title",
            "employer",
            "employee status",
            "पदनाम",
            "व्यवसाय",
            "नियोक्ता",
        ],
        domain: "work_education",
        anchors: &[
            "employee",
            "employer",
            "designation",
            "employed",
            "employment",
            "occupation",
            "कर्मचारी",
            "नियोक्ता",
            "पदनाम",
            "नियुक्ति",
            "व्यवसाय",
        ],
    },
    Field {
        kind: "education",
        literal_labels: &[
            "degree",
            "qualification",
            "qualification awarded",
            "diploma",
            "diploma awarded",
            "certificate awarded",
            "credential",
            "उपाधि",
            "योग्यता",
            "डिग्री",
        ],
        domain: "work_education",
        anchors: &[
            "degree",
            "qualification",
            "student",
            "enrolled",
            "enrolment",
            "enrollment",
            "graduat*",
            "certificate",
            "diploma",
            "university",
            "डिग्री",
            "उपाधि",
            "योग्यता",
            "छात्र",
            "विद्यार्थी",
            "प्रमाणपत्र",
            "डिप्लोमा",
            "विश्वविद्यालय",
        ],
    },
    Field {
        kind: "diagnosis",
        literal_labels: &[
            "diagnosis",
            "diagnoses",
            "clinical diagnosis",
            "निदान",
            "रोग निदान",
        ],
        domain: "health",
        anchors: &["diagnos*", "निदान", "रोग निदान"],
    },
    Field {
        kind: "health_result",
        literal_labels: &[
            "test result",
            "lab result",
            "laboratory result",
            "जाँच परिणाम",
            "जांच परिणाम",
        ],
        domain: "health",
        anchors: &[
            "patient",
            "laboratory",
            "pathology",
            "reference range",
            "test result",
            "mg/dl",
            "mmol/l",
            "hemoglobin",
            "haemoglobin",
            "रोगी",
            "मरीज",
            "प्रयोगशाला",
            "जांच परिणाम",
            "जाँच परिणाम",
            "हीमोग्लोबिन",
            "संदर्भ सीमा",
        ],
    },
    Field {
        kind: "prescription",
        literal_labels: &["prescription", "medication", "medicine", "दवा", "औषधि"],
        domain: "health",
        anchors: &[
            "prescription",
            "medication",
            "medicine",
            "rx",
            "दवा",
            "औषधि",
            "पर्चा",
        ],
    },
    Field {
        kind: "event",
        literal_labels: &[
            "invitation",
            "event",
            "ceremony",
            "event name",
            "निमंत्रण",
            "समारोह",
        ],
        domain: "event",
        anchors: &[
            "wedding",
            "marriage",
            "invitation",
            "birthday",
            "graduation",
            "ceremony",
            "विवाह",
            "शादी",
            "निमंत्रण",
            "जन्मदिन",
            "समारोह",
        ],
    },
    Field {
        kind: "relationship",
        literal_labels: &[],
        domain: "family",
        anchors: &[
            "father",
            "mother",
            "parent",
            "spouse",
            "husband",
            "wife",
            "partner",
            "sibling",
            "brother",
            "sister",
            "daughter",
            "son",
            "uncle",
            "aunt",
            "cousin",
            "s/o",
            "d/o",
            "w/o",
            "पिता",
            "माता",
            "पति",
            "पत्नी",
            "भाई",
            "बहन",
            "पुत्र",
            "पुत्री",
        ],
    },
];

/// Lowercase with Latin diacritics removed, so "RÉPUBLIQUE" and an OCR read
/// "REPUBLIQUE" compare equal. Other scripts are only lowercased.
pub fn fold(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
            'ţ' | 'ť' | 'ț' | 'ŧ' => 't',
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ý' | 'ÿ' | 'ŷ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c => c,
        })
        .collect()
}
fn words(text: &str) -> Vec<String> {
    fold(text)
        .split(|c: char| {
            c.is_whitespace()
                || c.is_ascii_punctuation()
                || ['।', '：', 'ः', '–', '—', '’', '·', '、', '，'].contains(&c)
        })
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
/// Whether a word is in a script written without spaces (Chinese, Japanese,
/// Korean Hangul counts too: cards print labels and values run together).
fn compact_script(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF)
}
/// Whole-word match of any anchor. A trailing `*` matches a word prefix; an
/// anchor in a script written without spaces matches anywhere in a run.
pub fn matches(text: &str, anchors: &[&str]) -> bool {
    let folded = fold(text);
    let text = words(text);
    anchors.iter().any(|a| {
        let prefix = a.ends_with('*');
        let bare = a.trim_end_matches('*');
        if prefix && bare.chars().any(compact_script) {
            return folded.contains(&fold(bare));
        }
        let anchor = words(bare);
        !anchor.is_empty()
            && text.windows(anchor.len()).any(|w| {
                w.iter().zip(&anchor).enumerate().all(|(i, (x, y))| {
                    if prefix && i + 1 == anchor.len() {
                        x.starts_with(y)
                    } else {
                        x == y
                    }
                })
            })
    })
}
pub fn supports(kind: &str, text: &str) -> bool {
    FIELDS.iter().find(|f| f.kind == kind).is_some_and(|f| {
        // An institution by itself routes for inspection but is not a credential.
        let anchors: Vec<_> = f
            .anchors
            .iter()
            .copied()
            .filter(|a| !matches!(*a, "university" | "विश्वविद्यालय"))
            .collect();
        matches(text, &anchors)
            || matches(text, &world_anchors(kind))
            || split_label_value(text).is_some_and(|(label, _)| literal_kind(label) == Some(kind))
    })
}
/// World labels distinctive enough to count anywhere in a text: several
/// words, a space-less script, or a long word. Short ones ("RG", "NIK") count
/// only as the label of a "label: value" line. Single words for results,
/// prescriptions and jobs are everyday words too ("resultado", "receita" is
/// also a recipe, "position"), so those count only in label position.
fn world_anchors(kind: &str) -> Vec<&'static str> {
    let label_position_only = matches!(kind, "health_result" | "prescription" | "employment");
    super::world_labels::labels(kind)
        .iter()
        .copied()
        .filter(|l| !matches!(*l, "abschluss" | "diploma"))
        .filter(|l| {
            l.contains(' ') || l.ends_with('*') || (!label_position_only && l.chars().count() >= 7)
        })
        .collect()
}
/// Vision sometimes reads a printed colon as a Devanagari visarga. This
/// recognizes the label boundary only; values/quotes still use the literal OCR.
pub fn split_label_value(text: &str) -> Option<(&str, &str)> {
    text.split_once([':', '：', 'ः'])
}
pub fn literal_kind(label: &str) -> Option<&'static str> {
    let normalized = label.trim().to_lowercase();
    FIELDS
        .iter()
        .find(|f| f.literal_labels.contains(&normalized.as_str()))
        .map(|f| f.kind)
        .or_else(|| super::world_labels::kind_of(&normalized))
}
pub fn reference_label(label: &str) -> bool {
    ["reference range", "normal range", "संदर्भ सीमा"].contains(&label.trim().to_lowercase().as_str())
}
/// At most this many non-empty rows and characters: a card is short, even
/// photographed front and back with its fine print. Long returns, bookings
/// and letters are not.
const CARD_MAX_ROWS: usize = 64;
const CARD_MAX_CHARS: usize = 2000;
/// Titles that other documents also mention in passing ("passport required",
/// "attach an ID card") count only in a card's first rows. Text readers do
/// not always return rows top to bottom, so specific titles count anywhere.
const CARD_HEADER_ROWS: usize = 8;
const GENERIC_TITLES: &[&str] = &[
    "passport",
    "pasaporte",
    "passaporte",
    "passeport",
    "reisepass",
    "id card",
    "identity card",
    "national id",
];

/// A printed identity card from any country: national ID, passport, driving
/// licence, residence permit, voter or tax card. These often print the
/// holder's name, birth date and number without labels. A card is short,
/// carries its title in its header rows, and is not a return, booking,
/// invoice or certificate that merely mentions a card.
pub fn identity_card(text: &str) -> bool {
    use super::world_labels as w;
    let rows: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if rows.is_empty()
        || rows.len() > CARD_MAX_ROWS
        || text.chars().count() > CARD_MAX_CHARS
        || matches(text, w::NOT_CARD)
    {
        return false;
    }
    let header = rows[..rows.len().min(CARD_HEADER_ROWS)].join("\n");
    let specific: Vec<&str> = w::CARD_TITLES
        .iter()
        .copied()
        .filter(|t| !GENERIC_TITLES.contains(t))
        .collect();
    matches(text, &specific)
        || matches(&header, GENERIC_TITLES)
        // A bare state header ("Government of …", "Republic of …") is also on
        // certificates and letters: count it only with a card's own layout, a
        // birth date label and a sex or gender line.
        || (matches(&header, w::STATE_HEADERS)
            && matches(text, &w::birth_labels().collect::<Vec<_>>())
            && matches(text, w::SEX_LABELS))
}

/// A row that names a birth date, in any language.
pub fn birth_label(text: &str) -> bool {
    matches(
        text,
        &super::world_labels::birth_labels().collect::<Vec<_>>(),
    )
}

/// Whether the printed date on row `i` of a card is its holder's unlabelled
/// birth date: the card's first printed date, and either the card prints no
/// other kind of date (issue, expiry, filing) or the row follows a birth
/// label.
pub fn unlabelled_birth_date(rows: &[&str], i: usize) -> bool {
    let printed = super::extraction::printed_date;
    rows.iter().position(|r| printed(r.trim())) == Some(i)
        && (!matches(&rows.join("\n"), super::world_labels::OTHER_DATE_LABELS)
            || i.checked_sub(1)
                .and_then(|j| rows.get(j))
                .is_some_and(|prev| birth_label(prev)))
}

/// Multi-word country and region names from the bundled gazetteer, folded.
/// A card's "NEW ZEALAND"-style state header is not a holder's name.
fn place_names() -> &'static std::collections::HashSet<String> {
    static NAMES: std::sync::OnceLock<std::collections::HashSet<String>> =
        std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        crate::localities::region_and_country_names()
            .map(|name| words(name).join(" "))
            .filter(|name| name.contains(' '))
            .collect()
    })
}

/// A line that is only a person's name: two to four alphabetic words, or one
/// run in a script written without spaces, and no header, document or place
/// word.
fn name_line(text: &str) -> bool {
    use super::world_labels as w;
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty()
        || matches(text, &w::document_markers().collect::<Vec<_>>())
        || matches(text, w::STATE_HEADERS)
        || w::COMPACT_HEADERS.iter().any(|h| text.contains(h))
        || place_names().contains(&self::words(text).join(" "))
    {
        return false;
    }
    let header = |w: &str| {
        let w = fold(w);
        super::world_labels::HEADER_WORDS
            .iter()
            .any(|h| fold(h) == w)
    };
    // Combining marks (a joined letter's virama, vowel signs) are part of
    // names in Indic and other scripts.
    let letters = |w: &str| {
        w.chars()
            .all(|c| c.is_alphabetic() || combining_mark(c) || matches!(c, '-' | '\'' | '’'))
            && w.chars().any(char::is_alphabetic)
    };
    // Chinese, Japanese and Korean names are usually written without spaces.
    let compact = |w: &str| (2..=5).contains(&w.chars().count()) && w.chars().all(compact_script);
    // Many cards print initials ("A. MORGAN", "K S RIVER"): they count
    // beside at least one full word. A single word does not: it is as often a
    // country or state code, a place or a lone surname as a whole name.
    let initial = |w: &str| w.chars().count() == 1 && w.chars().all(char::is_alphabetic);
    match words.as_slice() {
        [one] => compact(one),
        _ => {
            (2..=4).contains(&words.len())
                && words.iter().all(|w| {
                    let w = w.trim_end_matches('.');
                    (initial(w) || (w.chars().count() >= 2 && letters(w))) && !header(w)
                })
                && words
                    .iter()
                    .any(|w| w.trim_end_matches('.').chars().count() >= 2)
        }
    }
}

/// The name after a leading name label printed on the same line without a
/// colon ("Name ALEX MORGAN", "姓名 张三", "氏名山田太郎").
fn strip_name_label(row: &str) -> &str {
    let mut labels: Vec<&str> = super::world_labels::holder_name_labels().collect();
    labels.sort_by_key(|l| std::cmp::Reverse(l.chars().count()));
    for label in labels {
        let n = label.chars().count();
        let Some((end, next)) = row
            .char_indices()
            .nth(n)
            .map(|(i, c)| (i, Some(c)))
            .or_else(|| (row.chars().count() == n).then_some((row.len(), None)))
        else {
            continue;
        };
        if fold(&row[..end]) != fold(label) {
            continue;
        }
        let joined = label.chars().all(compact_script);
        if next.is_none_or(|c| c.is_whitespace() || matches!(c, ':' | '：' | '/' | '.')) || joined
        {
            return row[end..].trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, ':' | '：' | '/' | '.')
            });
        }
    }
    row
}

/// A combining mark (a virama, a vowel sign, an accent written apart):
/// continues an identifier without being a letter or a digit.
fn combining_mark(c: char) -> bool {
    !c.is_alphanumeric() && c != '_' && unicode_ident::is_xid_continue(c)
}

/// Whether a name is in Latin script, which the owner's review labels are
/// most often typed in.
fn latin(text: &str) -> bool {
    text.chars()
        .filter(|c| c.is_alphabetic())
        .all(|c| c.is_ascii() || ('\u{00C0}'..='\u{024F}').contains(&c))
}

/// The holder printed on an identity card: its first name-only line that is
/// not introduced as a parent's, spouse's or guardian's name.
pub fn card_holder<'a>(rows: &[&'a str]) -> Option<&'a str> {
    card_holder_line(rows).map(|(holder, _)| holder)
}

/// The card holder and the row it is printed on, which may start with a
/// name label.
pub fn card_holder_line<'a>(rows: &[&'a str]) -> Option<(&'a str, &'a str)> {
    // Many cards print the name in a local script and again in Latin
    // letters: take the Latin line when there is one, else the first.
    holder_line(rows, true).or_else(|| holder_line(rows, false))
}

fn holder_line<'a>(rows: &[&'a str], latin_only: bool) -> Option<(&'a str, &'a str)> {
    let (i, found) = rows.iter().enumerate().find_map(|(i, row)| {
        let relative = i
            .checked_sub(1)
            .and_then(|j| rows.get(j))
            .is_some_and(|prev| matches(prev, super::world_labels::RELATIVE_MARKERS))
            || matches(row, super::world_labels::RELATIVE_MARKERS);
        let row = row.trim();
        let name = strip_name_label(row).trim();
        (!name.is_empty() && name_line(name) && !relative && (!latin_only || latin(name)))
            .then_some((i, (name, row)))
    })?;
    // The line right above looks like a name this reader could not accept (a
    // one-word name, a misread one): it is likely the holder's, and the line
    // found is the next person's (often a parent's). No holder beats a wrong one.
    // A line above in another script is the same name written twice (a
    // local script, then Latin letters), not another person's.
    let above = i
        .checked_sub(1)
        .and_then(|j| rows.get(j))
        .map(|r| r.trim())
        .filter(|prev| latin(prev) == latin(found.0));
    if above.is_some_and(|prev| {
        let name = strip_name_label(prev).trim();
        !name.is_empty() && !name_line(name) && name_like(name)
    }) {
        return None;
    }
    Some(found)
}

/// Mostly letters, one to four words, no label colon, header or document
/// words: what a holder's name looks like, even one `name_line` rejects.
fn name_like(text: &str) -> bool {
    use super::world_labels as w;
    let words: Vec<&str> = text.split_whitespace().collect();
    let shown: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let letters = shown.iter().filter(|c| c.is_alphabetic()).count();
    (1..=4).contains(&words.len())
        && shown.len() >= 3
        && letters * 10 >= shown.len() * 7
        && !text.contains([':', '：', '/'])
        && !matches(text, &w::document_markers().collect::<Vec<_>>())
        && !matches(text, w::STATE_HEADERS)
        && !matches(text, w::SEX_LABELS)
        && !birth_label(text)
        && !place_names().contains(&self::words(text).join(" "))
        && !words.iter().any(|word| {
            let word = fold(word);
            w::HEADER_WORDS.iter().any(|h| fold(h) == word)
        })
}

/// The payer in "Received ... from Alex Morgan towards ...": the person a
/// receipt is about.
pub fn receipt_payer(text: &str) -> Option<&str> {
    find_ascii(text, "received")?;
    let start = find_ascii(text, " from ")? + " from ".len();
    let rest = &text[start..];
    let end = [" towards", " for ", ",", " on account", " against"]
        .iter()
        .filter_map(|stop| find_ascii(rest, stop))
        .min()
        .unwrap_or(rest.len());
    let mut name = rest[..end].trim().trim_end_matches('.');
    for title in [
        "Mr. ", "Mrs. ", "Ms. ", "Mx. ", "Dr. ", "Mr ", "Mrs ", "Ms ", "Mx ", "Dr ", "Herr ",
        "Frau ", "Sr. ", "Sra. ", "Mme ", "M. ", "Shri ", "Smt. ", "Smt ",
    ] {
        name = name.strip_prefix(title).unwrap_or(name);
    }
    name_line(name).then_some(name)
}

/// Byte offset of an ASCII `needle` in `text`, ignoring ASCII case. Unlike
/// searching a lowercased copy, the offset is always valid in `text`:
/// lowercasing can change a non-ASCII letter's length ('İ').
pub fn find_ascii(text: &str, needle: &str) -> Option<usize> {
    text.as_bytes()
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

/// A subject named by the document's layout rather than a printed label:
/// an identity card's holder, for any of the card's facts, or a receipt's
/// payer, only for the rented address the receipt is about. A clinic or
/// shop receipt's payer is not the subject of its diagnosis or contents.
pub fn unlabelled_subject(rows: &[&str], subject: &str, subject_quote: &str, kind: &str) -> bool {
    let subject = subject.trim();
    let quote = subject_quote.trim();
    (identity_card(&rows.join("\n"))
        && card_holder_line(rows)
            .is_some_and(|(holder, row)| holder == subject && (quote == holder || quote == row)))
        || (kind == "address" && receipt_payer(subject_quote) == Some(subject))
}
/// A printed holder must have a single, nonempty value. Use the same label
/// vocabulary for model validation, literal recovery and source enrichment.
pub(crate) fn printed_holder(line: &str) -> Option<(&str, &str)> {
    let (label, value) = split_label_value(line).or_else(|| line.split_once(" - "))?;
    let value = value.trim();
    (subject_label(label) && !value.is_empty() && split_label_value(value).is_none())
        .then_some((label.trim(), value))
}

pub fn subject_label(label: &str) -> bool {
    [
        "name",
        "given name",
        "first name",
        "last name",
        "family name",
        "card holder",
        "account holder",
        "passenger",
        "passenger name",
        "applicant",
        "applicant name",
        "candidate name",
        "insured",
        "patient name",
        "patient",
        "student name",
        "student",
        "employee name",
        "employee",
        "नाम",
        "रोगी का नाम",
        "मरीज का नाम",
        "छात्र का नाम",
        "विद्यार्थी का नाम",
        "कर्मचारी का नाम",
    ]
    .contains(&label.trim().to_lowercase().as_str())
        || super::world_labels::NAME_LABELS
            .contains(&label.trim().trim_end_matches('.').to_lowercase().as_str())
}
#[derive(Serialize)]
pub struct Route {
    pub eligible: bool,
    pub reason: &'static str,
    pub domains: Vec<&'static str>,
}
/// A phone status-bar clock ("9:48", "12:58", "7:02 pm") on one of the first
/// two OCR lines marks a screenshot.
fn status_bar_clock(text: &str) -> bool {
    text.lines().take(2).any(|line| {
        let line = line.trim().to_lowercase();
        let line = line
            .strip_suffix("am")
            .or_else(|| line.strip_suffix("pm"))
            .unwrap_or(&line)
            .trim_end();
        line.split_once(':').is_some_and(|(h, m)| {
            (1..=2).contains(&h.len())
                && m.len() == 2
                && h.chars().chain(m.chars()).all(|c| c.is_ascii_digit())
        })
    })
}

/// A screenshot with no literal field label ("Date of birth:", "Address:")
/// is an app screen or a post that merely mentions a family or event word.
fn bare_screenshot(text: &str) -> bool {
    status_bar_clock(text)
        && !text
            .lines()
            .filter_map(split_label_value)
            .any(|(label, _)| literal_kind(label).is_some())
}

pub fn route(text: &str) -> Route {
    if bare_screenshot(text) {
        return Route {
            eligible: false,
            reason: "screenshot_without_fields",
            domains: vec![],
        };
    }
    let mut domains: Vec<_> = FIELDS
        .iter()
        .filter(|f| {
            matches(text, f.anchors)
                || matches(text, &world_anchors(f.kind))
                || text
                    .lines()
                    .filter_map(split_label_value)
                    .any(|(label, _)| literal_kind(label) == Some(f.kind))
        })
        .map(|f| f.domain)
        .collect();
    domains.sort();
    domains.dedup();
    let fields: Vec<_> = text
        .lines()
        .filter_map(|l| split_label_value(l))
        .filter(|(k, v)| !k.trim().is_empty() && k.len() <= 100 && !v.trim().is_empty())
        .collect();
    // Bounded structural fallback for unfamiliar forms, not every piece of OCR.
    let structured = fields.len() >= 3
        && fields
            .iter()
            .filter(|(_, v)| v.chars().any(char::is_alphabetic))
            .count()
            >= 2
        && (fields.iter().any(|(k, _)| subject_label(k))
            || matches(text, &["record", "report", "विवरण"]));
    let reason = if text.trim().is_empty() {
        "empty_text"
    } else if !domains.is_empty() {
        "explicit_field_labels"
    } else if structured {
        "document_structure"
    } else {
        "no_supported_field_or_document_structure"
    };
    Route {
        eligible: !domains.is_empty() || structured,
        reason,
        domains,
    }
}

/// Characters that end a printed label ("Name:", "नाम:", "氏名："). The
/// Devanagari visarga is included because OCR reads colons as one.
const LABEL_MARKS: &[char] = &[':', '：', 'ः', '﹕'];

/// Digits in the longest number-like run: digit groups joined by at most one
/// separator (".", "/", "-", space) each, so "1990-02-01", "4000 1234" and
/// "४०० ६१४" count whole. Any script's decimal digits count.
fn longest_number_run(text: &str) -> usize {
    let (mut best, mut current, mut separated) = (0, 0, false);
    for c in text.chars() {
        if c.is_numeric() {
            current += 1;
            separated = false;
        } else if current > 0 && !separated && matches!(c, '.' | '/' | '-' | ' ') {
            separated = true;
        } else {
            best = best.max(current);
            current = 0;
            separated = false;
        }
    }
    best.max(current)
}

/// These rows already passed document routing. OCR can lose the punctuation
/// separating a printed label from a value, or split them across lines.
/// Widen model eligibility without changing the fact validator.
pub fn model_may_find_facts(rows: &[&str]) -> bool {
    let text = rows.join(" ");
    rows.iter().any(|row| row.contains(LABEL_MARKS))
        || rows.iter().any(|row| longest_number_run(row) >= 4)
        || longest_number_run(&text) >= 4
        || rows
            .iter()
            .any(|row| literal_kind(row).is_some() || subject_label(row))
        || FIELDS.iter().any(|field| supports(field.kind, &text))
}

/// Re-photographed copies of one document are only merged when captured
/// within this window of each other.
pub const DUPLICATE_WINDOW_SECONDS: i64 = 24 * 60 * 60;

/// Comparison tokens: folded words, with each character of a script written
/// without spaces as its own token (so one changed character there is a whole
/// changed token, never "OCR noise").
fn duplicate_tokens(text: &str) -> Vec<String> {
    let mut tokens = vec![];
    for word in words(text) {
        if word.chars().any(compact_script) {
            tokens.extend(word.chars().map(String::from));
        } else {
            tokens.push(word);
        }
    }
    tokens
}

/// At most one inserted, removed or replaced character.
fn one_edit_apart(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (short, long) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    if long.len() - short.len() > 1 {
        return false;
    }
    if short.len() == long.len() {
        return short
            .iter()
            .zip(long.iter())
            .filter(|(x, y)| x != y)
            .count()
            <= 1;
    }
    let prefix = short
        .iter()
        .zip(long.iter())
        .take_while(|(x, y)| x == y)
        .count();
    short[prefix..] == long[prefix + 1..]
}

/// Whether `copy` reads as the same document as `representative` (which has
/// at least as many tokens). Conservative on purpose:
/// - sizes within 15%;
/// - every token containing a digit matches exactly (numbers, dates, IDs);
/// - every other token of the copy matches exactly or, for words of five or
///   more characters, within one character (OCR noise), at most 5% of them;
///   a different name is a different word, so it never matches;
/// - the representative may hold at most 15% extra tokens (a wider crop),
///   which then are kept, since the representative is what gets extracted.
fn near_identical(copy: &[String], representative: &[String]) -> bool {
    use std::collections::BTreeMap;
    if copy.is_empty() || copy.len() * 100 < representative.len() * 85 {
        return false;
    }
    let mut remaining = BTreeMap::<&str, usize>::new();
    for token in representative {
        *remaining.entry(token).or_default() += 1;
    }
    let mut unmatched = vec![];
    for token in copy {
        match remaining.get_mut(token.as_str()) {
            Some(n) if *n > 0 => *n -= 1,
            _ => unmatched.push(token.as_str()),
        }
    }
    let mut noisy = 0;
    for token in unmatched {
        let noise_word = |t: &str| t.chars().count() >= 5 && !t.chars().any(char::is_numeric);
        if !noise_word(token) {
            return false;
        }
        let Some(partner) = remaining
            .iter_mut()
            .find(|(other, n)| **n > 0 && noise_word(other) && one_edit_apart(token, other))
        else {
            return false;
        };
        *partner.1 -= 1;
        noisy += 1;
    }
    let extra: usize = remaining.values().sum();
    noisy * 20 <= copy.len() && extra * 100 <= representative.len() * 15
}

/// One OCR'd document photo considered for extraction.
pub struct DocumentCopy<'a> {
    pub source: &'a str,
    pub text: &'a str,
    /// Capture time in seconds; without one a photo is never merged.
    pub captured: Option<i64>,
}

/// Groups re-photographed copies of the same document and returns each
/// dropped copy with the representative kept in its place. The fullest copy
/// (most tokens, then the smallest source ID) represents its group, so
/// extraction reads the most complete text, and its facts cite its own
/// source and regions. Copies must be captured close together and read
/// near-identically (see `near_identical`): a form filled in for another
/// person, or with another number or date, is never merged.
pub fn near_duplicates(copies: &[DocumentCopy]) -> std::collections::BTreeMap<String, String> {
    let mut ordered: Vec<_> = copies
        .iter()
        .filter_map(|c| c.captured.map(|t| (c, t, duplicate_tokens(c.text))))
        .collect();
    ordered.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then(a.0.source.cmp(b.0.source)));
    let mut representatives: Vec<(&str, i64, &[String])> = vec![];
    let mut dropped = std::collections::BTreeMap::new();
    for (copy, captured, tokens) in &ordered {
        let kept = representatives.iter().find(|(_, time, kept)| {
            (captured - time).abs() <= DUPLICATE_WINDOW_SECONDS && near_identical(tokens, kept)
        });
        match kept {
            Some((source, _, _)) => {
                dropped.insert(copy.source.to_owned(), (*source).to_owned());
            }
            None => representatives.push((copy.source, *captured, tokens)),
        }
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::{DocumentCopy, model_may_find_facts, near_duplicates};

    const CARD: &str = "SPRINGFIELD RESIDENT CARD\nName: Alex Morgan\nDate of birth: 04/07/1991\nCard number: SP 4821 9930\nAddress: 12 Evergreen Terrace, Springfield\nIssued by the Springfield municipal registration office";

    fn copy<'a>(source: &'a str, text: &'a str, captured: i64) -> DocumentCopy<'a> {
        DocumentCopy {
            source,
            text,
            captured: Some(captured),
        }
    }

    #[test]
    fn a_rephotographed_document_keeps_one_representative() {
        // A second photo minutes later: one OCR slip ("registratlon").
        let noisy = CARD.replace("registration", "registratlon");
        let dropped =
            near_duplicates(&[copy("photo-b", &noisy, 1_000), copy("photo-a", CARD, 1_120)]);
        assert_eq!(dropped.len(), 1);
        let (gone, kept) = dropped.iter().next().unwrap();
        assert_ne!(gone, kept);
        // A wider crop holds every word of the tighter one and represents it.
        let wider = format!("{CARD}\nKeep this card safe");
        let dropped = near_duplicates(&[copy("tight", CARD, 0), copy("wide", &wider, 60)]);
        assert_eq!(dropped.get("tight").map(String::as_str), Some("wide"));
    }

    #[test]
    fn documents_that_differ_in_names_numbers_dates_or_time_are_all_kept() {
        let other_name = CARD.replace("Alex Morgan", "Sam Morgan");
        let other_number = CARD.replace("4821", "4822");
        let other_date = CARD.replace("04/07/1991", "04/07/1992");
        for changed in [&other_name, &other_number, &other_date] {
            assert!(near_duplicates(&[copy("a", CARD, 0), copy("b", changed, 30)]).is_empty());
        }
        // The same text photographed again much later is not merged.
        assert!(near_duplicates(&[copy("a", CARD, 0), copy("b", CARD, 3 * 86_400)]).is_empty());
        // Without a capture time nothing is merged.
        let unknown = DocumentCopy {
            source: "b",
            text: CARD,
            captured: None,
        };
        assert!(near_duplicates(&[copy("a", CARD, 0), unknown]).is_empty());
        // One changed character in a space-less script is a different token.
        let card = "姓名李明\n出生1990年5月1日\n住址春田市常青路12号";
        let other = card.replace("李明", "李华");
        assert!(near_duplicates(&[copy("a", card, 0), copy("b", &other, 10)]).is_empty());
        assert_eq!(
            near_duplicates(&[copy("a", card, 0), copy("b", card, 10)]).len(),
            1
        );
        // A short text inside a much longer one is a different document.
        let note = "Name: Alex Morgan";
        assert!(near_duplicates(&[copy("a", CARD, 0), copy("b", note, 10)]).is_empty());
    }

    #[test]
    fn document_labels_can_survive_missing_punctuation_and_split_lines() {
        for rows in [
            vec!["Name: Alex Morgan"],
            vec!["Name", "Alex Morgan"],
            vec!["Date of birth", "July third"],
            vec!["Passport", "Alex Morgan"],
            vec!["पिता", "ः", "राम"],
            vec!["氏名：森"],
            vec!["SP 4821 9930"],
            vec!["Born 04/07/1991 in Springfield"],
            vec!["४०० ६१४"],
            // A number split across OCR rows still counts.
            vec!["SP 48", "21 99"],
        ] {
            assert!(model_may_find_facts(&rows), "{rows:?}");
        }
        for rows in [
            vec!["Handmade in small batches", "No added sugar"],
            vec!["Springfield Summit", "Founder, Example Co", "Hall 3"],
            vec!["यह पुस्तक पढ़ें", "अध्याय 2"],
            vec![],
        ] {
            assert!(!model_may_find_facts(&rows), "{rows:?}");
        }
    }
    #[test]
    fn a_two_word_country_or_region_line_is_never_a_holder() {
        // Every multi-word gazetteer name, as a card would print it.
        let names = super::place_names();
        assert!(!names.is_empty());
        for name in names.iter().filter(|n| n.split(' ').count() <= 4) {
            let header = name.to_uppercase();
            assert!(!super::name_line(&header), "{header}");
            // A place named like a parent ("... de la madre ...") also hides
            // the next line, which is the safe side.
            if super::matches(&header, super::super::world_labels::RELATIVE_MARKERS) {
                continue;
            }
            assert_eq!(
                super::card_holder(&[header.as_str(), "Alex Morgan"]),
                Some("Alex Morgan"),
                "{header}"
            );
        }
    }
}
