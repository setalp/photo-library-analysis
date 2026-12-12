use library_atlas::prediction::{index::EvidenceIndex, relationships, *};
use std::collections::{BTreeMap, BTreeSet};

fn set(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|s| (*s).into()).collect()
}
fn person(id: &str) -> SubjectRef {
    SubjectRef {
        kind: SubjectKind::Person,
        id: id.into(),
        generation: "fictional".into(),
        membership_revision: None,
    }
}
fn statement(
    sources: &[&str],
    copies: &[&str],
    episodes: &[&str],
    polarity: Polarity,
) -> EvidenceRecord {
    let mut row = EvidenceRecord {
        id: String::new(),
        feature: EvidenceFeature::Statement {
            predicate: Predicate::ParentOf,
            subject: person("parent"),
            object: Some(person("child")),
            polarity,
            literal: "Fictional explicitly attributed parent statement".into(),
            speaker: None,
        },
        producer_version: "fictional".into(),
        sources: sources
            .iter()
            .map(|s| SourceRegion {
                source_id: (*s).into(),
                region_id: None,
                bbox: None,
                utf8_span: None,
            })
            .collect(),
        root_sources: set(sources),
        copy_units: set(copies),
        episode_units: set(episodes),
        dependencies: BTreeSet::new(),
        binding: BindingReliability::SourceBound,
        transcription: TranscriptionQuality::LiteralSource,
        observed: Period::default(),
    };
    row.id = row.content_id().unwrap();
    row
}
fn count(rows: Vec<EvidenceRecord>) -> i64 {
    let mut index = EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        settled_holders: Default::default(),
        schema_version: SCHEMA_VERSION.into(),
        revision: String::new(),
        entities: BTreeMap::new(),
        sources: BTreeMap::new(),
        providers: BTreeMap::new(),
        evidence: rows.into_iter().map(|r| (r.id.clone(), r)).collect(),
    };
    relationships::derive(&mut index, &[], "fixture")
        .unwrap()
        .iter()
        .flat_map(|p| &p.candidates)
        .find(|c| c.predicate == Predicate::ParentOf)
        .unwrap()
        .net_independent_support
}
#[test]
fn unrelated_derived_rows_do_not_collapse_independent_sources() {
    let a = statement(&["a"], &["ca"], &["ea"], Polarity::Positive);
    let b = statement(&["b"], &["cb"], &["eb"], Polarity::Positive);
    let mut combined = statement(
        &["a", "b"],
        &["ca", "cb"],
        &["ea", "eb"],
        Polarity::Positive,
    );
    combined.feature = EvidenceFeature::SourceText {
        literal: "Derived source summary".into(),
        source_kind: "fixture".into(),
    };
    combined.id = combined.content_id().unwrap();
    assert_eq!(count(vec![a, b, combined]), 2);
}
#[test]
fn derived_support_counts_union_without_counting_parents_again() {
    let a = statement(&["a"], &["ca"], &["ea"], Polarity::Positive);
    let b = statement(&["b"], &["cb"], &["eb"], Polarity::Positive);
    let combined = statement(
        &["a", "b"],
        &["ca", "cb"],
        &["ea", "eb"],
        Polarity::Positive,
    );
    assert_eq!(count(vec![a, b, combined]), 2);
}
#[test]
fn actual_copy_and_episode_links_remain_transitively_deduplicated() {
    assert_eq!(
        count(vec![
            statement(&["a"], &["shared-copy"], &["ea"], Polarity::Positive),
            statement(&["b"], &["shared-copy"], &["eb"], Polarity::Positive),
            statement(&["c"], &["cc"], &["eb"], Polarity::Positive),
            statement(&["d"], &["cd"], &["ed"], Polarity::Positive),
        ]),
        2
    );
}
#[test]
fn derived_opposition_counts_each_independent_component_once() {
    assert_eq!(
        count(vec![
            statement(&["a"], &["ca"], &["ea"], Polarity::Positive),
            statement(&["b"], &["cb"], &["eb"], Polarity::Positive),
            statement(&["c"], &["cc"], &["ec"], Polarity::Positive),
            statement(
                &["a", "b"],
                &["ca", "cb"],
                &["ea", "eb"],
                Polarity::Negative
            ),
        ]),
        1
    );
}

fn day(year: i32, month: u8, day: u8) -> DateValue {
    DateValue::Day {
        year,
        month,
        day,
        calendar: "gregorian".into(),
        source_offset: None,
    }
}
fn recency_fixture() -> (Prediction, BTreeMap<String, EvidenceRecord>) {
    let mut a = statement(&["a"], &["ca"], &["ea"], Polarity::Positive);
    a.observed = Period {
        start: Some(day(2020, 2, 1)),
        end: Some(day(2020, 2, 1)),
    };
    a.id = a.content_id().unwrap();
    let mut b = statement(&["b"], &["cb"], &["eb"], Polarity::Positive);
    if let EvidenceFeature::Statement { predicate, .. } = &mut b.feature {
        *predicate = Predicate::PartnerOf;
    }
    b.observed = Period {
        start: Some(day(2024, 2, 1)),
        end: Some(day(2024, 2, 1)),
    };
    b.id = b.content_id().unwrap();
    let mut index = EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        settled_holders: Default::default(),
        schema_version: SCHEMA_VERSION.into(),
        revision: String::new(),
        entities: BTreeMap::new(),
        sources: BTreeMap::new(),
        providers: BTreeMap::new(),
        evidence: [a, b].into_iter().map(|r| (r.id.clone(), r)).collect(),
    };
    let mut prediction = relationships::derive(&mut index, &[], "fixture")
        .unwrap()
        .remove(0);
    prediction.period.observed = Period {
        start: Some(day(2019, 1, 1)),
        end: Some(day(2025, 12, 31)),
    };
    (prediction, index.evidence)
}
fn leading(prediction: &Prediction) -> Vec<Predicate> {
    prediction
        .candidates
        .iter()
        .filter(|c| c.leading)
        .map(|c| c.predicate)
        .collect()
}
#[test]
fn observed_recency_breaks_current_role_ties_only_inside_bound_period() {
    let (mut prediction, evidence) = recency_fixture();
    relationships::rank(&mut prediction, &evidence).unwrap();
    assert_eq!(leading(&prediction), vec![Predicate::PartnerOf]);
    prediction.period.observed.end = Some(day(2022, 12, 31));
    relationships::rank(&mut prediction, &evidence).unwrap();
    assert_eq!(leading(&prediction), vec![Predicate::ParentOf]);
    prediction.period.observed = Period::default();
    relationships::rank(&mut prediction, &evidence).unwrap();
    assert_eq!(leading(&prediction), vec![Predicate::UnresolvedConnection]);
}
#[test]
fn historical_roles_and_coarse_dates_do_not_gain_invented_recency() {
    let (mut prediction, mut evidence) = recency_fixture();
    prediction.period.effective.end = Some(day(2020, 12, 31));
    relationships::rank(&mut prediction, &evidence).unwrap();
    assert_eq!(leading(&prediction), vec![Predicate::UnresolvedConnection]);
    prediction.period.effective = Period::default();
    for row in evidence.values_mut() {
        if row.root_sources.contains("a") {
            let year = DateValue::Year {
                year: 2024,
                calendar: "gregorian".into(),
            };
            row.observed = Period {
                start: Some(year.clone()),
                end: Some(year),
            };
        }
    }
    relationships::rank(&mut prediction, &evidence).unwrap();
    assert_eq!(leading(&prediction), vec![Predicate::UnresolvedConnection]);
    // A stronger tier wins even against more recent contextual support.
    prediction
        .candidates
        .iter_mut()
        .find(|c| c.predicate == Predicate::PartnerOf)
        .unwrap()
        .binding = BindingReliability::Ambiguous;
    relationships::rank(&mut prediction, &evidence).unwrap();
    assert_eq!(leading(&prediction), vec![Predicate::ParentOf]);
}
#[test]
fn examples_represent_independent_components_before_duplicate_exports() {
    let evidence: BTreeMap<_, _> = [
        statement(&["a"], &["same-copy"], &["ea"], Polarity::Positive),
        statement(&["b"], &["same-copy"], &["eb"], Polarity::Positive),
        statement(&["c"], &["cc"], &["eb"], Polarity::Positive),
        statement(&["z"], &["cz"], &["ez"], Polarity::Positive),
    ]
    .into_iter()
    .map(|r| (r.id.clone(), r))
    .collect();
    assert_eq!(
        relationships::diverse_examples(&evidence, &set(&["a", "b", "c", "z"]), 8),
        vec!["a", "z"]
    );
    assert_eq!(
        relationships::diverse_examples(&evidence, &set(&["a", "b", "c", "z"]), 1),
        vec!["a"]
    );
}
