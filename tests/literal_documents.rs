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
fn exact_printed_labels_recover_missing_citations_but_never_mix_holders() {
    let mut body = json!({"facts":[{"kind":"identification","label":"Number","value":"X1234567",
        "quote":"Passport number: X1234567","regions":["T2"],"subject":"Alex Morgan",
        "subject_quote":"","document_date":"","relationship":null}]});
    let one = packet(&["Name: Alex Morgan", "Passport number: X1234567"]);
    let result = extraction::validate(&body, &one).unwrap();
    assert_eq!(result["facts"][0]["subject_quote"], "Name: Alex Morgan");
    assert_eq!(result["facts"][0]["label"], "Passport number");
    let two = packet(&[
        "Name: Alex Morgan",
        "Passport number: X1234567",
        "Name: Jamie Lee",
    ]);
    body["facts"][0]["subject_quote"] = json!("Name: Alex Morgan");
    let result = extraction::checked_extraction(&body, &two).unwrap();
    assert_eq!(result["facts"][0]["subject"], "");
    assert_eq!(result["rejected"][0]["field"], "subject");
    body["facts"][0]["quote"] = json!("Passport number: X1234568");
    assert!(
        extraction::validate(&body, &one).unwrap()["facts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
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

fn fact<'a>(out: &'a Value, kind: &str) -> Option<&'a Value> {
    out["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == kind)
}

#[test]
fn an_unlabelled_identity_card_yields_its_holder_number_and_birth_date() {
    // Fictional card printing holder, a second name, birth date and number
    // without labels, as many national cards do.
    let out = extract(&[
        "REPUBLIC OF EXAMPLIA",
        "IDENTITY CARD",
        "ALEX MORGAN",
        "SAM LEE MORGAN",
        "01/02/1990",
        "X1234567",
        "Signature",
    ]);
    let number = fact(&out, "identification").expect("card number");
    assert_eq!(number["value"], "X1234567");
    assert_eq!(number["subject"], "ALEX MORGAN");
    let born = fact(&out, "birth_date").expect("birth date");
    assert_eq!(born["value"], "01/02/1990");
    assert_eq!(born["subject"], "ALEX MORGAN");
}

#[test]
fn a_card_number_is_read_in_any_countrys_layout_and_only_once() {
    for number in [
        "X1234567",
        "1234 5678 9012",
        "AB-123-456",
        "L01X00T47",
        "123456789012",
    ] {
        let out = extract(&[
            "IDENTITY CARD",
            "Alex Morgan",
            "DOB : 01/02/1990",
            number,
            "9876 5432 1098 7654",
        ]);
        let numbers: Vec<_> = out["facts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["kind"] == "identification")
            .collect();
        assert_eq!(numbers.len(), 1, "{number}: {out}");
        assert_eq!(numbers[0]["value"], number);
    }
    // A time, a date, a word, a short code, a lowercase line and a phone
    // number with its country code are not card numbers.
    for text in [
        "9:41",
        "01/02/1990",
        "SPRINGFIELD",
        "A1234",
        "ref abc12345",
        "+99 555 012 3456",
    ] {
        let out = extract(&["IDENTITY CARD", "Alex Morgan", "DOB : 01/02/1990", text]);
        assert!(fact(&out, "identification").is_none(), "{text}: {out}");
    }
}

#[test]
fn an_identity_card_never_takes_a_parents_name_as_its_holder() {
    let out = extract(&[
        "Government of Examplia",
        "Name of Father",
        "SAM LEE MORGAN",
        "Alex Morgan",
        "DOB : 01/02/1990",
        "Female",
        "1234 5678 9012",
    ]);
    let number = fact(&out, "identification").expect("card number");
    assert_eq!(number["value"], "1234 5678 9012");
    assert_eq!(number["subject"], "Alex Morgan");
    assert_eq!(fact(&out, "birth_date").unwrap()["value"], "01/02/1990");
}

#[test]
fn a_rent_receipt_names_its_payer_and_the_rented_address() {
    let out = extract(&[
        "RENT RECEIPT March 2019",
        "Received the sum of 500.00 from Alex Morgan towards the rent of property located at Flat 4, 12 Main Road.",
        "Springfield - 100001 for the period from 01 Mar 2019 to 31 Mar 2019",
        "Landlord",
    ]);
    let address = fact(&out, "address").expect("address");
    assert_eq!(address["subject"], "Alex Morgan");
    assert!(
        address["value"]
            .as_str()
            .unwrap()
            .contains("Flat 4, 12 Main Road")
    );
    assert!(
        address["value"]
            .as_str()
            .unwrap()
            .contains("Springfield - 100001")
    );
}

#[test]
fn a_chat_screenshot_with_a_name_is_not_an_identity_card() {
    let out = extract(&["9:41", "Alex Morgan", "See you at 5", "ABCDE1234F"]);
    assert!(fact(&out, "identification").is_none(), "{out}");
}

#[test]
fn a_government_certificate_is_not_read_as_an_identity_card() {
    let out = extract(&[
        "Government of Examplia",
        "Certificate for Vaccination",
        "Beneficiary Details",
        "Alex Morgan",
        "Date of 1st Dose: 01/03/2021",
        "1234 5678 9012",
    ]);
    assert!(fact(&out, "birth_date").is_none());
    assert!(fact(&out, "identification").is_none());
}

#[test]
fn letters_whose_case_changes_length_do_not_break_a_receipt() {
    // 'İ' lowercases to three bytes; offsets must stay in the original text.
    let _ = extract(&[
        "İ received from Alex Morgan towards rent",
        "located at İstiklal Road",
    ]);
    assert_eq!(
        library_atlas::connected::document_policy::receipt_payer(
            "İİ Received with thanks from Mr. Alex Morgan towards rent"
        ),
        Some("Alex Morgan")
    );
}

#[test]
fn identity_cards_from_other_countries_are_recognised() {
    use library_atlas::connected::document_policy::identity_card;
    for text in [
        "republic of examplia identity card surname morgan given names alex",
        "kingdom of examplia date of birth 01 feb 1990 sex f",
        "driver's license class b dob 1990-02-01",
        "residence permit alex morgan",
    ] {
        assert!(identity_card(text), "{text}");
    }
    // A state header alone is a letter or certificate, not a card.
    assert!(!identity_card(
        "government of examplia certificate for vaccination date of 1st dose 01/03/2021"
    ));
}

#[test]
fn holders_are_read_in_any_script_and_never_from_a_state_header() {
    use library_atlas::connected::document_policy::card_holder;
    // Headers from several countries come before the holder's name.
    assert_eq!(
        card_holder(&[
            "UNITED STATES",
            "FEDERAL REPUBLIC",
            "José Müller-Ortiz",
            "1990-02-01"
        ]),
        Some("José Müller-Ortiz")
    );
    assert_eq!(
        card_holder(&["BUNDESREPUBLIK DEUTSCHLAND", "Seán O'Brien"]),
        Some("Seán O'Brien")
    );
    // A name in a local script with its Latin form: the Latin line is taken.
    assert_eq!(
        card_holder(&["Алекс Морган", "Alex Morgan"]),
        Some("Alex Morgan")
    );
    // A name written only in Japanese, without spaces.
    assert_eq!(card_holder(&["山田太郎"]), Some("山田太郎"));
}

#[test]
fn labelled_documents_are_read_in_many_languages() {
    // Fictional people and values; each line a printed "label: value" field.
    let cases: [(&[&str], &str, &str, &str); 6] = [
        (
            &["Name: Alex Morgan", "Geburtsdatum: 01.02.1990"],
            "birth_date",
            "01.02.1990",
            "Alex Morgan",
        ),
        (
            &[
                "DOCUMENTO NACIONAL DE IDENTIDAD",
                "Nombre: Alex Morgan",
                "Número de documento: X1234567",
            ],
            "identification",
            "X1234567",
            "Alex Morgan",
        ),
        (
            &[
                "Nome: Alex Morgan",
                "Endereço: Rua Exemplo 12, Cidade Fictícia",
            ],
            "address",
            "Rua Exemplo 12",
            "Alex Morgan",
        ),
        (
            &["Nom: Alex Morgan", "Date de naissance: 01/02/1990"],
            "birth_date",
            "01/02/1990",
            "Alex Morgan",
        ),
        (
            &["氏名：森 アレックス", "生年月日：1990年2月1日"],
            "birth_date",
            "1990年2月1日",
            "森 アレックス",
        ),
        (
            &["الاسم: أليكس مورغان", "تاريخ الميلاد: 01/02/1990"],
            "birth_date",
            "01/02/1990",
            "أليكس مورغان",
        ),
    ];
    for (lines, kind, value, subject) in cases {
        let out = extract(lines);
        let found = fact(&out, kind).unwrap_or_else(|| panic!("{lines:?}: {out}"));
        assert!(
            found["value"].as_str().unwrap().contains(value),
            "{lines:?}: {out}"
        );
        assert_eq!(found["subject"], subject, "{lines:?}: {out}");
    }
}

#[test]
fn documents_in_other_languages_are_routed_for_reading() {
    use library_atlas::connected::document_policy::route;
    for text in [
        "REPÚBLICA FEDERATIVA DO BRASIL\nCARTEIRA DE IDENTIDADE\nData de nascimento 01/02/1990",
        "BUNDESREPUBLIK DEUTSCHLAND\nPERSONALAUSWEIS\nGeburtsdatum 01.02.1990",
        "運転免許証\n生年月日 平成2年2月1日",
        "Befund\nReferenzbereich 3.0-8.0 mmol/l",
    ] {
        assert!(route(text).eligible, "{text}");
    }
}

#[test]
fn a_tax_return_acknowledgement_is_not_an_identity_card() {
    // Fictional acknowledgement: card words, but a filing date and headings.
    let lines = [
        "INCOME TAX DEPARTMENT",
        "INCOME TAX RETURN ACKNOWLEDGEMENT",
        "Assessment Year",
        "2019-20",
        "Permanent Account Number",
        "ABCDE1234F",
        "ALEX MORGAN",
        "Date of filing",
        "31/07/2019",
    ];
    let out = extract(&lines);
    assert!(fact(&out, "birth_date").is_none(), "{out}");
    assert!(
        out["facts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["subject"] == ""),
        "{out}"
    );
    // A model's claim that the filing date is a birth date, or that a
    // heading is the holder, still needs label evidence.
    let body = json!({"facts":[
        {"kind":"birth_date","label":"Date of birth","value":"31/07/2019","quote":"31/07/2019","regions":["T9"],"subject":"","subject_quote":"","document_date":"","relationship":null},
        {"kind":"identification","label":"Permanent Account Number","value":"ABCDE1234F","quote":"ABCDE1234F","regions":["T6"],"subject":"ALEX MORGAN","subject_quote":"ALEX MORGAN","document_date":"","relationship":null}
    ]});
    let out = extraction::checked_extraction(&body, &packet(&lines)).unwrap();
    assert!(fact(&out, "birth_date").is_none(), "{out}");
    assert!(
        out["facts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["subject"] == ""),
        "{out}"
    );
}

#[test]
fn a_travel_itinerary_mentioning_a_passport_is_not_an_identity_card() {
    use library_atlas::connected::document_policy::identity_card;
    let lines = [
        "Passport required for international travel",
        "E-TICKET ITINERARY",
        "Booking reference X1234567",
        "Passenger",
        "ALEX MORGAN",
        "01/03/2019",
        "Springfield to Examplia City",
    ];
    assert!(!identity_card(&lines.join("\n")));
    let out = extract(&lines);
    assert!(fact(&out, "birth_date").is_none(), "{out}");
    assert!(
        out["facts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["subject"] == ""),
        "{out}"
    );
}

#[test]
fn a_card_with_an_issue_date_does_not_take_its_first_date_as_birth() {
    let out = extract(&[
        "INCOME TAX DEPARTMENT",
        "ALEX MORGAN",
        "Date of issue",
        "01/02/2015",
        "ABCDE1234F",
    ]);
    assert!(fact(&out, "birth_date").is_none(), "{out}");
    assert_eq!(
        fact(&out, "identification").unwrap()["subject"],
        "ALEX MORGAN"
    );
}

#[test]
fn identity_cards_in_other_languages_and_scripts_are_recognised() {
    use library_atlas::connected::document_policy::identity_card;
    for text in [
        "REINO DE EXAMPLIA\nDOCUMENTO NACIONAL DE IDENTIDAD\nMORGAN\nALEX",
        "RÉPUBLIQUE D'EXAMPLIA\nCARTE NATIONALE D'IDENTITÉ\nNom: MORGAN",
        "REPUBLIQUE D'EXAMPLIA\nCARTE NATIONALE D'IDENTITE",
        "EXAMPLIA\nPERSONALAUSWEIS\nMORGAN",
        "بطاقة الهوية\nأليكس مورغان",
        "居民身份证\n姓名 张三",
        "運転免許証\n山田太郎",
        "身分証明書\n山田太郎",
        "운전면허증\n홍길동",
        "ESTADO DE EXAMPLIA\nREPÚBLICA DE EXAMPLIA\nFecha de nacimiento 01/02/1990\nSexo F",
        "РЕСПУБЛИКА ЭКЗАМПЛИЯ\nДата рождения 01.02.1990\nПол Ж",
        "جمهورية إكزامبليا\nتاريخ الميلاد 01/02/1990\nالجنس أنثى",
    ] {
        assert!(identity_card(text), "{text}");
    }
}

#[test]
fn holders_are_never_read_from_country_language_or_label_headers() {
    use library_atlas::connected::document_policy::card_holder;
    for header in [
        "ESTADOS UNIDOS EXAMPLIANOS",
        "PERMIS DE CONDUIRE",
        "REPUBLIQUE EXAMPLIENNE",
        "المملكة الإكزامبلية",
        "居民身份证",
        "日本国",
        "FEDERAL REPUBLIC",
    ] {
        assert_eq!(
            card_holder(&[header, "Alex Morgan"]),
            Some("Alex Morgan"),
            "{header}"
        );
    }
    // A leading name label is not part of the holder's name.
    assert_eq!(card_holder(&["居民身份证", "姓名 张三"]), Some("张三"));
    assert_eq!(card_holder(&["Nombre ALEX MORGAN"]), Some("ALEX MORGAN"));
    // Parent and spouse lines in other languages are skipped.
    for marker in [
        "पिता का नाम",
        "Nombre del padre",
        "Nom du père",
        "Vater",
        "S/O",
        "Nome do pai",
    ] {
        assert_eq!(
            card_holder(&[marker, "Sam Morgan", "Alex Morgan"]),
            Some("Alex Morgan"),
            "{marker}"
        );
    }
}

#[test]
fn a_named_card_holder_line_is_accepted_by_the_validator() {
    let lines = ["居民身份证", "姓名 张三", "公民身份号码 X1234567"];
    let body = json!({"facts":[{"kind":"identification","label":"公民身份号码","value":"X1234567","quote":"公民身份号码 X1234567","regions":["T3"],"subject":"张三","subject_quote":"姓名 张三","document_date":"","relationship":null}]});
    let out = extraction::checked_extraction(&body, &packet(&lines)).unwrap();
    let number = fact(&out, "identification").expect("number");
    assert_eq!(number["subject"], "张三", "{out}");
}

#[test]
fn a_passport_prints_its_birth_date_after_an_unpunctuated_label() {
    let out = extract(&[
        "PASSPORT",
        "REPUBLIC OF EXAMPLIA",
        "Surname / Nom",
        "MORGAN",
        "Alex Morgan",
        "Date of birth / Date de naissance 01 FEB/FÉV 1990",
        "Date of expiry 01 FEB 2030",
    ]);
    let born = fact(&out, "birth_date").expect("birth date");
    assert_eq!(born["value"], "01 FEB/FÉV 1990", "{out}");
    // On the row below its label.
    let out = extract(&[
        "PASAPORTE",
        "Alex Morgan",
        "Fecha de nacimiento",
        "01 MAR 1990",
        "Fecha de expedición",
        "01 MAR 2020",
    ]);
    let born = fact(&out, "birth_date").expect("birth date");
    assert_eq!(born["value"], "01 MAR 1990", "{out}");
    assert_eq!(born["subject"], "Alex Morgan", "{out}");
}

#[test]
fn birth_labels_in_many_languages_are_read_on_cards() {
    for (label, date) in [
        ("Geburtsdatum", "01.02.1990"),
        ("Data de nascimento", "01/02/1990"),
        ("Doğum tarihi", "01.02.1990"),
        ("Tanggal lahir", "01-02-1990"),
        ("Дата рождения", "01.02.1990"),
        ("تاريخ الميلاد", "01/02/1990"),
        ("जन्म तिथि", "01/02/1990"),
        ("생년월일", "1990.02.01"),
    ] {
        let line = format!("{label} {date}");
        let out = extract(&["IDENTITY CARD", "Alex Morgan", &line]);
        let born = fact(&out, "birth_date").unwrap_or_else(|| panic!("{line}: {out}"));
        assert_eq!(born["value"], date, "{line}: {out}");
    }
    let out = extract(&["身分証明書", "山田太郎", "生年月日1990年2月1日"]);
    assert_eq!(fact(&out, "birth_date").unwrap()["value"], "1990年2月1日");
    // A label whose following text is not a real date yields nothing.
    let out = extract(&["IDENTITY CARD", "Alex Morgan", "Date of birth 99/99/1990"]);
    assert!(fact(&out, "birth_date").is_none(), "{out}");
}

#[test]
fn a_receipt_payer_is_only_the_subject_of_the_rented_address() {
    let lines = [
        "Springfield Clinic",
        "Received with thanks from Alex Morgan towards consultation",
        "Diagnosis: Example condition",
    ];
    let body = json!({"facts":[{"kind":"diagnosis","label":"Diagnosis","value":"Example condition","quote":"Diagnosis: Example condition","regions":["T3"],"subject":"Alex Morgan","subject_quote":"Received with thanks from Alex Morgan towards consultation","document_date":"","relationship":null}]});
    let out = extraction::checked_extraction(&body, &packet(&lines)).unwrap();
    let diagnosis = fact(&out, "diagnosis").expect("diagnosis");
    assert_eq!(diagnosis["subject"], "", "{out}");
}

#[test]
fn a_single_line_rented_address_stops_at_the_period() {
    let out = extract(&[
        "Received the sum of 500.00 from Alex Morgan towards the rent of property located at Flat 4, 12 Main Road for the period 01 Mar–31 Mar 2019",
        "Landlord",
    ]);
    let address = fact(&out, "address").expect("address");
    assert_eq!(address["value"], "Flat 4, 12 Main Road", "{out}");
    assert_eq!(address["subject"], "Alex Morgan");
    assert_eq!(address["regions"], json!(["T1"]));
    // "current" and "parent" are not rent.
    let out = extract(&["Our current office is located at 12 Main Road, Springfield"]);
    assert!(fact(&out, "address").is_none(), "{out}");
}

#[test]
fn layout_is_read_only_from_confident_rows_in_proposer_and_validator() {
    // A low-confidence header row cannot make a card for the validator
    // while the proposer ignores it.
    let mut p = packet(&["IDENTITY CARD", "Alex Morgan", "1234 5678 9012"]);
    p.rows[0]["confidence"] = json!(0.2);
    let body = json!({"facts":[{"kind":"identification","label":"ID number","value":"1234 5678 9012","quote":"1234 5678 9012","regions":["T3"],"subject":"Alex Morgan","subject_quote":"Alex Morgan","document_date":"","relationship":null}]});
    let out = extraction::checked_extraction(&body, &p).unwrap();
    assert!(
        out["facts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["subject"] == ""),
        "{out}"
    );
}

#[test]
fn everyday_words_in_other_languages_do_not_route_health_or_work() {
    use library_atlas::connected::document_policy::route;
    for text in [
        "El resultado del partido fue tres a uno",
        "Receita de bolo de chocolate",
        "Le résultat du vote est connu",
        "Die Position des Spielers",
    ] {
        let r = route(text);
        assert!(
            !r.domains.contains(&"health") && !r.domains.contains(&"work_education"),
            "{text}: {:?}",
            r.domains
        );
    }
    // In label position they still count.
    assert!(route("Resultado: 7.4 mmol/L").domains.contains(&"health"));
}

fn kinds(out: &Value, kind: &str) -> Vec<String> {
    out["facts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == kind)
        .map(|f| f["value"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn phone_numbers_are_their_own_facts_by_label_plus_sign_or_address_block() {
    // After a label or with a country code: a phone, not the card's number.
    // Short all-digit ID numbers still count as IDs.
    let out = extract(&[
        "IDENTITY CARD",
        "Alex Morgan",
        "DOB : 01/02/1990",
        "12 Evergreen Towers, Springfield",
        "Examplia - 100001",
        "5550123456",
        "Mobile: 555 012 3457",
        "+99 555 0100",
        "Your ID No.:",
        "123456789",
    ]);
    // On an identity card a bare number under the address is not a phone:
    // it is as often the holder's long ID number.
    assert_eq!(
        kinds(&out, "phone"),
        ["555 012 3457", "+99 555 0100"],
        "{out}"
    );
    assert_eq!(kinds(&out, "identification"), ["123456789"], "{out}");
    assert!(
        out["facts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["kind"] == "phone")
            .all(|f| f["subject"] == "Alex Morgan")
    );
}

#[test]
fn the_number_under_an_id_label_wins_over_codes_printed_before_it() {
    let out = extract(&[
        "IDENTITY CARD",
        "Alex Morgan",
        "DOB : 01/02/1990",
        "REF12345678",
        "Your ID No.:",
        "1234 5678 9012",
    ]);
    assert_eq!(kinds(&out, "identification"), ["1234 5678 9012"], "{out}");
}

#[test]
fn payment_card_and_bank_account_numbers_are_never_identity_numbers() {
    // 4111 1111 1111 1111 is the standard test card number (check digit valid).
    let card = extract(&[
        "SPRINGFIELD BANK",
        "DEBIT CARD",
        "4111 1111 1111 1111",
        "VALID THRU 01/30",
        "ALEX MORGAN",
    ]);
    assert_eq!(
        kinds(&card, "payment_card"),
        ["4111 1111 1111 1111"],
        "{card}"
    );
    assert!(kinds(&card, "identification").is_empty(), "{card}");
    // A wrong check digit is not a card number.
    let typo = extract(&["DEBIT CARD", "4111 1111 1111 1112", "ALEX MORGAN"]);
    assert!(kinds(&typo, "payment_card").is_empty(), "{typo}");
    // GB82 WEST 1234 5698 7654 32 is the standard example IBAN.
    let statement = extract(&[
        "Springfield Bank statement",
        "Account holder: Alex Morgan",
        "IBAN: GB82 WEST 1234 5698 7654 32",
        "Account No: 00123456789",
    ]);
    assert_eq!(
        kinds(&statement, "bank_account"),
        ["GB82 WEST 1234 5698 7654 32", "00123456789"],
        "{statement}"
    );
    assert!(kinds(&statement, "identification").is_empty());
}

#[test]
fn initials_are_a_holder_and_an_unreadable_holder_gives_none_not_the_next_line() {
    // Initials are part of a name.
    for holder in ["A. MORGAN", "K S RIVER"] {
        let out = extract(&[
            "REPUBLIC OF EXAMPLIA",
            "IDENTITY CARD",
            holder,
            "SAM LEE MORGAN",
            "01/02/1990",
            "X1234567",
            "Signature",
        ]);
        let number = fact(&out, "identification").expect("card number");
        assert_eq!(number["subject"], holder, "{out}");
    }
    // A one-word or misread holder line is not accepted, and the next name
    // (a parent's on many cards) must not be taken in its place.
    for holder in ["RIVER", "SAM M0RGAN"] {
        let out = extract(&[
            "REPUBLIC OF EXAMPLIA",
            "IDENTITY CARD",
            holder,
            "ROBIN LEE MORGAN",
            "01/02/1990",
            "X1234567",
            "Signature",
        ]);
        assert!(
            out["facts"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["subject"] != "ROBIN LEE MORGAN"),
            "{out}"
        );
    }
    // A code or place word is never a holder.
    for code in ["IND", "SPRINGFIELD"] {
        let out = extract(&["IDENTITY CARD", code, "01/02/1990", "X1234567"]);
        assert!(
            out["facts"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["subject"] != code),
            "{out}"
        );
    }
}

#[test]
fn an_invoices_document_or_tax_number_is_not_the_customers_id() {
    let body = json!({"facts":[
        {"kind":"identification","label":"Document number","value":"INV-2041","quote":"Document number: INV-2041","regions":["T2"],"subject":"Alex Morgan","subject_quote":"Name: Alex Morgan","document_date":""},
        {"kind":"identification","label":"Tax ID","value":"EX123456789","quote":"Tax ID: EX123456789","regions":["T3"],"subject":"Alex Morgan","subject_quote":"Name: Alex Morgan","document_date":""}
    ]});
    let out = extraction::checked_extraction(
        &body,
        &packet(&[
            "TAX INVOICE Springfield Supplies",
            "Document number: INV-2041",
            "Tax ID: EX123456789",
            "Name: Alex Morgan",
        ]),
    )
    .unwrap();
    assert!(fact(&out, "identification").is_none(), "{out}");
}

#[test]
fn a_labelled_birth_date_leaves_no_room_for_a_second_unlabelled_one() {
    let out = extract(&[
        "IDENTITY CARD",
        "Alex Morgan",
        "Date of birth: 01/02/1990",
        "X1234567",
        "05/06/2015",
    ]);
    let births: Vec<_> = out["facts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "birth_date")
        .collect();
    assert_eq!(births.len(), 1, "{out}");
    assert_eq!(births[0]["value"], "01/02/1990");
}

#[test]
fn a_shops_phone_on_an_invoice_is_not_the_customers() {
    let out = extract(&[
        "TAX INVOICE",
        "Springfield Hardware",
        "12 Main Road, Springfield 12345",
        "+99 555 012 3456",
        "Name: Alex Morgan",
        "Total 40.00",
    ]);
    let phone = fact(&out, "phone").expect("the phone number is still read");
    assert_eq!(phone["subject"], "", "{out}");
}

#[test]
fn a_clinics_letterhead_phone_is_not_the_patients() {
    let out = extract(&[
        "Springfield Clinic",
        "12 Main Road, Springfield",
        "Phone: +99 555 0199",
        "LAB REPORT",
        "Patient name: Alex Morgan",
        "Age: 34",
        "Mobile: +99 555 0123",
        "Haemoglobin 14.1",
    ]);
    let phones: Vec<_> = out["facts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "phone")
        .map(|f| (f["value"].as_str().unwrap(), f["subject"].as_str().unwrap()))
        .collect();
    assert!(phones.contains(&("+99 555 0199", "")), "{out}");
    assert!(phones.contains(&("+99 555 0123", "Alex Morgan")), "{out}");
}

#[test]
fn a_letters_number_under_the_address_is_a_phone_but_a_cards_is_not() {
    let letter = extract(&[
        "Alex Morgan",
        "12 Evergreen Towers, Springfield",
        "Examplia - 100001",
        "5550123456",
        "Dear Alex",
    ]);
    assert_eq!(kinds(&letter, "phone"), ["5550123456"], "{letter}");
    let card = extract(&[
        "IDENTITY CARD",
        "Alex Morgan",
        "DOB : 01/02/1990",
        "12 Evergreen Towers, Springfield",
        "Examplia - 100001",
        "1234 5678 9012",
    ]);
    assert!(kinds(&card, "phone").is_empty(), "{card}");
}

#[test]
fn an_account_number_without_a_bank_word_is_not_a_bank_account() {
    let bill = extract(&[
        "Springfield Power",
        "ELECTRICITY BILL",
        "Name: Alex Morgan",
        "Account No: 4402871365",
        "Amount due 40.00",
    ]);
    assert!(kinds(&bill, "bank_account").is_empty(), "{bill}");
    let slip = extract(&[
        "Springfield Bank",
        "Name: Alex Morgan",
        "Account No: 4402871365",
        "IFSC: SPRB0001234",
    ]);
    assert_eq!(kinds(&slip, "bank_account"), ["4402871365"], "{slip}");
}

#[test]
fn an_invoices_printed_document_number_is_not_an_id_but_a_cards_is() {
    let root = tempfile::tempdir().unwrap();
    let store = library_atlas::store::Store::open(root.path()).unwrap();
    let ocr = |rows: &[&str]| {
        std::collections::BTreeMap::from([(
            "doc".to_string(),
            json!({"ocr": rows.iter().map(|t| json!({"text": t, "confidence": 0.99})).collect::<Vec<_>>()}),
        )])
    };
    let ids = |rows: &[&str]| -> Vec<String> {
        library_atlas::connected::document_facts(&store, &ocr(rows))
            .unwrap()
            .into_iter()
            .filter(|f| f.kind == "identification")
            .map(|f| f.value)
            .collect()
    };
    for label in ["Document number", "Tax ID", "PAN", "VAT No"] {
        let invoice = ids(&[
            "TAX INVOICE",
            &format!("{label}: INV-2041"),
            "Name: Alex Morgan",
        ]);
        assert!(invoice.is_empty(), "{label}: {invoice:?}");
    }
    let card = ids(&[
        "REPUBLIC OF EXAMPLIA",
        "IDENTITY CARD",
        "Name: Alex Morgan",
        "Document number: X1234567",
    ]);
    assert_eq!(card, ["X1234567"]);
}

#[test]
fn a_name_in_a_local_script_with_joined_letters_keeps_the_latin_holder() {
    // "Sam Morgan" written in Devanagari (with a virama) above the Latin line.
    let out = extract(&[
        "IDENTITY CARD",
        "सैम मॉर्गन",
        "Sam Morgan",
        "DOB: 01/02/1990",
        "1234 5678 9012",
    ]);
    let number = fact(&out, "identification").expect("card number");
    assert_eq!(number["subject"], "Sam Morgan", "{out}");
    // Only the local script: that line is the holder.
    let out = extract(&[
        "IDENTITY CARD",
        "सैम मॉर्गन",
        "DOB: 01/02/1990",
        "1234 5678 9012",
    ]);
    let number = fact(&out, "identification").expect("card number");
    assert_eq!(number["subject"], "सैम मॉर्गन", "{out}");
}

#[test]
fn a_pharmacys_licence_number_is_not_the_customers_id_but_a_driving_licences_is() {
    let root = tempfile::tempdir().unwrap();
    let store = library_atlas::store::Store::open(root.path()).unwrap();
    let ids = |rows: &[&str]| -> Vec<String> {
        let ocr = std::collections::BTreeMap::from([(
            "doc".to_string(),
            json!({"ocr": rows.iter().map(|t| json!({"text": t, "confidence": 0.99})).collect::<Vec<_>>()}),
        )]);
        let mut found: Vec<String> = library_atlas::connected::document_facts(&store, &ocr)
            .unwrap()
            .into_iter()
            .filter(|f| f.kind == "identification")
            .map(|f| f.value)
            .collect();
        found.extend(kinds(&extract(rows), "identification"));
        found
    };
    for label in [
        "Licence No",
        "License Number",
        "DL No",
        "ID No",
        "Employee ID",
        "PAN Number",
        "Permanent Account Number",
        "RUT",
        "Numero de documento",
        "Номер документа",
    ] {
        let receipt = ids(&[
            "Springfield Pharmacy",
            "12 Main Road, Springfield",
            &format!("{label}: SPR-40217"),
            "Name: Alex Morgan",
            "Paracetamol 500 mg x 10",
            "Total 4.00",
        ]);
        assert!(receipt.is_empty(), "{label}: {receipt:?}");
    }
    let licence = ids(&[
        "DRIVING LICENCE",
        "Name: Alex Morgan",
        "Licence No: X1234567",
    ]);
    assert!(licence.iter().any(|v| v == "X1234567"), "{licence:?}");
    let tax_card = ids(&[
        "INCOME TAX DEPARTMENT",
        "Permanent Account Number Card",
        "Name: Alex Morgan",
        "Permanent Account Number: ABCDE1234F",
    ]);
    assert!(tax_card.iter().any(|v| v == "ABCDE1234F"), "{tax_card:?}");
}

#[test]
fn a_bank_word_elsewhere_on_a_bill_does_not_make_its_account_a_bank_account() {
    let bill = extract(&[
        "Springfield Power",
        "ELECTRICITY BILL",
        "Name: Alex Morgan",
        "Account No: 4402871365",
        "Amount due 40.00",
        "Pay at any bank or online",
    ]);
    assert!(kinds(&bill, "bank_account").is_empty(), "{bill}");
    // A bank word on the account's own row, or the row beside it, is enough.
    let passbook = extract(&["Name: Alex Morgan", "Savings Bank Account No: 4402871365"]);
    assert_eq!(
        kinds(&passbook, "bank_account"),
        ["4402871365"],
        "{passbook}"
    );
    let beside = extract(&[
        "Name: Alex Morgan",
        "Springfield Bank",
        "Account No: 4402871365",
    ]);
    assert_eq!(kinds(&beside, "bank_account"), ["4402871365"], "{beside}");
}

#[test]
fn a_routing_number_or_sort_code_is_not_published_as_an_account_number() {
    let cheque = extract(&[
        "Springfield Bank",
        "Name: Alex Morgan",
        "Routing number: 110000000",
        "Sort code: 12-34-56",
        "Account number: 4402871365",
    ]);
    assert_eq!(kinds(&cheque, "bank_account"), ["4402871365"], "{cheque}");
}

#[test]
fn a_phone_labelled_as_someone_elses_has_no_subject() {
    let out = extract(&[
        "ADMISSION FORM",
        "Name: Alex Morgan",
        "Mobile: +99 555 0123",
        "Father's Mobile: +99 555 0145",
        "Emergency Contact No: +99 555 0177",
        "Guardian's Phone",
        "+99 555 0188",
    ]);
    let phones: Vec<_> = out["facts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "phone")
        .map(|f| (f["value"].as_str().unwrap(), f["subject"].as_str().unwrap()))
        .collect();
    assert!(phones.contains(&("+99 555 0123", "Alex Morgan")), "{out}");
    for other in ["+99 555 0145", "+99 555 0177", "+99 555 0188"] {
        assert!(phones.contains(&(other, "")), "{other}: {out}");
    }
    // A model's proposal naming the holder for another person's phone loses
    // its subject too.
    let rows = ["Name: Alex Morgan", "Spouse Mobile: +99 555 0145"];
    let body = json!({"facts":[{"kind":"phone","label":"Spouse Mobile","value":"+99 555 0145","quote":rows[1],"regions":["T2"],"subject":"Alex Morgan","subject_quote":rows[0],"document_date":"","relationship":null}]});
    let checked = extraction::checked_extraction(&body, &packet(&rows)).unwrap();
    let phone = fact(&checked, "phone").expect("phone");
    assert_eq!(phone["subject"], "", "{checked}");
}

#[test]
fn a_driving_licence_or_id_card_titled_any_way_keeps_its_number() {
    let root = tempfile::tempdir().unwrap();
    let store = library_atlas::store::Store::open(root.path()).unwrap();
    let ids = |rows: &[&str]| -> Vec<String> {
        let ocr = std::collections::BTreeMap::from([(
            "doc".to_string(),
            json!({"ocr": rows.iter().map(|t| json!({"text": t, "confidence": 0.99})).collect::<Vec<_>>()}),
        )]);
        let mut found: Vec<String> = library_atlas::connected::document_facts(&store, &ocr)
            .unwrap()
            .into_iter()
            .filter(|f| f.kind == "identification")
            .map(|f| f.value)
            .collect();
        found.extend(kinds(&extract(rows), "identification"));
        found
    };
    for (title, label) in [
        ("DRIVER'S LICENCE", "Licence No"),
        ("DRIVERS LICENCE", "Licence Number"),
        ("IDENTIFICATION CARD", "ID No"),
        ("LICENCIA DE MANEJO", "ID No"),
    ] {
        let card = ids(&[title, "Name: Alex Morgan", &format!("{label}: X1234567")]);
        assert!(card.iter().any(|v| v == "X1234567"), "{title}: {card:?}");
    }
    // A label that names an identity document is the person's ID anywhere.
    for label in ["Driving Licence No", "National ID Number", "Voter ID No"] {
        let form = ids(&[
            "Springfield Library application form",
            "Name: Alex Morgan",
            &format!("{label}: X1234567"),
            "Address: 12 Evergreen Towers, Springfield",
        ]);
        assert!(form.iter().any(|v| v == "X1234567"), "{label}: {form:?}");
    }
}

#[test]
fn a_bank_code_or_bank_sentence_away_from_the_account_is_not_bank_evidence() {
    // A bill prints its own payment IFSC far from the customer's account.
    let bill = extract(&[
        "Springfield Power",
        "ELECTRICITY BILL",
        "Name: Alex Morgan",
        "Account No: 4402871365",
        "Amount due 40.00",
        "Due date 05/06/2025",
        "Pay by transfer to Springfield Power",
        "IFSC: SPRB0001234",
    ]);
    assert!(kinds(&bill, "bank_account").is_empty(), "{bill}");
    // "Pay at any bank" right below the account number is a sentence, not a
    // bank's name.
    for sentence in ["Pay at any bank", "Pay at any Bank branch near you."] {
        let bill = extract(&[
            "Springfield Power",
            "Name: Alex Morgan",
            "Account No: 4402871365",
            sentence,
        ]);
        assert!(
            kinds(&bill, "bank_account").is_empty(),
            "{sentence}: {bill}"
        );
    }
    // A bank label or a bank's name beside it still counts.
    for beside in [
        "Bank: Springfield Savings",
        "Bank name: Springfield",
        "SPRINGFIELD BANK",
    ] {
        let slip = extract(&["Name: Alex Morgan", "Account No: 4402871365", beside]);
        assert_eq!(
            kinds(&slip, "bank_account"),
            ["4402871365"],
            "{beside}: {slip}"
        );
    }
    // The validator applies the same rule to a model's proposal.
    let rows = [
        "Springfield Power",
        "Name: Alex Morgan",
        "Account No: 4402871365",
        "Amount due 40.00",
        "Due date 05/06/2025",
        "IFSC: SPRB0001234",
    ];
    let body = json!({"facts":[{"kind":"bank_account","label":"Account No","value":"4402871365","quote":rows[2],"regions":["T3"],"subject":"Alex Morgan","subject_quote":rows[1],"document_date":"","relationship":null}]});
    let checked = extraction::checked_extraction(&body, &packet(&rows)).unwrap();
    assert!(kinds(&checked, "bank_account").is_empty(), "{checked}");
}

#[test]
fn a_sort_code_under_an_account_heading_is_not_an_account_number() {
    let cheque = extract(&[
        "Springfield Bank",
        "Name: Alex Morgan",
        "Account number    Sort code",
        "12-34-56",
    ]);
    assert!(kinds(&cheque, "bank_account").is_empty(), "{cheque}");
}

#[test]
fn a_number_under_an_emergency_contact_heading_is_not_the_persons() {
    let out = extract(&[
        "ADMISSION FORM",
        "Name: Alex Morgan",
        "Emergency Contact",
        "+99 555 0177",
    ]);
    let phone = fact(&out, "phone").expect("the phone number is still read");
    assert_eq!(phone["subject"], "", "{out}");
}
