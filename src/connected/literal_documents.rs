//! Typed baseline for explicit printed labels. No inferred identity, attendance,
//! condition, medication use or venue role. Complex/ambiguous prose stays with Gemma.
use super::{document_policy as policy, extraction::Packet};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const METHOD: &str = "atlas-literal-document-fields-1; explicit printed label/value; unverified OCR; no library-owner link";
pub struct Proposals {
    pub facts: Vec<Value>,
    pub all_rows_accounted: bool,
}
pub fn propose(packet: &Packet) -> Proposals {
    let rows = packet.rows.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut covered = BTreeSet::new();
    let reliable = |row: &Value| {
        row["confidence"]
            .as_f64()
            .is_some_and(|c| (crate::prediction::policy::OCR_USABLE_CONFIDENCE..=1.).contains(&c))
    };
    let mut subjects = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let text = row["text"].as_str().unwrap_or("");
        if text.trim().is_empty() {
            covered.insert(i);
        }
        if reliable(row)
            && let Some((label, value)) = policy::split_label_value(text)
            && policy::subject_label(label)
            && !value.trim().is_empty()
            && !value.contains([':', '：', 'ः'])
        {
            subjects.insert((value.trim().to_owned(), text.to_owned()));
            covered.insert(i);
        }
    }
    // Several labelled people or an oversized/partitioned record cannot establish
    // which person owns each field. Leave subjects empty in that case.
    let subject = if subjects.len() == 1 {
        subjects.first().cloned()
    } else {
        None
    };
    let mut facts = vec![];
    for (i, row) in rows.iter().enumerate() {
        if covered.contains(&i) || !reliable(row) {
            continue;
        }
        let text = row["text"].as_str().unwrap_or("");
        let Some((label, value)) = policy::split_label_value(text) else {
            continue;
        };
        let Some(kind) = policy::literal_kind(label) else {
            continue;
        };
        if value.trim().is_empty() || value.contains([':', '：', 'ः']) {
            continue;
        }
        let mut quote = text.to_owned();
        let mut regions = vec![row["id"].clone()];
        if kind == "health_result" {
            // Only an explicitly adjacent reference-range row can be attached.
            // A distant range may belong to a different test or column.
            if let Some(next) = rows.get(i + 1)
                && reliable(next)
                && let Some((label, _)) =
                    policy::split_label_value(next["text"].as_str().unwrap_or(""))
                && policy::reference_label(label)
            {
                quote.push('\n');
                quote.push_str(next["text"].as_str().unwrap());
                regions.push(next["id"].clone());
                covered.insert(i + 1);
            }
            if !value.chars().any(char::is_numeric) {
                continue;
            }
        }
        let (name, name_quote) = subject.clone().unwrap_or_default();
        facts.push(json!({"kind":kind,"label":label.trim(),"value":if kind=="health_result"{quote.as_str()}else{value.trim()},"quote":quote,"regions":regions,"subject":name,"subject_quote":name_quote,"document_date":"","relationship":null}));
        covered.insert(i);
    }
    Proposals {
        all_rows_accounted: !facts.is_empty() && covered.len() == rows.len(),
        facts,
    }
}
