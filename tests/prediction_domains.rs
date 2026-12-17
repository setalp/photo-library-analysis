use library_atlas::{
    model::{Asset, Metadata},
    prediction::{
        domains::{self, *},
        index::EvidenceIndex,
        *,
    },
};
use std::collections::{BTreeMap, BTreeSet};

fn person(id: &str) -> SubjectRef {
    SubjectRef {
        kind: SubjectKind::Person,
        id: id.into(),
        generation: "fictional-v1".into(),
        membership_revision: None,
    }
}
fn empty() -> EvidenceIndex {
    EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        schema_version: SCHEMA_VERSION.into(),
        revision: String::new(),
        entities: BTreeMap::new(),
        evidence: BTreeMap::new(),
        sources: BTreeMap::new(),
        providers: BTreeMap::new(),
    }
}
fn add_entity(index: &mut EvidenceIndex, s: &SubjectRef, origin: EntityOrigin) {
    index.entities.insert(
        s.id.clone(),
        DossierEntity {
            subject: s.clone(),
            entity_revision: "fixture".into(),
            display_label: s.id.clone(),
            aliases: vec![],
            origin,
            owner: false,
            source_subject_links: BTreeSet::new(),
            thumbnail_source: None,
            distinct_days: 0,
            coverage: BTreeMap::new(),
        },
    );
}
fn source(index: &mut EvidenceIndex, id: &str, date: &str, gps: Option<[f64; 2]>) {
    index.sources.insert(
        id.into(),
        Asset {
            id: id.into(),
            kind: "image".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some(date.into()),
            capture_utc: None,
            date_conflict: false,
            gps,
            gps_conflict: false,
            origin: "fictional".into(),
        },
    );
}
fn add(index: &mut EvidenceIndex, source: &str, feature: EvidenceFeature) -> String {
    if !index.sources.contains_key(source) {
        self::source(index, source, "2025-07-20", None);
    }
    index
        .insert(EvidenceRecord {
            id: String::new(),
            feature,
            producer_version: "fictional-source-v1".into(),
            sources: vec![SourceRegion {
                source_id: source.into(),
                region_id: Some("T1".into()),
                bbox: None,
                utf8_span: None,
            }],
            root_sources: BTreeSet::from([source.into()]),
            copy_units: BTreeSet::from([format!("copy/{source}")]),
            episode_units: BTreeSet::from([format!("episode/{source}")]),
            dependencies: BTreeSet::new(),
            binding: BindingReliability::SourceBound,
            transcription: TranscriptionQuality::LiteralSource,
            observed: Period::default(),
        })
        .unwrap()
}
fn field(
    index: &mut EvidenceIndex,
    source: &str,
    who: &SubjectRef,
    field: &str,
    value: &str,
    role: &str,
) -> String {
    add(
        index,
        source,
        EvidenceFeature::LiteralField {
            field: field.into(),
            literal: value.into(),
            normalized: None,
            subject: who.clone(),
            document_role: role.into(),
        },
    )
}
fn date(
    index: &mut EvidenceIndex,
    source: &str,
    who: &SubjectRef,
    role: &str,
    value: &str,
) -> String {
    add(
        index,
        source,
        EvidenceFeature::Date {
            value: parse_date_literal(value),
            subject: Some(who.clone()),
            role: role.into(),
        },
    )
}
/// The slot of an ID-number finding: a digest of the number, never the
/// number itself.
fn identifier_slot(key: &str) -> String {
    format!(
        "identifier_value/{}",
        &library_atlas::model::digest(key.as_bytes())[..12]
    )
}
fn ymd(literal: &str) -> Option<(i32, u8, u8)> {
    match parse_date_literal(literal) {
        DateValue::Day {
            year, month, day, ..
        } => Some((year, month, day)),
        _ => None,
    }
}
fn run(index: &mut EvidenceIndex, previous: &[Prediction]) -> Vec<Prediction> {
    domains::derive(index, previous, "baseline-fixture").unwrap()
}

#[test]
fn documentary_only_people_employment_and_education_do_not_need_sites() {
    let mut index = empty();
    let p = person("document-holder");
    add_entity(&mut index, &p, EntityOrigin::Documentary);
    field(&mut index, "offer", &p, "name", "Riley Park", "holder");
    field(
        &mut index,
        "offer",
        &p,
        "employer",
        "Fictional Remote Cooperative",
        "employee",
    );
    field(
        &mut index,
        "offer",
        &p,
        "job_title",
        "Research associate",
        "employee",
    );
    field(
        &mut index,
        "degree",
        &p,
        "qualification",
        "Master of Arts",
        "student",
    );
    let predictions = run(&mut index, &[]);
    for predicate in [
        Predicate::EmployedBy,
        Predicate::JobTitle,
        Predicate::Qualification,
    ] {
        assert!(predictions.iter().any(|p| {
            p.candidates
                .iter()
                .any(|c| c.predicate == predicate && c.leading)
        }));
    }
    assert!(
        index
            .entities
            .values()
            .any(|e| e.subject.kind == SubjectKind::Organization)
    );
    assert!(
        !index
            .entities
            .values()
            .any(|e| e.subject.kind == SubjectKind::Place)
    );
    assert!(
        index.entities["document-holder"]
            .aliases
            .iter()
            .any(|a| a.literal == "Riley Park")
    );
}

#[test]
fn conflicting_literals_never_concatenate_and_capture_is_not_effective_time() {
    let mut index = empty();
    let p = person("holder");
    add_entity(&mut index, &p, EntityOrigin::Documentary);
    field(&mut index, "old", &p, "identifier_value", "AB12…", "holder");
    field(&mut index, "new", &p, "identifier_value", "…3456", "holder");
    date(&mut index, "old", &p, "date_of_birth", "1990-05-12");
    date(&mut index, "new", &p, "date_of_birth", "1991-05-12");
    let predictions = run(&mut index, &[]);
    // Different ID numbers are separate findings, each with its own value.
    let identifiers: Vec<_> = predictions
        .iter()
        .filter(|p| p.semantic_slot.starts_with("identifier_value/"))
        .collect();
    assert_eq!(identifiers.len(), 2);
    for identifiers in identifiers {
        assert_eq!(identifiers.candidates.len(), 1);
        assert_eq!(identifiers.period.effective, Period::default());
        assert_ne!(identifiers.period.observed, Period::default());
    }
    let dob = predictions
        .iter()
        .find(|p| p.semantic_slot == "date_of_birth")
        .unwrap();
    assert_eq!(dob.candidates.len(), 2);
    assert!(dob.wording.contains("unresolved"));
    assert!(
        dob.candidates
            .iter()
            .all(|c| !c.leading && c.compatible_with.is_empty())
    );
    let mut preferred = dob.clone();
    preferred.candidates[0].model_preference = Some(true);
    library_atlas::prediction::relationships::rank(&mut preferred, &index.evidence).unwrap();
    assert!(preferred.candidates.iter().all(|c| !c.leading));
}

#[test]
fn an_id_read_one_digit_differently_is_one_finding_and_other_scripts_stay_apart() {
    let mut index = empty();
    let p = person("holder");
    add_entity(&mut index, &p, EntityOrigin::Documentary);
    field(
        &mut index,
        "a",
        &p,
        "identifier_value",
        "X123 4567",
        "holder",
    );
    field(
        &mut index,
        "b",
        &p,
        "identifier_value",
        "X1234567",
        "holder",
    );
    field(
        &mut index,
        "c",
        &p,
        "identifier_value",
        "X1234561",
        "holder",
    );
    // Two different numbers written in non-Latin digits.
    field(
        &mut index,
        "d",
        &p,
        "identifier_value",
        "\u{967}\u{968}\u{969}\u{96a}",
        "holder",
    );
    field(
        &mut index,
        "e",
        &p,
        "identifier_value",
        "\u{96b}\u{96c}\u{96d}\u{96e}",
        "holder",
    );
    let predictions = run(&mut index, &[]);
    let identifiers: Vec<_> = predictions
        .iter()
        .filter(|p| p.semantic_slot.starts_with("identifier_value/"))
        .collect();
    assert_eq!(identifiers.len(), 3, "{identifiers:#?}");
    let latin = identifiers
        .iter()
        .find(|p| p.semantic_slot == identifier_slot("X1234567"))
        .unwrap();
    // The misread digit is a rival reading of the same number.
    assert!(latin.candidates.iter().any(|c| matches!(&c.value,
        CandidateValue::Literal { value, .. } if value == "X1234561")));
}

#[test]
fn printed_effective_period_is_source_local_and_cited() {
    let mut index = empty();
    let p = person("holder");
    add_entity(&mut index, &p, EntityOrigin::Documentary);
    field(
        &mut index,
        "renewal",
        &p,
        "documentary_address",
        "14 Fictional Lane",
        "holder",
    );
    let start = date(&mut index, "renewal", &p, "effective_start", "2020-01-01");
    let end = date(&mut index, "renewal", &p, "effective_end", "2021-12-31");
    date(&mut index, "unrelated", &p, "effective_start", "1990-01-01");
    let predictions = run(&mut index, &[]);
    let address = predictions
        .iter()
        .find(|p| p.semantic_slot == "documentary_address")
        .unwrap();
    assert_eq!(
        address.period.effective.start,
        Some(parse_date_literal("2020-01-01"))
    );
    assert_eq!(
        address.period.effective.end,
        Some(parse_date_literal("2021-12-31"))
    );
    assert!(
        address.period.evidence_ids.contains(&start) && address.period.evidence_ids.contains(&end)
    );
    assert!(!predictions.iter().any(|p| {
        p.candidates
            .iter()
            .any(|c| c.predicate == Predicate::LivesAt)
    }));
}

#[test]
fn footer_contact_and_institution_names_do_not_become_holder_contacts_or_enrolment() {
    let mut index = empty();
    let p = person("holder");
    add_entity(&mut index, &p, EntityOrigin::Documentary);
    field(
        &mut index,
        "letter",
        &p,
        "email",
        "issuer@example.invalid",
        "issuer",
    );
    field(&mut index, "letter", &p, "phone", "000-000-0000", "holder");
    field(
        &mut index,
        "letter",
        &p,
        "institution",
        "Fictional School",
        "recipient",
    );
    let predictions = run(&mut index, &[]);
    assert!(!predictions.iter().any(|p| p.semantic_slot == "email"));
    assert!(predictions.iter().any(|p| p.semantic_slot == "phone"));
    assert!(!predictions.iter().any(|p| {
        p.candidates
            .iter()
            .any(|c| c.predicate == Predicate::EnrolledAt)
    }));
}

#[test]
fn recurring_windows_preserve_year_wrap_leap_day_and_subject_attribution() {
    let wrap = recurring_window(&[
        parse_date_literal("2020-12-30"),
        parse_date_literal("2021-01-02"),
    ])
    .unwrap();
    assert!(matches!(
        wrap,
        DateValue::RecurringWindow {
            wraps_year: true,
            ..
        }
    ));
    let leap = recurring_window(&[
        parse_date_literal("2020-02-29"),
        parse_date_literal("2024-02-29"),
    ])
    .unwrap();
    leap.validate().unwrap();
    assert!(
        recurring_window(&[
            parse_date_literal("2020-02-01"),
            parse_date_literal("2021-08-01")
        ])
        .is_none()
    );
    let mut index = empty();
    let a = person("celebrant-a");
    let b = person("celebrant-b");
    add_entity(&mut index, &a, EntityOrigin::Documentary);
    add_entity(&mut index, &b, EntityOrigin::Documentary);
    date(
        &mut index,
        "party-a1",
        &a,
        "birthday_celebration",
        "2020-05-14",
    );
    date(
        &mut index,
        "party-a2",
        &a,
        "birthday_celebration",
        "2021-05-16",
    );
    date(
        &mut index,
        "party-b",
        &b,
        "birthday_celebration",
        "2021-05-18",
    );
    let predictions = run(&mut index, &[]);
    assert_eq!(
        predictions
            .iter()
            .filter(|p| p.semantic_slot == "birthday_window")
            .count(),
        1
    );
    assert!(
        predictions
            .iter()
            .filter(|p| p.semantic_slot == "birthday_window")
            .all(|p| p.subjects == vec![a.clone()])
    );
    assert!(!predictions.iter().any(|p| {
        p.candidates
            .iter()
            .any(|c| c.predicate == Predicate::DateOfBirth)
    }));
}

#[test]
fn ambiguous_dates_and_multilingual_names_retain_literals() {
    // Numeric dates are read day-first, as Indian documents print them.
    assert!(matches!(
        parse_date_literal("04/05/1990"),
        DateValue::Day {
            year: 1990,
            month: 5,
            day: 4,
            ..
        }
    ));
    assert!(matches!(
        parse_date_literal("199_-05-12"),
        DateValue::Unknown { .. }
    ));
    assert!(matches!(
        parse_date_literal("12 May 1990"),
        DateValue::Day {
            year: 1990,
            month: 5,
            day: 12,
            ..
        }
    ));
    assert_eq!(normalize_name("  सीमा   शर्मा "), "सीमा शर्मा");
    assert_eq!(canonical_field("employment", "Designation"), "job_title");
}

#[test]
fn same_name_is_ambiguous_but_corroboration_allows_only_proposed_field_binding() {
    for corroborated in [false, true] {
        let mut index = empty();
        let a = person("document");
        let b = person("face");
        add_entity(&mut index, &a, EntityOrigin::Documentary);
        add_entity(&mut index, &b, EntityOrigin::FaceCluster);
        field(&mut index, "doc", &a, "name", "Riley Park", "holder");
        field(
            &mut index,
            "label",
            &b,
            "name",
            "Riley Park",
            "named_person",
        );
        field(
            &mut index,
            "doc",
            &a,
            "identifier_value",
            "FICTIONAL-123",
            "holder",
        );
        if corroborated {
            field(
                &mut index,
                "doc",
                &a,
                "date_of_birth",
                "1990-05-12",
                "holder",
            );
            field(
                &mut index,
                "label",
                &b,
                "date_of_birth",
                "1990-05-12",
                "named_person",
            );
            field(
                &mut index,
                "doc",
                &a,
                "employer",
                "Fictional Cooperative",
                "employee",
            );
            field(
                &mut index,
                "doc",
                &a,
                "enrolled_at",
                "Fictional College",
                "student",
            );
        }
        let predictions = run(&mut index, &[]);
        let association = predictions
            .iter()
            .find(|p| p.semantic_slot == "document-subject-association")
            .unwrap();
        assert_eq!(
            association.candidates[0].binding,
            if corroborated {
                BindingReliability::ProposedMultisignal
            } else {
                BindingReliability::Ambiguous
            }
        );
        let projected = predictions.iter().find(|p| {
            p.subjects == vec![b.clone()] && p.semantic_slot.starts_with("identifier_value/")
        });
        assert_eq!(projected.is_some(), corroborated);
        if let Some(projected) = projected {
            assert_eq!(
                projected.candidates[0].binding,
                BindingReliability::ProposedMultisignal
            );
            assert!(
                projected
                    .derivation
                    .dependencies
                    .iter()
                    .any(|d| d.id == association.id && d.kind == DependencyKind::Predicted)
            );
            for predicate in [
                Predicate::DateOfBirth,
                Predicate::EmployedBy,
                Predicate::EnrolledAt,
            ] {
                let projected = predictions
                    .iter()
                    .find(|p| {
                        p.subjects.first() == Some(&b)
                            && p.candidates.iter().any(|c| c.predicate == predicate)
                    })
                    .unwrap();
                assert_eq!(
                    projected.candidates[0].binding,
                    BindingReliability::ProposedMultisignal
                );
                assert!(
                    projected
                        .derivation
                        .dependencies
                        .iter()
                        .any(|d| d.id == association.id && d.kind == DependencyKind::Predicted)
                );
            }
        }
    }
}

#[test]
fn education_and_employment_bounds_on_one_source_remain_separate() {
    let mut index = empty();
    let p = person("holder");
    add_entity(&mut index, &p, EntityOrigin::Documentary);
    field(
        &mut index,
        "record",
        &p,
        "qualification",
        "Fictional degree",
        "student",
    );
    field(
        &mut index,
        "record",
        &p,
        "job_title",
        "Fictional role",
        "employee",
    );
    date(&mut index, "record", &p, "education_start", "2010-01-01");
    date(&mut index, "record", &p, "employment_start", "2020-01-01");
    let predictions = run(&mut index, &[]);
    assert_eq!(
        predictions
            .iter()
            .find(|p| p.semantic_slot == "qualification")
            .unwrap()
            .period
            .effective
            .start,
        Some(parse_date_literal("2010-01-01"))
    );
    assert_eq!(
        predictions
            .iter()
            .find(|p| p.semantic_slot == "job_title")
            .unwrap()
            .period
            .effective
            .start,
        Some(parse_date_literal("2020-01-01"))
    );
}

#[test]
fn parent_visiting_school_is_a_visit_not_student_and_itinerary_is_not_attendance() {
    let mut index = empty();
    let p = person("parent");
    add_entity(&mut index, &p, EntityOrigin::FaceCluster);
    source(&mut index, "visit", "2021-05-12", Some([28.6, 77.2]));
    for feature in [
        ContextFeature::ScenePresence,
        ContextFeature::EducationalScene,
    ] {
        add(
            &mut index,
            "visit",
            EvidenceFeature::Context {
                feature,
                subjects: vec![p.clone()],
                polarity: Polarity::Positive,
            },
        );
    }
    add(
        &mut index,
        "itinerary",
        EvidenceFeature::Statement {
            predicate: Predicate::PlannedTravel,
            subject: p.clone(),
            object: None,
            polarity: Polarity::Positive,
            literal: "Fictional planned trip".into(),
            speaker: None,
        },
    );
    let predictions = run(&mut index, &[]);
    assert!(predictions.iter().any(|p| {
        p.candidates
            .iter()
            .any(|c| c.predicate == Predicate::Visits)
    }));
    assert!(
        !predictions
            .iter()
            .any(|p| p.candidates.iter().any(|c| matches!(
                c.predicate,
                Predicate::StudiesAtSite | Predicate::EnrolledAt
            )))
    );
    assert!(predictions.iter().any(|p| {
        p.candidates
            .iter()
            .any(|c| c.predicate == Predicate::PlannedTravel)
    }));
    assert!(
        predictions
            .iter()
            .filter(|p| p
                .candidates
                .iter()
                .any(|c| c.predicate == Predicate::TravelAttendance))
            .all(|p| !p.period.source_ids.contains("itinerary"))
    );
}

#[test]
fn returned_visits_preserve_separate_observed_periods_and_are_idempotent() {
    let mut index = empty();
    let p = person("visitor");
    add_entity(&mut index, &p, EntityOrigin::FaceCluster);
    for (source_id, day) in [("old", "2019-01-01"), ("returned", "2023-01-01")] {
        source(&mut index, source_id, day, Some([28.6, 77.2]));
        add(
            &mut index,
            source_id,
            EvidenceFeature::Context {
                feature: ContextFeature::ScenePresence,
                subjects: vec![p.clone()],
                polarity: Polarity::Positive,
            },
        );
    }
    let first = run(&mut index, &[]);
    let sites: Vec<_> = first
        .iter()
        .filter(|p| p.semantic_slot == "site-role")
        .collect();
    assert_eq!(sites.len(), 2);
    assert_ne!(sites[0].id, sites[1].id);
    assert!(
        sites
            .iter()
            .all(|p| p.period.effective == Period::default())
    );
    let second = run(&mut index, &first);
    assert_eq!(
        first
            .iter()
            .map(|p| (&p.id, &p.revision))
            .collect::<Vec<_>>(),
        second
            .iter()
            .map(|p| (&p.id, &p.revision))
            .collect::<Vec<_>>()
    );
}

fn doc_subject(id: &str) -> SubjectRef {
    SubjectRef {
        kind: SubjectKind::DocumentSubject,
        id: id.into(),
        generation: "fictional-v1".into(),
        membership_revision: None,
    }
}

#[test]
fn the_most_frequent_document_holder_is_guessed_to_be_the_owner() {
    let mut index = empty();
    let (me, holder, other) = (person("me"), doc_subject("d1"), doc_subject("d2"));
    add_entity(&mut index, &me, EntityOrigin::FaceCluster);
    // An owner who typed no name is "You", as in a real run.
    index.entities.get_mut("me").unwrap().display_label = "You".into();
    add_entity(&mut index, &holder, EntityOrigin::Documentary);
    add_entity(&mut index, &other, EntityOrigin::Documentary);
    field(
        &mut index,
        "passport",
        &holder,
        "name",
        "Alex Morgan",
        "holder",
    );
    field(
        &mut index,
        "passport",
        &holder,
        "identifier_value",
        "X1234567",
        "holder",
    );
    field(
        &mut index,
        "passport",
        &holder,
        "job_title",
        "Lighthouse Keeper",
        "holder",
    );
    // As in production, each source has its own documentary holder record.
    let second = doc_subject("d3");
    add_entity(&mut index, &second, EntityOrigin::Documentary);
    field(
        &mut index,
        "licence",
        &second,
        "name",
        "ALEX MORGAN",
        "holder",
    );
    field(
        &mut index,
        "ticket",
        &other,
        "name",
        "Jordan Lee",
        "named_person",
    );
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(me.clone()),
        named_subject_ids: BTreeSet::from(["d1".to_string(), "d2".to_string(), "d3".to_string()]),
        status: "ready".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    let predictions = run(&mut index, &[]);
    let link = predictions
        .iter()
        .find(|p| {
            p.candidates
                .iter()
                .any(|c| c.predicate == Predicate::SameSubjectAs)
        })
        .expect("owner association guess");
    assert_eq!(link.subjects[1], me);
    assert!([&holder, &second].contains(&&link.subjects[0]));
    assert!(link.wording.contains("Probably your documents"));
    // The holder's name and identifier now describe the owner, as a proposal.
    let owned: BTreeSet<_> = index
        .evidence
        .values()
        .filter_map(|row| match &row.feature {
            EvidenceFeature::LiteralField {
                field,
                literal,
                subject,
                ..
            } if subject == &me => {
                assert_eq!(row.binding, BindingReliability::ProposedMultisignal);
                Some((field.as_str(), literal.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        owned,
        BTreeSet::from([
            ("name", "Alex Morgan"),
            ("name", "ALEX MORGAN"),
            ("identifier_value", "X1234567"),
            ("job_title", "Lighthouse Keeper")
        ])
    );
    // The owner typed no name, so the carried-over fields say they are a guess.
    let id_rows: Vec<String> = run(&mut index, &[])
        .iter()
        .map(|p| p.wording.clone())
        .filter(|w| w.contains("X1234567"))
        .collect();
    assert!(
        !id_rows.is_empty(),
        "the carried-over ID number is reported"
    );
    assert!(
        id_rows.iter().all(|w| w.contains("(probably yours)")),
        "{id_rows:?}"
    );
    // So does every other field carried over (a job title here).
    let job: Vec<String> = run(&mut index, &[])
        .iter()
        .map(|p| p.wording.clone())
        .filter(|w| w.contains("Lighthouse Keeper"))
        .collect();
    assert!(
        !job.is_empty() && job.iter().all(|w| w.contains("(probably yours)")),
        "{job:?}"
    );
    // A single holder on a single document is not enough without a name match.
    let mut index = empty();
    add_entity(&mut index, &me, EntityOrigin::FaceCluster);
    add_entity(&mut index, &other, EntityOrigin::Documentary);
    field(
        &mut index,
        "ticket",
        &other,
        "name",
        "Jordan Lee",
        "named_person",
    );
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(me.clone()),
        named_subject_ids: BTreeSet::from(["d2".to_string()]),
        status: "ready".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    assert!(run(&mut index, &[]).iter().all(|p| {
        p.candidates
            .iter()
            .all(|c| c.predicate != Predicate::SameSubjectAs)
    }));
}

#[test]
fn gps_routine_guesses_home_and_a_weekday_workplace_for_the_owner() {
    let mut index = empty();
    let me = person("me");
    add_entity(&mut index, &me, EntityOrigin::FaceCluster);
    let mut photo = |id: &str, day: &str, hour: u32, gps: [f64; 2]| {
        source(&mut index, id, day, Some(gps));
        // Longitude 0 keeps the approximate local hour equal to UTC.
        index.sources.get_mut(id).unwrap().capture_utc = Some(format!("{day}T{hour:02}:00:00Z"));
    };
    // Home: photographed on eight days, evenings and a weekend.
    for (n, day) in [
        "2025-06-01",
        "2025-06-03",
        "2025-06-07",
        "2025-06-10",
        "2025-06-28",
        "2025-06-18",
        "2025-06-21",
        "2025-06-25",
    ]
    .into_iter()
    .enumerate()
    {
        photo(&format!("home{n}"), day, 20, [10.0, 0.0]);
    }
    // Work: five weekdays, mid-day, about 3 km away.
    for (n, day) in [
        "2025-06-02",
        "2025-06-04",
        "2025-06-09",
        "2025-06-11",
        "2025-06-30",
    ]
    .into_iter()
    .enumerate()
    {
        photo(&format!("work{n}"), day, 11, [10.03, 0.0]);
    }
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(me.clone()),
        named_subject_ids: BTreeSet::new(),
        status: "ready".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    let predictions = run(&mut index, &[]);
    let role = |predicate: Predicate| {
        predictions
            .iter()
            .filter(|p| p.domain == "places")
            .find(|p| {
                p.candidates
                    .iter()
                    .any(|c| c.predicate == predicate && c.leading)
            })
            .unwrap_or_else(|| panic!("missing {predicate:?}"))
    };
    let (home, work) = (role(Predicate::LivesAt), role(Predicate::WorksAtSite));
    assert!(home.wording.contains("Possible home"), "{}", home.wording);
    assert!(
        work.wording.contains("Possible workplace"),
        "{}",
        work.wording
    );
    assert_ne!(home.subjects[1], work.subjects[1]);
    for p in [home, work] {
        assert_eq!(p.subjects[0], me);
        assert_eq!(
            p.candidates[0].binding,
            BindingReliability::ProposedMultisignal
        );
    }
}

#[test]
fn a_relative_sharing_the_surname_does_not_outvote_the_owners_own_document() {
    let mut index = empty();
    let me = person("me");
    add_entity(&mut index, &me, EntityOrigin::FaceCluster);
    index.entities.get_mut("me").unwrap().display_label = "Alex Morgan".into();
    let mine = doc_subject("d1");
    add_entity(&mut index, &mine, EntityOrigin::Documentary);
    field(
        &mut index,
        "passport",
        &mine,
        "name",
        "Alex Morgan",
        "holder",
    );
    let mut named = BTreeSet::from(["d1".to_string()]);
    for (i, source) in ["licence", "card", "letter"].into_iter().enumerate() {
        let theirs = doc_subject(&format!("v{i}"));
        add_entity(&mut index, &theirs, EntityOrigin::Documentary);
        field(
            &mut index,
            source,
            &theirs,
            "name",
            "Chris Morgan",
            "holder",
        );
        named.insert(theirs.id.clone());
    }
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(me.clone()),
        named_subject_ids: named,
        status: "ready".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    run(&mut index, &[]);
    let owned: BTreeSet<_> = index
        .evidence
        .values()
        .filter_map(|row| match &row.feature {
            EvidenceFeature::LiteralField {
                literal, subject, ..
            } if subject == &me => Some(literal.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(owned, BTreeSet::from(["Alex Morgan"]));
}

#[test]
fn a_shared_surname_alone_gives_no_owner_guess() {
    let build = |documents: &[(&str, &str)]| {
        let mut index = empty();
        let me = person("me");
        add_entity(&mut index, &me, EntityOrigin::FaceCluster);
        index.entities.get_mut("me").unwrap().display_label = "Alex Morgan".into();
        let mut named = BTreeSet::new();
        for (i, (source, name)) in documents.iter().enumerate() {
            let holder = doc_subject(&format!("d{i}"));
            add_entity(&mut index, &holder, EntityOrigin::Documentary);
            field(&mut index, source, &holder, "name", name, "holder");
            named.insert(holder.id.clone());
        }
        index.scope = Some(scope::DossierScope {
            version: "fixture".into(),
            owner: Some(me.clone()),
            named_subject_ids: named,
            status: "ready".into(),
            owner_source_ids: BTreeSet::new(),
            owner_document_source_ids: BTreeSet::new(),
            relevant_source_ids: BTreeSet::new(),
        });
        run(&mut index, &[]);
        index
            .evidence
            .values()
            .filter_map(|row| match &row.feature {
                EvidenceFeature::LiteralField {
                    literal, subject, ..
                } if subject == &me => Some(literal.clone()),
                _ => None,
            })
            .collect::<BTreeSet<_>>()
    };
    // One document of a relative who shares only the surname.
    assert!(build(&[("letter", "Pat Morgan")]).is_empty());
    // The owner's full name on one document is enough.
    assert_eq!(
        build(&[("passport", "Alex Morgan")]),
        BTreeSet::from(["Alex Morgan".to_string()])
    );
    // Three documents of another name are someone else's (a partner's or a
    // child's) when the owner typed a name they do not carry.
    let spouse = [
        ("a", "Jordan Lee"),
        ("b", "Jordan Lee"),
        ("c", "Jordan Lee"),
    ];
    assert!(build(&spouse).is_empty());
}

/// Literal fields guessed to be the owner's, built from documents named as
/// given, with the owner's typed name and other people named at review.
fn owner_fields(owner: &str, others: &[&str], documents: &[(&str, &str)]) -> BTreeSet<String> {
    let mut index = empty();
    let me = person("me");
    add_entity(&mut index, &me, EntityOrigin::FaceCluster);
    index.entities.get_mut("me").unwrap().display_label = owner.into();
    let mut named = BTreeSet::new();
    for (i, other) in others.iter().enumerate() {
        let them = person(&format!("p{i}"));
        add_entity(&mut index, &them, EntityOrigin::FaceCluster);
        index.entities.get_mut(&them.id).unwrap().display_label = (*other).into();
        named.insert(them.id.clone());
    }
    for (i, (source, name)) in documents.iter().enumerate() {
        let holder = doc_subject(&format!("d{i}"));
        add_entity(&mut index, &holder, EntityOrigin::Documentary);
        field(&mut index, source, &holder, "name", name, "holder");
        named.insert(holder.id.clone());
    }
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(me.clone()),
        named_subject_ids: named,
        status: "ready".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    run(&mut index, &[]);
    index
        .evidence
        .values()
        .filter_map(|row| match &row.feature {
            EvidenceFeature::LiteralField {
                literal, subject, ..
            } if subject == &me => Some(literal.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn every_word_of_the_typed_name_and_its_accents_decide_the_owners_documents() {
    // A short given name counts: "Jo Smith" is not "Karen Smith".
    assert!(owner_fields("Jo Smith", &[], &[("letter", "Karen Smith")]).is_empty());
    // Accents are folded: the card prints the name without them.
    assert_eq!(
        owner_fields("José García", &[], &[("card", "JOSE GARCIA")]),
        BTreeSet::from(["JOSE GARCIA".to_string()])
    );
    // A one-word typed name on two different names with the same documents:
    // no guess.
    let two = [("a", "Sam Lee"), ("b", "Sam Ray")];
    assert!(owner_fields("Sam", &[], &two).is_empty());
    // A document under another named person's name is theirs, even when the
    // owner typed no name.
    let theirs = [("a", "Jordan Lee"), ("b", "Jordan Lee")];
    assert!(owner_fields("You", &["Jordan Lee"], &theirs).is_empty());
    assert_eq!(
        owner_fields("You", &[], &theirs),
        BTreeSet::from(["Jordan Lee".to_string()])
    );
}

#[test]
fn a_home_split_by_gps_jitter_outranks_a_busier_office_and_exif_local_time_is_used() {
    let mut index = empty();
    let me = person("me");
    add_entity(&mut index, &me, EntityOrigin::FaceCluster);
    let days = |month: u32| (1..=28).map(move |d| format!("2025-{month:02}-{d:02}"));
    // Home, split across two sites about 300 m apart by GPS jitter: evenings,
    // given only as the camera's EXIF local time (no UTC offset).
    for (n, day) in days(6).step_by(7).chain(days(7).step_by(7)).enumerate() {
        let id = format!("home{n}");
        let gps = if n % 2 == 0 {
            [10.0, 0.0]
        } else {
            [10.0027, 0.0]
        };
        source(&mut index, &id, &day, Some(gps));
        index.sources.get_mut(&id).unwrap().metadata.add(
            "exif",
            "capture_local",
            format!("{day}T21:00:00"),
        );
    }
    // Office, 3 km away: more days than either half of home, all weekday noon.
    let weekdays = [
        "2025-06-02",
        "2025-06-03",
        "2025-06-04",
        "2025-06-05",
        "2025-06-06",
        "2025-06-09",
    ];
    for (n, day) in weekdays.into_iter().enumerate() {
        let id = format!("work{n}");
        source(&mut index, &id, day, Some([10.03, 0.0]));
        index.sources.get_mut(&id).unwrap().capture_utc = Some(format!("{day}T12:00:00Z"));
    }
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(me.clone()),
        named_subject_ids: BTreeSet::new(),
        status: "ready".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    let predictions = run(&mut index, &[]);
    let place = |predicate: Predicate| {
        let p = predictions
            .iter()
            .filter(|p| p.domain == "places")
            .find(|p| {
                p.candidates
                    .iter()
                    .any(|c| c.predicate == predicate && c.leading)
            })
            .unwrap_or_else(|| panic!("missing {predicate:?}"));
        index.entities[&p.subjects[1].id].display_label.clone()
    };
    // Home and work are named after their nearest town, like visited places.
    let near = |lat: f64| library_atlas::localities::resolve(lat, 0.0).unwrap().label;
    assert_eq!(place(Predicate::LivesAt), near(10.0));
    assert_eq!(place(Predicate::WorksAtSite), near(10.03));
    assert!(place(Predicate::LivesAt).starts_with("Near "));
}

#[test]
fn numeric_document_dates_read_day_first_unless_only_month_first_is_valid() {
    assert_eq!(ymd("05/08/1990"), Some((1990, 8, 5)));
    assert_eq!(ymd("25-12-2001"), Some((2001, 12, 25)));
    assert_eq!(ymd("12/25/2001"), Some((2001, 12, 25)));
    assert_eq!(ymd("1.2.2020"), Some((2020, 2, 1)));
    assert_eq!(ymd("जन्म तिथि/DOB: 05/08/1990"), Some((1990, 8, 5)));
    assert_eq!(ymd("2020-01-31"), Some((2020, 1, 31)));
    assert_eq!(ymd("31/31/2020"), None);
    assert_eq!(ymd("01/04/2019 - 31/03/2020"), None);
    assert_eq!(ymd("Issued 12/03/2015 valid till 11/03/2025"), None);
    assert_eq!(ymd("12/05/2079 BS"), None);
    assert_eq!(ymd("15/09/1445"), None);
    assert_eq!(ymd("05/08/90"), None);
}

#[test]
fn dates_written_in_other_scripts_digits_are_read() {
    // Full-width digits with CJK markers.
    assert_eq!(ymd("１９９０年２月１日"), Some((1990, 2, 1)));
    // Devanagari digits.
    assert_eq!(ymd("०५/०८/१९९०"), Some((1990, 8, 5)));
    // Arabic-Indic and Extended Arabic-Indic digits.
    assert_eq!(ymd("١٢/٠٣/١٩٨٥"), Some((1985, 3, 12)));
    assert_eq!(ymd("۱۲/۰۳/۱۹۸۵"), Some((1985, 3, 12)));
    // Bengali digits.
    assert_eq!(ymd("০১-০২-১৯৯০"), Some((1990, 2, 1)));
    // Digits in a written-month date.
    assert_eq!(ymd("١٢ March ١٩٨٥"), Some((1985, 3, 12)));
}

#[test]
fn year_first_numeric_dates_are_read_year_month_day() {
    for text in [
        "1990.02.01",
        "1990. 2. 1.",
        "1990.02.01.",
        "1990/02/01",
        "1990-2-1",
        "1990 / 02 / 01",
    ] {
        assert_eq!(ymd(text), Some((1990, 2, 1)), "{text}");
    }
    // Month first never applies to a year written first.
    assert!(matches!(
        parse_date_in("1990.02.01", true),
        DateValue::Day {
            year: 1990,
            month: 2,
            day: 1,
            ..
        }
    ));
    assert_eq!(ymd("1990.13.01"), None);
    assert_eq!(ymd("2990.02.01"), None);
    assert_eq!(ymd("01.02.1990."), Some((1990, 2, 1)));
}

#[test]
fn upper_case_turkish_month_names_are_read() {
    for (text, month) in [
        ("01 OCAK 1990", 1),
        ("01 ŞUBAT 1990", 2),
        ("01 NİSAN 1990", 4),
        ("01 MAYIS 1990", 5),
        ("01 HAZİRAN 1990", 6),
        ("01 AĞUSTOS 1990", 8),
        ("01 EYLÜL 1990", 9),
        ("01 EKİM 1990", 10),
        ("12 KASIM 1990", 11),
        ("01 ARALIK 1990", 12),
        ("01 Eylul 1990", 9),
        ("01 DÉCEMBRE 1990", 12),
    ] {
        assert!(
            matches!(ymd(text), Some((1990, m, _)) if m == month),
            "{text}"
        );
    }
    assert_eq!(ymd("12 KASIM 1985"), Some((1985, 11, 12)));
}

#[test]
fn bilingual_month_words_are_one_month() {
    assert_eq!(ymd("15 MAR/MARS 1990"), Some((1990, 3, 15)));
    assert_eq!(ymd("01 FEB/FÉV 1990"), Some((1990, 2, 1)));
    assert_eq!(ymd("01 DEC/DÉC 1990"), Some((1990, 12, 1)));
    // The second half is not a month this reader knows: the first decides.
    assert_eq!(ymd("01 JUN/XYZ 1990"), Some((1990, 6, 1)));
    // Two different months are not one date.
    assert_eq!(ymd("01 MAR/APR 1990"), None);
    // Slashes as plain separators still work.
    assert_eq!(ymd("15/MAR/1990"), Some((1990, 3, 15)));
}

#[test]
fn an_id_in_ascii_and_devanagari_digits_is_one_number_and_short_ids_stay_apart() {
    let mut index = empty();
    let p = person("holder");
    add_entity(&mut index, &p, EntityOrigin::Documentary);
    field(&mut index, "a", &p, "identifier_value", "123456", "holder");
    field(&mut index, "b", &p, "identifier_value", "१२३४५६", "holder");
    // Five-character numbers one character apart are two numbers.
    field(&mut index, "c", &p, "identifier_value", "AB123", "holder");
    field(&mut index, "d", &p, "identifier_value", "AB124", "holder");
    let predictions = run(&mut index, &[]);
    let identifiers: Vec<_> = predictions
        .iter()
        .filter(|p| p.semantic_slot.starts_with("identifier_value/"))
        .collect();
    assert_eq!(identifiers.len(), 3, "{identifiers:#?}");
    let both = identifiers
        .iter()
        .find(|p| p.semantic_slot == identifier_slot("123456"))
        .unwrap();
    assert_eq!(both.candidates.len(), 2);
    for key in ["AB123", "AB124"] {
        assert!(
            identifiers
                .iter()
                .any(|p| p.semantic_slot == identifier_slot(key))
        );
    }
    // The number itself is never in a slot.
    assert!(
        identifiers
            .iter()
            .all(|p| !p.semantic_slot.contains("123") && p.semantic_slot.len() == 29)
    );
}

#[test]
fn two_major_events_are_two_findings_each_with_its_own_reason() {
    let mut index = empty();
    let me = person("me");
    let (alex, sam) = (person("alex"), person("sam"));
    for p in [&me, &alex, &sam] {
        add_entity(&mut index, p, EntityOrigin::FaceCluster);
    }
    // Two photos a day on ordinary days through 2020.
    let start = chrono::NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
    for n in 0..120 {
        let day = (start + chrono::Duration::days(n * 3)).to_string();
        for k in 0..2 {
            source(&mut index, &format!("day{n}-{k}"), &day, None);
        }
    }
    // Two big days far apart, with both close people in photos of each.
    let mut together = BTreeSet::new();
    for (tag, day, photos) in [("a", "2020-03-14", 300), ("b", "2020-09-20", 200)] {
        for k in 0..photos {
            let id = format!("event-{tag}-{k}");
            source(&mut index, &id, day, None);
            if k < 3 {
                together.insert(id);
            }
        }
    }
    for p in [&me, &alex, &sam] {
        index.appearances.insert(p.id.clone(), together.clone());
    }
    // A screenshot and a later photo on the first big day, both sorting
    // first: the screenshot is never counted, so never cited, and a photo of
    // the close people is cited before one of no one.
    source(&mut index, "0-screenshot", "2020-03-14", None);
    index.sources.get_mut("0-screenshot").unwrap().origin = "possible_screenshot".into();
    source(&mut index, "1-nobody", "2020-03-14", None);
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(me.clone()),
        named_subject_ids: BTreeSet::from([alex.id.clone(), sam.id.clone()]),
        status: "ready".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    let predictions = run(&mut index, &[]);
    let mut events: Vec<_> = predictions
        .iter()
        .filter(|p| p.semantic_slot.starts_with("major_event/"))
        .collect();
    events.sort_by(|a, b| a.semantic_slot.cmp(&b.semantic_slot));
    assert_eq!(events.len(), 2, "{events:#?}");
    assert_eq!(events[0].semantic_slot, "major_event/2020-03-14");
    assert_eq!(events[1].semantic_slot, "major_event/2020-09-20");
    let cited = index
        .evidence
        .values()
        .filter(|row| matches!(&row.feature, EvidenceFeature::Date { role, .. } if role == "major_event"))
        .flat_map(|row| row.root_sources.iter().cloned())
        .collect::<BTreeSet<_>>();
    assert!(!cited.contains("0-screenshot"), "{cited:?}");
    assert!(!cited.contains("1-nobody"), "{cited:?}");
    assert!(cited.contains("event-a-0"), "{cited:?}");
    for (event, photos) in events.iter().zip(["301 photos", "200 photos"]) {
        assert_eq!(event.candidates.len(), 1);
        assert!(event.detail.contains(photos), "{}", event.detail);
        assert_eq!(event.detail.matches("busiest stretches").count(), 1);
        assert!(
            event.wording.starts_with("Major event"),
            "{}",
            event.wording
        );
        assert!(!event.wording.to_lowercase().contains("wedding"));
    }
}

#[test]
fn a_printed_period_that_ends_before_it_starts_is_dropped_not_fatal() {
    let mut index = empty();
    let p = person("holder");
    add_entity(&mut index, &p, EntityOrigin::Documentary);
    field(
        &mut index,
        "renewal",
        &p,
        "documentary_address",
        "14 Fictional Lane",
        "holder",
    );
    // A misread pair: the end is printed (or read) before the start.
    date(&mut index, "renewal", &p, "effective_start", "2021-12-31");
    date(&mut index, "renewal", &p, "effective_end", "2020-01-01");
    let predictions = run(&mut index, &[]);
    let address = predictions
        .iter()
        .find(|p| p.semantic_slot == "documentary_address")
        .expect("the finding survives without its dates");
    assert_eq!(address.period.effective.start, None);
    assert_eq!(address.period.effective.end, None);
}

#[test]
fn a_two_digit_year_is_read_in_its_century() {
    assert_eq!(
        parse_date_literal("12-Mar-85"),
        parse_date_literal("1985-03-12")
    );
    assert_eq!(
        parse_date_literal("12 Mar 05"),
        parse_date_literal("2005-03-12")
    );
    // Year first with two digits is as likely day first: not read as a day.
    assert_ne!(
        parse_date_literal("05/06/03"),
        parse_date_literal("2005-06-03")
    );
}

#[test]
fn spellings_of_one_name_nested_in_each_other_are_one_owner() {
    let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<BTreeSet<_>>();
    // A fuller and a shorter spelling of the same person both hold the owner's
    // documents, where they once tied and neither did.
    assert_eq!(
        owner_fields(
            "Alex",
            &[],
            &[("a", "ALEX JAMES MORGAN"), ("b", "ALEX MORGAN")]
        ),
        set(&["ALEX JAMES MORGAN", "ALEX MORGAN"])
    );
    // Word order and accents are the same name.
    assert_eq!(
        owner_fields("Alex", &[], &[("a", "MORGAN ALEX"), ("b", "Álex Morgan")]),
        set(&["MORGAN ALEX", "Álex Morgan"])
    );
}

#[test]
fn me_titles_and_initials_in_the_typed_name_are_not_name_words() {
    let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<BTreeSet<_>>();
    for typed in [
        "Alex (me)",
        "Dr. Alex Morgan",
        "Mrs Alex Morgan",
        "Alex Morgan, myself",
    ] {
        assert_eq!(
            owner_fields(typed, &[], &[("a", "ALEX MORGAN")]),
            set(&["ALEX MORGAN"]),
            "{typed}"
        );
    }
    // An initial needs a word starting with it.
    assert_eq!(
        owner_fields("Alex J. Morgan", &[], &[("a", "ALEX JAMES MORGAN")]),
        set(&["ALEX JAMES MORGAN"])
    );
    assert!(owner_fields("Alex J. Morgan", &[], &[("a", "ALEX KIM MORGAN")]).is_empty());
    // An initial and a surname are not the surname alone.
    let relative = [
        ("a", "Pat Morgan"),
        ("b", "Pat Morgan"),
        ("c", "Pat Morgan"),
    ];
    assert!(owner_fields("A. Morgan", &[], &relative).is_empty());
    // "Me" alone is no name: the most frequent holder rule applies.
    let docs = [("a", "Jordan Lee"), ("b", "Jordan Lee")];
    assert_eq!(owner_fields("Me", &[], &docs), set(&["Jordan Lee"]));
    assert!(owner_fields("Me", &[], &docs[..1]).is_empty());
}

#[test]
fn more_documents_of_a_fuller_name_count_with_one_of_the_exact_name() {
    let mut docs = vec![("slip", "Sam")];
    for source in ["a", "b", "c", "d", "e"] {
        docs.push((source, "Sam Lee"));
    }
    assert_eq!(
        owner_fields("Sam", &[], &docs),
        BTreeSet::from(["Sam".to_string(), "Sam Lee".to_string()])
    );
}

#[test]
fn a_relative_named_within_the_owners_name_does_not_hide_the_owners_card() {
    let docs = [("a", "ALEX JAMES MORGAN"), ("b", "Alex Morgan")];
    assert_eq!(
        owner_fields("Alex James Morgan", &["Alex Morgan"], &docs),
        BTreeSet::from(["ALEX JAMES MORGAN".to_string()])
    );
    // The other way round, the relative's fuller name stays theirs.
    let docs = [("a", "Alex Morgan"), ("b", "Alex Morgan")];
    assert!(owner_fields("Alex", &["Alex Morgan"], &docs).is_empty());
}

#[test]
fn two_fuller_names_need_twice_the_documents_to_be_the_owners() {
    let names = |docs: &[(&str, &str)]| owner_fields("Alex", &[], docs);
    // Twice the documents: the leading person is the owner.
    assert_eq!(
        names(&[
            ("a", "Alex Morgan"),
            ("b", "Alex Morgan"),
            ("c", "Alex Lee")
        ]),
        BTreeSet::from(["Alex Morgan".to_string()])
    );
    // Close counts: no guess.
    assert!(
        names(&[
            ("a", "Alex Morgan"),
            ("b", "Alex Morgan"),
            ("c", "Alex Morgan"),
            ("d", "Alex Lee"),
            ("e", "Alex Lee"),
        ])
        .is_empty()
    );
    // Unclear between them, a document with exactly the typed name stays.
    assert_eq!(
        names(&[("a", "Alex"), ("b", "Alex Morgan"), ("c", "Alex Lee")]),
        BTreeSet::from(["Alex".to_string()])
    );
}

#[test]
fn uncertain_personal_fields_need_an_independent_reliable_reading() {
    for (slot, value) in [
        ("date_of_birth", "1985-03-09"),
        ("identifier_value", "X1234567"),
    ] {
        let mut index = empty();
        let who = person("Alex");
        add_entity(&mut index, &who, EntityOrigin::Documentary);
        for (source, uncertain) in [("photo", true), ("copy", false), ("independent", false)] {
            let id = field(&mut index, source, &who, slot, value, "holder");
            let mut r = index.evidence.remove(&id).unwrap();
            if uncertain {
                r.transcription = TranscriptionQuality::UncertainOcr;
            }
            if source == "copy" {
                r.copy_units = BTreeSet::from(["copy/photo".into()]);
            }
            index.insert(r).unwrap();
            let mut full = index.clone();
            let mut question = run(&mut full, &[])
                .into_iter()
                .find(|p| p.semantic_slot.starts_with(slot))
                .unwrap();
            for c in &mut question.candidates {
                c.assessment = Assessment::Supported;
                c.model_preference = Some(true);
            }
            relationships::rank(&mut question, &full.evidence).unwrap();
            assert_eq!(
                question.candidates.iter().any(|c| c.leading),
                source == "independent",
                "{slot} at {source}"
            );
        }
    }
}

#[test]
fn a_recorded_date_from_a_guessed_document_is_worded_as_probably_yours() {
    let mut index = empty();
    let me = person("me");
    add_entity(&mut index, &me, EntityOrigin::FaceCluster);
    index.entities.get_mut("me").unwrap().display_label = "Alex Morgan".into();
    let holder = doc_subject("d1");
    add_entity(&mut index, &holder, EntityOrigin::Documentary);
    field(
        &mut index,
        "certificate",
        &holder,
        "name",
        "Alex Morgan",
        "holder",
    );
    for (role, value) in [
        ("wedding_date", "2010-05-08"),
        ("date_of_birth", "1985-03-09"),
    ] {
        field(&mut index, "certificate", &holder, role, value, "holder");
    }
    index.scope = Some(scope::DossierScope {
        version: "fixture".into(),
        owner: Some(me.clone()),
        named_subject_ids: BTreeSet::from(["d1".to_string()]),
        status: "ready".into(),
        owner_source_ids: BTreeSet::new(),
        owner_document_source_ids: BTreeSet::new(),
        relevant_source_ids: BTreeSet::new(),
    });
    let mut disputed = index.clone();
    field(
        &mut disputed,
        "certificate",
        &holder,
        "date_of_birth",
        "1986-08-01",
        "holder",
    );
    field(
        &mut disputed,
        "certificate",
        &holder,
        "identifier_value",
        "X1234567",
        "holder",
    );
    let uncertain = run(&mut disputed, &[]);
    let owner_dates = uncertain
        .iter()
        .find(|p| p.subjects.contains(&me) && p.semantic_slot == "date_of_birth")
        .unwrap();
    assert!(owner_dates.wording.contains("unresolved"));
    assert!(owner_dates.candidates.iter().all(|c| !c.leading));
    assert!(!uncertain.iter().any(|p| p.subjects.contains(&me)
        && (p.semantic_slot.starts_with("identifier_value")
            || p.wording.contains("Probably your"))));
    let predictions = run(&mut index, &[]);
    for (predicate, label) in [
        (Predicate::WeddingDate, "2010-05-08"),
        (Predicate::DateOfBirth, "1985-03-09"),
    ] {
        let owners: Vec<_> = predictions
            .iter()
            .filter(|p| p.subjects.first() == Some(&me))
            .filter(|p| {
                p.candidates
                    .iter()
                    .any(|c| c.predicate == predicate && c.leading)
            })
            .collect();
        assert!(!owners.is_empty(), "{predicate:?}: {predictions:#?}");
        for p in owners {
            assert!(p.wording.contains(label), "{}", p.wording);
            assert!(p.wording.ends_with("(probably yours)"), "{}", p.wording);
            if predicate == Predicate::WeddingDate {
                // The document's own field label, not an inferred event.
                assert!(
                    p.wording.starts_with("Recorded wedding date"),
                    "{}",
                    p.wording
                );
            }
        }
    }
}

#[test]
fn spellings_every_tied_fuller_name_contains_stay_the_owners() {
    // One fuller name and a misread of it tie; the plainer spelling both
    // contain is the owner's either way.
    let mut docs = vec![("j", "ALEX JAMES MORGAN"), ("k", "ALEX JAMFS MORGAN")];
    for source in ["a", "b", "c", "d", "e", "f"] {
        docs.push((source, "ALEX MORGAN"));
    }
    assert_eq!(
        owner_fields("Alex", &[], &docs),
        BTreeSet::from(["ALEX MORGAN".to_string()])
    );
}

#[test]
fn given_names_are_name_words_and_a_title_with_a_surname_is_no_name() {
    let docs = [("a", "KEN TANAKA"), ("b", "KEN TANAKA")];
    // "Yo" is a given name beside a surname, not a self-reference.
    assert!(owner_fields("Yo Tanaka", &[], &docs).is_empty());
    assert_eq!(
        owner_fields("Yo Tanaka", &[], &[("a", "YO TANAKA")]),
        BTreeSet::from(["YO TANAKA".to_string()])
    );
    // A title and a surname name a family.
    let morgans = [("a", "PAT MORGAN"), ("b", "PAT MORGAN")];
    assert!(owner_fields("Mrs Morgan", &[], &morgans).is_empty());
    // A lone word typed first may be a given name.
    assert_eq!(
        owner_fields("Morgan", &[], &[("a", "MORGAN LEE")]),
        BTreeSet::from(["MORGAN LEE".to_string()])
    );
    // "Yo" alone is still the owner referring to themselves.
    let lees = [("a", "Jordan Lee"), ("b", "Jordan Lee")];
    assert_eq!(
        owner_fields("Yo", &[], &lees),
        BTreeSet::from(["Jordan Lee".to_string()])
    );
}

#[test]
fn a_relative_named_by_given_name_keeps_their_documents_from_an_unnamed_owner() {
    let docs = [("a", "Jordan Lee"), ("b", "Jordan Lee")];
    assert!(owner_fields("Me", &["Jordan"], &docs).is_empty());
    assert_eq!(
        owner_fields("Me", &["Robin"], &docs),
        BTreeSet::from(["Jordan Lee".to_string()])
    );
}
