use super::*;

pub fn literal_kind(label: &str) -> Option<&'static str> {
    let l = label.trim().to_lowercase();
    match l.trim_end_matches('.') {
        "pan" | "pan no" | "pan number" | "passport no" | "passport number" | "aadhaar"
        | "aadhaar number" | "aadhar number" | "vid" | "enrollment no" => Some("identification"),
        "dob" | "date of birth" | "जन्म तारीख / dob" => Some("birth_date"),
        "address" | "residential address" | "permanent address" | "present address" => {
            Some("address")
        }
        "employer" | "employee" | "designation" | "occupation" => Some("employment"),
        "college" | "school" | "university" | "degree" | "course" => Some("education"),
        "father"
        | "father's name"
        | "mother"
        | "mother's name"
        | "parent"
        | "spouse"
        | "spouse's name"
        | "partner"
        | "husband"
        | "wife"
        | "sibling"
        | "brother"
        | "sister"
        | "पिता का नाम"
        | "माता का नाम" => Some("relationship"),
        "diagnosis" | "diagnoses" | "clinical diagnosis" => Some("diagnosis"),
        "prescription" | "medication" | "medicine" => Some("prescription"),
        _ => None,
    }
}
pub fn document_facts(store: &Store, ocr: &BTreeMap<String, Value>) -> Result<Vec<Fact>> {
    let mut facts = extraction::records(store, ocr)?;
    for (source, record) in ocr {
        let rows = record["ocr"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let named: Vec<_> = rows
            .iter()
            .filter_map(|r| {
                let q = r["text"].as_str()?;
                let (label, value) = q.split_once([':', '：'])?;
                [
                    "name",
                    "patient name",
                    "patient",
                    "employee name",
                    "student name",
                ]
                .contains(&label.trim().to_lowercase().as_str())
                .then_some((value.trim(), q))
            })
            .collect();
        let (subject, subject_quote) = if named.len() == 1 { named[0] } else { ("", "") };
        for (i, row) in rows.iter().enumerate() {
            let Some(quote) = row["text"].as_str() else {
                continue;
            };
            let Some((label, value)) = quote.split_once([':', '：']) else {
                continue;
            };
            let Some(kind) = literal_kind(label) else {
                continue;
            };
            if value.trim().is_empty() || value.chars().count() > 500 {
                continue;
            }
            if facts
                .iter()
                .any(|f| f.source == *source && f.kind == kind && f.value == value.trim())
            {
                continue;
            }
            facts.push(Fact {
                relationship: None,
                id: id("fact", (source, i, kind, value)),
                source: source.clone(),
                regions: vec![format!("T{}", i + 1)],
                kind: kind.into(),
                label: label.trim().into(),
                value: value.trim().into(),
                quote: quote.into(),
                subject: subject.into(),
                subject_quote: subject_quote.into(),
                document_date: String::new(),
                confidence: row["confidence"].as_f64(),
                method: "literal printed label/value; OCR not image-verified".into(),
            });
        }
    }
    facts.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(facts)
}
