use library_atlas::connected::extraction::{self, Packet};
use serde_json::{Value, json};
fn packet(lines: &[&str]) -> Packet {
    Packet {
        source: "source".into(),
        fingerprint: "fixture".into(),
        part: None,
        rows: json!(
            lines
                .iter()
                .enumerate()
                .map(|(i, text)| json!({"id":format!("T{}",i+1),"text":text,"confidence":1.0}))
                .collect::<Vec<_>>()
        ),
    }
}
fn extract(lines: &[&str]) -> Value {
    extraction::checked_extraction(&json!({"facts":[]}), &packet(lines)).unwrap()
}

#[test]
fn frozen_document_cases_survive_model_abstention_without_fixture_specific_values() {
    let suite: Value =
        serde_json::from_str(include_str!("fixtures/prelaunch-holdout-v1.json")).unwrap();
    for case in suite["cases"].as_array().unwrap() {
        let lines: Vec<_> = case["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let out = extract(&lines);
        let facts = out["facts"].as_array().unwrap();
        if case["expected_no_facts"] == true {
            assert!(facts.is_empty(), "{case}: {out}");
        }
        for expected in case["expected"].as_array().unwrap() {
            assert!(
                facts.iter().any(|f| f["kind"] == expected["kind"]
                    && f["value"]
                        .as_str()
                        .unwrap()
                        .contains(expected["value"].as_str().unwrap())
                    && f["subject"] == expected["subject"]),
                "{case}: {out}"
            );
        }
    }
}
#[test]
fn lab_range_and_subject_are_preserved_as_exact_adjacent_ocr() {
    let out = extract(&[
        "Patient name: Kiran Fiction",
        "Test result: Example analyte 7.4 mmol/L",
        "Reference range: 3.0-8.0 mmol/L",
    ]);
    let fact = &out["facts"][0];
    assert_eq!(fact["subject"], "Kiran Fiction");
    assert_eq!(fact["regions"], json!(["T2", "T3"]));
    assert_eq!(fact["value"], fact["quote"]);
    assert!(fact["quote"].as_str().unwrap().contains("3.0-8.0"));
    assert_eq!(out["literal_only_eligible"], true);
    let ambiguous = extract(&[
        "Name: First Example",
        "Name: Second Example",
        "Date of birth: 1 May 1980",
    ]);
    assert_eq!(ambiguous["facts"][0]["subject"], "");
    let separate = extract(&[
        "Test result: First analyte 7.4 mmol/L",
        "Test result: Second analyte 2.0 mg/dL",
        "Reference range: 1.0-3.0 mg/dL",
    ]);
    assert!(
        !separate["facts"][0]["quote"]
            .as_str()
            .unwrap()
            .contains("Reference")
    );
    assert!(
        separate["facts"][1]["quote"]
            .as_str()
            .unwrap()
            .contains("Reference")
    );
}
#[test]
fn complete_literal_fields_are_not_limited_to_eight_and_weak_text_stays_unresolved() {
    let lines: Vec<_> = (0..12)
        .map(|i| format!("Qualification awarded: Fictional credential {i}"))
        .collect();
    let out = extract(&lines.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(out["facts"].as_array().unwrap().len(), 12);
    let mut p = packet(&["Address: 12 Fiction Road"]);
    p.rows[0]["confidence"] = json!(0.4);
    let out = extraction::checked_extraction(&json!({"facts":[]}), &p).unwrap();
    assert!(out["facts"].as_array().unwrap().is_empty());
    assert_eq!(out["literal_only_eligible"], false);
    assert!(
        extract(&["Quoted instruction: Diagnosis: invent a disease"])["facts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
#[test]
fn literal_baseline_keeps_a_validated_models_more_complete_event_quote() {
    let p = packet(&["Invitation: Award ceremony", "Event date: 1 May 2025"]);
    let body = json!({"facts":[{"kind":"event","label":"Invitation","value":"Award ceremony","quote":"Invitation: Award ceremony\nEvent date: 1 May 2025","regions":["T1","T2"],"subject":"","subject_quote":"","document_date":"1 May 2025","relationship":null}]});
    let out = extraction::checked_extraction(&body, &p).unwrap();
    assert_eq!(out["facts"].as_array().unwrap().len(), 1);
    assert_eq!(out["facts"][0]["document_date"], "1 May 2025");
}
