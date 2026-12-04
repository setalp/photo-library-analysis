//! One vocabulary for routing and field-role validation. Labels admit a source;
//! they never establish ownership or make a model's quoted value true.
use serde::Serialize;
pub const VERSION: &str = "atlas-document-routing-2";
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
        anchors: &["address", "पता"],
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

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| {
            c.is_whitespace() || c.is_ascii_punctuation() || ['।', '：', 'ः', '–', '—'].contains(&c)
        })
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
pub fn matches(text: &str, anchors: &[&str]) -> bool {
    let text = words(text);
    anchors.iter().any(|a| {
        let prefix = a.ends_with('*');
        let anchor = words(a.trim_end_matches('*'));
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
            || split_label_value(text).is_some_and(|(label, _)| literal_kind(label) == Some(kind))
    })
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
}
pub fn reference_label(label: &str) -> bool {
    ["reference range", "normal range", "संदर्भ सीमा"].contains(&label.trim().to_lowercase().as_str())
}
pub fn subject_label(label: &str) -> bool {
    [
        "name",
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
}
#[derive(Serialize)]
pub struct Route {
    pub eligible: bool,
    pub reason: &'static str,
    pub domains: Vec<&'static str>,
}
pub fn route(text: &str) -> Route {
    let mut domains: Vec<_> = FIELDS
        .iter()
        .filter(|f| {
            matches(text, f.anchors)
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
