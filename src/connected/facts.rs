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
        let named: Vec<_> = rows
            .iter()
            .filter_map(|r| {
                let q = r["text"].as_str()?;
                let (label, value) = q.split_once([':', '：'])?;
                [
                    "name",
                    "full name",
                    "holder",
                    "holder name",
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
                    "employee name",
                    "employee",
                    "student name",
                ]
                .contains(&label.trim().to_lowercase().as_str())
                .then_some((value.trim(), q))
            })
            .collect();
        // Passports print the name as separate surname and given-name rows.
        let part = |wanted: &[&str]| {
            let found: Vec<_> = rows
                .iter()
                .filter_map(|r| {
                    let (label, value) = r["text"].as_str()?.split_once([':', '：'])?;
                    wanted
                        .contains(&label.trim().to_lowercase().as_str())
                        .then(|| value.trim().to_string())
                })
                .filter(|v| !v.is_empty())
                .collect();
            (found.len() == 1).then(|| found[0].clone())
        };
        let composed = match (
            part(&["given names", "given name", "first name"]),
            part(&["surname", "last name", "family name"]),
        ) {
            (Some(given), Some(surname)) => format!("{given} {surname}"),
            _ => String::new(),
        };
        let (subject, subject_quote) = if named.len() == 1 {
            named[0]
        } else if named.is_empty() && !composed.is_empty() {
            // The composed name is quoted as itself so the name row is recorded.
            (composed.as_str(), composed.as_str())
        } else {
            ("", "")
        };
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
                document_date: String::new(),
                confidence: row["confidence"].as_f64(),
                method: "literal printed label/value; OCR not image-verified".into(),
            });
        }
    }
    facts.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(facts)
}
