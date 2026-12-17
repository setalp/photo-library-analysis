use super::*;

pub fn literal_kind(label: &str) -> Option<&'static str> {
    let l = label.trim().to_lowercase();
    match l.trim_end_matches('.') {
        "licence no" | "license no" | "licence number" | "license number" | "dl no"
        | "driving licence no" | "employee id" | "id no" | "id number" => Some("identification"),
        "job title" | "position" | "company" | "office" => Some("employment"),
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
        _ => super::world_labels::kind_of(&l),
    }
}
pub fn document_facts(store: &Store, ocr: &BTreeMap<String, Value>) -> Result<Vec<Fact>> {
    let mut facts = extraction::records(store, ocr)?;
    for (source, record) in ocr {
        let rows = record["ocr"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let card = super::document_policy::identity_card(
            &rows
                .iter()
                .filter_map(|r| r["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        // Recover a printed holder across the whole source. A passport's
        // separate given and family names both participate in attribution.
        let mut names = BTreeMap::new();
        let mut given = Vec::new();
        let mut family = Vec::new();
        let mut regions = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let Some(line) = row["text"].as_str() else {
                continue;
            };
            let Some((label, value)) = document_policy::printed_holder(line) else {
                continue;
            };
            regions.push(format!("T{}", i + 1));
            match label.to_lowercase().as_str() {
                "given names" | "given name" | "first name" => given.push(value),
                "surname" | "last name" | "family name" => family.push(value),
                _ => {
                    names.insert(value, line);
                }
            }
        }
        let composed;
        let holder = match (names.len(), given.as_slice(), family.as_slice()) {
            (1, [], []) => names.into_iter().next(),
            (0, [first], [last]) => {
                composed = format!("{first} {last}");
                Some((composed.as_str(), composed.as_str()))
            }
            _ => None,
        };
        // Recheck cached and chunked answers against all holder lines.
        for fact in facts
            .iter_mut()
            .filter(|f| f.source == *source && !f.subject.is_empty())
        {
            if !regions.is_empty() {
                if holder.is_some_and(|(name, _)| name == fact.subject.trim()) {
                    fact.subject_regions = regions.clone();
                } else {
                    fact.subject.clear();
                    fact.subject_quote.clear();
                }
            } else if !fact.subject_quote.trim().is_empty() {
                fact.subject_regions = rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, row)| {
                        row["text"]
                            .as_str()
                            .filter(|line| line.contains(fact.subject_quote.trim()))
                            .map(|_| format!("T{}", i + 1))
                    })
                    .collect();
            }
        }
        let (subject, subject_quote) = holder.unwrap_or_default();
        for (i, row) in rows.iter().enumerate() {
            let Some(quote) = row["text"].as_str() else {
                continue;
            };
            let Some((label, value)) = document_policy::split_label_value(quote) else {
                continue;
            };
            let Some(kind) = literal_kind(label) else {
                continue;
            };
            if value.trim().is_empty() || value.chars().count() > 500 {
                continue;
            }
            // The validator's rule for model facts, here too: off an identity
            // card a document or tax number is not the person's ID.
            if kind == "identification"
                && !card
                && super::world_labels::off_card_number_label(label)
            {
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
                subject_regions: if holder.is_some() {
                    regions.clone()
                } else {
                    vec![]
                },
                document_date: String::new(),
                confidence: row["confidence"].as_f64(),
                method: "literal printed label/value; OCR not image-verified".into(),
            });
        }
    }
    facts.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(facts)
}
