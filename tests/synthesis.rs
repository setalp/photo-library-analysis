use library_atlas::{
    model::{Asset, Metadata},
    synthesis::{self, Group},
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
fn assets() -> Vec<Asset> {
    (0..20)
        .map(|i| Asset {
            id: format!("A{i:02}"),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some(format!("{:04}-01-01", 2000 + i)),
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "fixture".into(),
        })
        .collect()
}
#[test]
fn populous_people_domain_cannot_starve_rare_documents_or_other_topics() {
    let assets = assets();
    let by_id = assets.iter().map(|a| (a.id.clone(), a)).collect();
    let mut groups: Vec<_> = (0..100)
        .map(|i| Group {
            domain: "people".into(),
            focus: format!("Recurring person {i:03}"),
            assets: assets.iter().map(|a| a.id.clone()).collect(),
            statistics: json!({}),
        })
        .collect();
    for domain in synthesis::DOMAINS.into_iter().filter(|d| *d != "people") {
        groups.push(Group {
            domain: domain.into(),
            focus: format!("Specific {domain} evidence"),
            assets: vec![assets[19].id.clone()],
            statistics: json!({}),
        });
    }
    let picked = synthesis::balanced(groups.clone(), &by_id, 12);
    assert_eq!(picked.len(), 12);
    assert_eq!(
        picked[..7]
            .iter()
            .map(|g| g.domain.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        7
    );
    assert!(
        picked
            .iter()
            .any(|g| g.domain == "documents" && g.assets == vec!["A19"])
    );
    groups.reverse();
    assert_eq!(
        picked.iter().map(|g| &g.focus).collect::<Vec<_>>(),
        synthesis::balanced(groups, &by_id, 12)
            .iter()
            .map(|g| &g.focus)
            .collect::<Vec<_>>()
    );
}
#[test]
fn example_selection_spans_time_and_prefers_uncovered_sources() {
    let assets = assets();
    let by_id = assets.iter().map(|a| (a.id.clone(), a)).collect();
    let group = Group {
        domain: "changes".into(),
        focus: "Compare".into(),
        assets: assets.iter().map(|a| a.id.clone()).collect(),
        statistics: json!({}),
    };
    let picked = synthesis::examples(&group, &by_id, &BTreeSet::new(), 8);
    assert!(picked.contains(&"A00".into()) && picked.contains(&"A19".into()));
    let used = picked.iter().cloned().collect();
    let next = synthesis::examples(&group, &by_id, &used, 8);
    assert!(next.iter().all(|id| !used.contains(id)));
}
#[test]
fn candidate_topics_include_one_off_document_facts_without_inventing_owner_links() {
    let assets = assets();
    let by_id = assets.iter().map(|a| (a.id.clone(), a)).collect();
    let sources = BTreeMap::from([
        (
            "A00".into(),
            json!({"observation":{"visible":[],"documentary":[{"subject":"Visitor","role":"Invoice","value":"120"}]},"native_fields":[],"native_ocr":[]}),
        ),
        (
            "A19".into(),
            json!({"observation":{"visible":[{"detail":"A hiking trail in a forest"}],"documentary":[]},"native_fields":[],"native_ocr":[]}),
        ),
    ]);
    let candidates = synthesis::candidates(&by_id, &sources, &[], &json!({}));
    let document = candidates.iter().find(|g| g.domain == "documents").unwrap();
    assert_eq!(document.assets, vec!["A00"]);
    assert!(candidates.iter().any(|g| g.domain == "changes"));
    assert!(!candidates.iter().any(|g| g.domain == "people"));
}
