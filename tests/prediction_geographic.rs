use library_atlas::{
    maps::{MapCardState, Viewport},
    model::{Asset, Metadata},
    prediction::{geographic, index::EvidenceIndex, *},
    store::Store,
};
use std::collections::BTreeMap;

fn source(id: &str, lat: f64, lon: f64, day: Option<&str>) -> Asset {
    let mut metadata = Metadata::default();
    metadata.add("fictional:gps", "gps", serde_json::json!([lat, lon]));
    Asset {
        id: id.into(),
        kind: "still".into(),
        copies: vec![],
        metadata,
        capture_day: day.map(str::to_owned),
        capture_utc: None,
        date_conflict: false,
        gps: Some([lat, lon]),
        gps_conflict: false,
        origin: "camera".into(),
    }
}
fn make_index(sources: Vec<Asset>) -> EvidenceIndex {
    EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        settled_holders: Default::default(),
        schema_version: "dossier-evidence-index-v1".into(),
        revision: String::new(),
        entities: BTreeMap::new(),
        evidence: BTreeMap::new(),
        sources: sources.into_iter().map(|a| (a.id.clone(), a)).collect(),
        providers: BTreeMap::new(),
    }
}

#[test]
fn geographic_augmentation_is_read_only_and_unknown_accuracy_stays_unknown() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut asset = source("source-a", 42.123456789, 8.123456789, None);
    asset.metadata.add(
        "fictional:agreement",
        "gps_resolution",
        serde_json::json!({"diameter_km":0.12}),
    );
    let mut index = make_index(vec![asset]);
    let projection = geographic::augment(&store, &mut index).unwrap();
    assert_eq!(projection.sites.len(), 1);
    let site = &projection.sites[0];
    assert_eq!(site.extent.measured_accuracy_m, None);
    assert_eq!(site.observations[0].source_agreement_m, Some(120.));
    assert_eq!(site.extent.coordinate.unwrap().latitude_deg, 42.123456789);
    assert!(site.extent.geometry.is_empty());
    assert!(Viewport::fit(&site.extent).unwrap().is_some());
    assert!(
        store
            .get("geographic_projection_current")
            .unwrap()
            .is_none()
    );
    assert!(index.evidence.values().any(|e|matches!(&e.feature,EvidenceFeature::Context{feature:ContextFeature::GeographicRecurrence,subjects,..} if subjects[0]==site.subject)));
}

#[test]
fn documentary_venue_names_do_not_name_the_place_where_the_document_was_photographed() {
    use std::collections::BTreeSet;
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut index = make_index(vec![source(
        "document-at-home",
        42.,
        8.,
        Some("2020-01-01"),
    )]);
    index
        .insert(EvidenceRecord {
            id: String::new(),
            feature: EvidenceFeature::LiteralField {
                field: "venue_name".into(),
                literal: "Remote Conference Venue".into(),
                normalized: None,
                subject: SubjectRef {
                    kind: SubjectKind::Person,
                    id: "document-holder".into(),
                    generation: "documentary-v1".into(),
                    membership_revision: None,
                },
                document_role: "ticket_holder".into(),
            },
            producer_version: "fictional-document".into(),
            sources: vec![SourceRegion {
                source_id: "document-at-home".into(),
                region_id: None,
                bbox: None,
                utf8_span: None,
            }],
            root_sources: BTreeSet::from(["document-at-home".into()]),
            copy_units: BTreeSet::from(["document-at-home".into()]),
            episode_units: BTreeSet::from(["capture-at-home".into()]),
            dependencies: BTreeSet::new(),
            binding: BindingReliability::SourceBound,
            transcription: TranscriptionQuality::LiteralSource,
            observed: Period::default(),
        })
        .unwrap();
    let projection = geographic::augment(&store, &mut index).unwrap();
    assert_eq!(projection.sites.len(), 1);
    assert!(projection.sites[0].source_name.is_none());
    assert_ne!(projection.sites[0].display_label, "Remote Conference Venue");
}

#[test]
fn stable_sites_survive_anchor_changes_and_splits_keep_unique_successors() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let packs = root.path().join("packs");
    let original = vec![
        source("a", 42., 8., Some("2020-01-01")),
        source("b", 42., 8., Some("2020-01-02")),
        source("c", 42., 8., Some("2020-01-03")),
    ];
    let mut index = make_index(original.clone());
    let before = geographic::augment(&store, &mut index).unwrap();
    let plan = geographic::prepare_plan(&store, &index, &[], &packs, None).unwrap();
    assert!(
        geographic::ready_cards(&store, &plan)
            .unwrap()
            .iter()
            .all(|c| c.state == MapCardState::MissingPack)
    );
    let mut expanded = original.clone();
    expanded.push(source("000-new-anchor", 42., 8., Some("2019-01-01")));
    let mut expanded = make_index(expanded);
    let next = geographic::augment(&store, &mut expanded).unwrap();
    assert_eq!(next.sites[0].subject.id, before.sites[0].subject.id);
    let mut split = original;
    split[0] = source("a", 42.02, 8., Some("2020-01-01"));
    let mut split = make_index(split);
    let after = geographic::augment(&store, &mut split).unwrap();
    assert_eq!(after.sites.len(), 2);
    assert_ne!(after.sites[0].subject.id, after.sites[1].subject.id);
    assert!(
        after
            .sites
            .iter()
            .any(|s| s.subject.id == before.sites[0].subject.id)
    );
    assert!(!after.lineage.is_empty());
}

#[test]
fn changing_renderer_preparation_creates_new_bindings_without_editing_old_cards() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let packs = root.path().join("packs");
    let mut index = make_index(vec![source("a", 42., 8., Some("2020-01-01"))]);
    geographic::augment(&store, &mut index).unwrap();
    let before = geographic::prepare_plan(&store, &index, &[], &packs, None).unwrap();
    let worker = library_atlas::maps::MapRenderer {
        path: root.path().join("not-dispatched"),
        sha256: "a".repeat(64),
        version: library_atlas::maps::RENDERER_VERSION.into(),
    };
    let after = geographic::prepare_plan(&store, &index, &[], &packs, Some(&worker)).unwrap();
    assert_ne!(before.queue_id, after.queue_id);
    assert_eq!(
        geographic::ready_cards(&store, &before).unwrap()[0].state,
        MapCardState::MissingPack
    );
    assert_eq!(
        geographic::ready_cards(&store, &after).unwrap()[0].state,
        MapCardState::MissingPack
    );
}

#[test]
fn numeric_projection_replay_preserves_immutable_bytes_and_current_mapping() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let packs = root.path().join("packs");
    // Public fictional numeric-cycle fixture, unrelated to any library location.
    let index = make_index(vec![source(
        "fictional-cycle",
        5.904_683_541_031_949e-251,
        8.,
        Some("2020-01-01"),
    )]);
    let first = geographic::prepare_plan(&store, &index, &[], &packs, None).unwrap();
    let key = format!(
        "geographic_projection_revision:{}",
        first.geography_revision
    );
    let original = store.get(&key).unwrap().unwrap();
    let saved: geographic::GeographicProjection = serde_json::from_str(&original).unwrap();
    assert_ne!(original, serde_json::to_string(&saved).unwrap());
    let saved_fingerprint = fingerprint(&saved).unwrap();
    for _ in 0..3 {
        let replay = geographic::prepare_plan(&store, &index, &[], &packs, None).unwrap();
        assert_eq!(replay.geography_revision, first.geography_revision);
        assert_eq!(replay.target_fingerprint, first.target_fingerprint);
        assert_eq!(replay.queue_id, first.queue_id);
        assert_eq!(store.get(&key).unwrap().as_deref(), Some(original.as_str()));
        let current = store.get("geographic_projection_current").unwrap().unwrap();
        assert_eq!(current, original);
        let current: geographic::GeographicProjection = serde_json::from_str(&current).unwrap();
        assert_eq!(fingerprint(&current).unwrap(), saved_fingerprint);
    }
}

#[test]
fn geographic_replay_rejects_changed_or_incompletely_represented_immutable_rows() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let packs = root.path().join("packs");
    let index = make_index(vec![source("fictional-site", 42., 8., None)]);
    let plan = geographic::prepare_plan(&store, &index, &[], &packs, None).unwrap();
    let key = format!("geographic_projection_revision:{}", plan.geography_revision);
    let original = store.get(&key).unwrap().unwrap();
    let value: serde_json::Value = serde_json::from_str(&original).unwrap();
    let typed: geographic::GeographicProjection = serde_json::from_str(&original).unwrap();
    for mutation in [
        "label",
        "dangling_observation",
        "out_of_range_coordinate",
        "missing_coordinate_field",
        "missing_optional_field",
        "unknown_nested_field",
        "wrong_revision",
        "wrong_schema",
    ] {
        let mut changed = value.clone();
        match mutation {
            "label" => changed["sites"][0]["display_label"] = "Different place".into(),
            "dangling_observation" => {
                changed["sites"][0]["observations"][0]["source_id"] = "absent-source".into();
            }
            "out_of_range_coordinate" => {
                changed["sites"][0]["observations"][0]["coordinate"]["latitude_deg"] = 999.0.into();
            }
            "missing_coordinate_field" => {
                changed["sites"][0]["observations"][0]["coordinate"]
                    .as_object_mut()
                    .unwrap()
                    .remove("latitude_deg");
            }
            "missing_optional_field" => {
                changed["sites"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("source_name");
                // Option decoding alone silently fills this missing field. The
                // complete raw/typed comparison must still reject the body.
                let decoded: geographic::GeographicProjection =
                    serde_json::from_value(changed.clone()).unwrap();
                assert_eq!(fingerprint(&decoded).unwrap(), fingerprint(&typed).unwrap());
                assert_ne!(
                    fingerprint(&changed).unwrap(),
                    fingerprint(&decoded).unwrap()
                );
            }
            "unknown_nested_field" => {
                changed["sites"][0]["extent"]["unrepresented"] = true.into();
            }
            "wrong_revision" => changed["revision"] = "0".repeat(64).into(),
            "wrong_schema" => changed["schema_version"] = "physical-sites-unknown".into(),
            _ => unreachable!(),
        }
        let malformed = serde_json::to_string(&changed).unwrap();
        store.write(|tx| tx.set(&key, &malformed)).unwrap();
        let error = geographic::prepare_plan(&store, &index, &[], &packs, None).unwrap_err();
        if mutation == "missing_optional_field" {
            assert!(error.to_string().contains("unrepresented fields"));
        }
        assert_eq!(
            store.get(&key).unwrap().as_deref(),
            Some(malformed.as_str())
        );
        assert_eq!(
            store
                .get("geographic_projection_current")
                .unwrap()
                .as_deref(),
            Some(original.as_str())
        );
    }
}

#[test]
fn a_removed_provider_label_reverts_to_the_source_label() {
    use library_atlas::maps::{FeatureKind, Geometry, PlaceCandidate};
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut index = make_index(vec![source("fixture-gps", 42., 8., None)]);
    let mut prior = geographic::augment(&store, &mut index).unwrap();
    let original_label = prior.sites[0].display_label.clone();
    let site = &mut prior.sites[0];
    let marker = site.extent.coordinate.unwrap();
    let selected = PlaceCandidate {
        pack_id: "old-provided-pack".into(),
        manifest_hash: "a".repeat(64),
        feature_id: "old-provider-feature".into(),
        name: "Old Provider Name".into(),
        kind: FeatureKind::Neighborhood,
        geometry: Geometry::Point(marker.geojson()),
        distance_m: Some(0.),
        contained: true,
        name_matches: false,
        rank: 2,
    };
    site.pack_set_hash = Some("old-pack-set".into());
    site.display_label = selected.name.clone();
    site.resolved_geometry = Some(selected.geometry.clone());
    site.resolution.lookup_complete = true;
    site.resolution.candidates = vec![selected.clone()];
    site.resolution.selected = Some(selected);
    site.mapping_revision = fingerprint(&(
        &site.subject,
        &site.input_hash,
        &site.pack_set_hash,
        &site.resolution,
        &site.resolved_geometry,
    ))
    .unwrap();
    prior.revision = fingerprint(&(
        &prior.schema_version,
        &prior.sites,
        &prior.lineage,
        prior.lookup_deferred,
    ))
    .unwrap();
    let saved_bytes = serde_json::to_string(&prior).unwrap();
    let old_revision = format!("geographic_projection_revision:{}", prior.revision);
    store
        .write(|tx| {
            tx.set("geographic_projection_current", &saved_bytes)?;
            tx.set(&old_revision, &saved_bytes)
        })
        .unwrap();

    let plan =
        geographic::prepare_plan(&store, &index, &[], &root.path().join("empty-packs"), None)
            .unwrap();
    assert_ne!(plan.geography_revision, prior.revision);
    let updated = geographic::augment(&store, &mut index).unwrap();
    let site = &updated.sites[0];
    assert!(site.resolution.selected.is_none());
    assert_eq!(site.resolved_geometry, None);
    assert_eq!(site.display_label, original_label);
    assert_eq!(
        index.entities[&site.subject.id].display_label,
        original_label
    );
    assert_eq!(store.get(&old_revision).unwrap().unwrap(), saved_bytes);
}

#[test]
fn text_safe_map_target_limit_keeps_a_deterministic_subset() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let mut index = make_index(vec![source("template", 42., 8., None)]);
    let mut projection = geographic::augment(&store, &mut index).unwrap();
    let template = projection.sites.pop().unwrap();
    projection.sites = (0..10_001)
        .rev()
        .map(|n| {
            let mut site = template.clone();
            site.subject.id = format!("fictional-sites-{n:05}");
            site
        })
        .collect();
    let targets = geographic::map_targets(&index, &[], &projection).unwrap();
    assert_eq!(targets.len(), 10_000);
    assert_eq!(targets.first().unwrap().id, "site/fictional-sites-00000");
    assert_eq!(targets.last().unwrap().id, "site/fictional-sites-09999");
    assert_eq!(
        projection.sites.len(),
        10_001,
        "Geographic evidence is still available"
    );
}
