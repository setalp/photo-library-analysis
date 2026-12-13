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
        settled_holders: Default::default(),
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
    let identifiers = predictions
        .iter()
        .find(|p| p.semantic_slot == "identifier_value")
        .unwrap();
    assert_eq!(identifiers.candidates.len(), 2);
    assert_eq!(identifiers.period.effective, Period::default());
    assert_ne!(identifiers.period.observed, Period::default());
    let dob = predictions
        .iter()
        .find(|p| p.semantic_slot == "date_of_birth")
        .unwrap();
    assert_eq!(dob.candidates.len(), 2);
    assert!(dob.wording.contains("1990-05-12") && dob.wording.contains("1991-05-12"));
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
        let projected = predictions
            .iter()
            .find(|p| p.subjects == vec![b.clone()] && p.semantic_slot == "identifier_value");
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
    add_entity(&mut index, &holder, EntityOrigin::Documentary);
    add_entity(&mut index, &other, EntityOrigin::Documentary);
    field(
        &mut index, "passport", &holder, "name", "Asha Rao", "holder",
    );
    field(
        &mut index,
        "passport",
        &holder,
        "identifier_value",
        "X1234567",
        "holder",
    );
    // As in production, each source has its own documentary holder record.
    let second = doc_subject("d3");
    add_entity(&mut index, &second, EntityOrigin::Documentary);
    field(&mut index, "licence", &second, "name", "ASHA RAO", "holder");
    field(
        &mut index,
        "ticket",
        &other,
        "name",
        "Vikram Shah",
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
            ("name", "Asha Rao"),
            ("name", "ASHA RAO"),
            ("identifier_value", "X1234567")
        ])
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
        "Vikram Shah",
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
        "2025-06-14",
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
        "2025-06-16",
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
    index.entities.get_mut("me").unwrap().display_label = "Asha Rao".into();
    let mine = doc_subject("d1");
    add_entity(&mut index, &mine, EntityOrigin::Documentary);
    field(&mut index, "passport", &mine, "name", "Asha Rao", "holder");
    let mut named = BTreeSet::from(["d1".to_string()]);
    for (i, source) in ["licence", "card", "letter"].into_iter().enumerate() {
        let theirs = doc_subject(&format!("v{i}"));
        add_entity(&mut index, &theirs, EntityOrigin::Documentary);
        field(&mut index, source, &theirs, "name", "Vikram Rao", "holder");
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
    assert_eq!(owned, BTreeSet::from(["Asha Rao"]));
}

#[test]
fn a_shared_surname_alone_or_a_settled_holder_gives_no_owner_guess() {
    let build = |documents: &[(&str, &str)], settled: &[&str]| {
        let mut index = empty();
        let me = person("me");
        add_entity(&mut index, &me, EntityOrigin::FaceCluster);
        index.entities.get_mut("me").unwrap().display_label = "Asha Rao".into();
        let mut named = BTreeSet::new();
        for (i, (source, name)) in documents.iter().enumerate() {
            let holder = doc_subject(&format!("d{i}"));
            add_entity(&mut index, &holder, EntityOrigin::Documentary);
            field(&mut index, source, &holder, "name", name, "holder");
            named.insert(holder.id.clone());
        }
        index.settled_holders = settled.iter().map(|s| s.to_string()).collect();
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
    assert!(build(&[("letter", "Suresh Rao")], &[]).is_empty());
    // The owner's full name on one document is enough.
    assert_eq!(
        build(&[("passport", "Asha Rao")], &[]),
        BTreeSet::from(["Asha Rao".to_string()])
    );
    // Three documents of one unrelated name lead without a name match...
    let spouse = [
        ("a", "Vikram Shah"),
        ("b", "Vikram Shah"),
        ("c", "Vikram Shah"),
    ];
    assert_eq!(
        build(&spouse, &[]),
        BTreeSet::from(["Vikram Shah".to_string()])
    );
    // ...unless the user assigned or rejected any one of them.
    assert!(build(&spouse, &["d1"]).is_empty());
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
    assert!(place(Predicate::LivesAt).starts_with("Location 10.00"));
    assert!(place(Predicate::WorksAtSite).starts_with("Location 10.03"));
}

#[test]
fn numeric_document_dates_read_day_first_unless_only_month_first_is_valid() {
    let ymd = |literal: &str| match parse_date_literal(literal) {
        DateValue::Day {
            year, month, day, ..
        } => Some((year, month, day)),
        _ => None,
    };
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
