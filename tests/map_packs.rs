use library_atlas::{maps::*, model::digest, store::Store};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path, sync::atomic::AtomicBool};

fn point(lat: f64, lon: f64) -> Coordinate {
    Coordinate {
        latitude_deg: lat,
        longitude_deg: lon,
    }
}
fn pack_source(root: &Path) -> std::path::PathBuf {
    let p = root.join("source");
    fs::create_dir(&p).unwrap();
    let features = [
        MapFeature {
            id: "street-a".into(),
            kind: FeatureKind::Street,
            names: BTreeMap::from([
                ("name".into(), "Original name".into()),
                ("name:en".into(), "Example Road".into()),
            ]),
            geometry: Geometry::LineString(vec![[8., 41.99], [8., 42.01]]),
        },
        MapFeature {
            id: "building-a".into(),
            kind: FeatureKind::Building,
            names: BTreeMap::from([("name".into(), "Example Office".into())]),
            geometry: Geometry::Polygon(vec![vec![
                [7.9995, 41.9995],
                [8.0005, 41.9995],
                [8.0005, 42.0005],
                [7.9995, 42.0005],
                [7.9995, 41.9995],
            ]]),
        },
        MapFeature {
            id: "building-b".into(),
            kind: FeatureKind::Building,
            names: BTreeMap::from([("name".into(), "Nearby Office".into())]),
            geometry: Geometry::Polygon(vec![vec![
                [8.0007, 41.9995],
                [8.0017, 41.9995],
                [8.0017, 42.0005],
                [8.0007, 42.0005],
                [8.0007, 41.9995],
            ]]),
        },
    ];
    fs::write(
        p.join("features.geojsonl"),
        features
            .iter()
            .map(|f| serde_json::to_string(f).unwrap() + "\n")
            .collect::<String>(),
    )
    .unwrap();
    fs::write(
        p.join("style.json"),
        include_str!("../contracts/map-pack-v1.style.json"),
    )
    .unwrap();
    fs::write(
        p.join("font.ttf"),
        b"fictional-font-not-for-native-rendering",
    )
    .unwrap();
    fs::write(p.join("LICENSE.txt"), b"Fictional engineering fixture").unwrap();
    let files = [
        ("features.geojsonl", "features"),
        ("style.json", "style"),
        ("font.ttf", "font"),
        ("LICENSE.txt", "license"),
    ]
    .into_iter()
    .map(|(path, role)| PackFile {
        path: path.into(),
        role: role.into(),
        bytes: fs::metadata(p.join(path)).unwrap().len(),
        sha256: sha256_file(&p.join(path)).unwrap(),
    })
    .collect();
    let manifest = PackManifest {
        schema_version: PACK_SCHEMA.into(),
        pack_id: "fictional".into(),
        revision: "v1".into(),
        producer: "fixture".into(),
        coverage: GeoBounds {
            west: 7.,
            south: 41.,
            east: 9.,
            north: 43.,
        },
        feature_coverage: BTreeMap::from([("street".into(), "fictional".into())]),
        sources: vec![PackSource {
            url: "fictional:no-download".into(),
            release: "fixture-v1".into(),
            sha256: digest(b"fictional"),
            license: "fixture".into(),
            attribution: "Fictional engineering fixture".into(),
        }],
        files,
        font_postscript_name: "FixtureFont".into(),
    };
    fs::write(
        p.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    p
}
#[test]
fn local_pack_hashes_paths_and_spatial_precision_are_enforced() {
    let tmp = tempfile::tempdir().unwrap();
    let source = pack_source(tmp.path());
    let root = tmp.path().join("packs");
    let installed = install_pack(&source, &root).unwrap();
    assert_eq!(installed_packs(&root).unwrap().len(), 1);
    assert_eq!(
        install_pack(&source, &root).unwrap().manifest_hash,
        installed.manifest_hash
    );
    let start = std::time::Instant::now();
    assert!(
        installed
            .features_until(
                installed.manifest.coverage,
                10,
                start,
                &AtomicBool::new(false)
            )
            .is_err()
    );
    assert!(
        installed
            .features_until(
                installed.manifest.coverage,
                10,
                start + std::time::Duration::from_secs(10),
                &AtomicBool::new(true)
            )
            .is_err()
    );
    assert!(start.elapsed() < std::time::Duration::from_millis(500));
    let q = PlaceQuery {
        coordinate: Some(point(42., 8.)),
        measured_accuracy_m: None,
        capture_spread_m: None,
        source_name: None,
    };
    let broad = resolve(&root, &q).unwrap();
    assert_eq!(broad.precision, "street");
    assert_eq!(broad.selected.unwrap().name, "Example Road");
    let exact = resolve(
        &root,
        &PlaceQuery {
            measured_accuracy_m: Some(5.),
            source_name: Some("Example Office".into()),
            ..q.clone()
        },
    )
    .unwrap();
    assert_eq!(exact.precision, "building");
    let broad_spread = resolve(
        &root,
        &PlaceQuery {
            capture_spread_m: Some(500.),
            ..q.clone()
        },
    )
    .unwrap();
    assert_eq!(broad_spread.precision, "unresolved");
    let uncertain = resolve(
        &root,
        &PlaceQuery {
            measured_accuracy_m: Some(500.),
            source_name: Some("Example Office".into()),
            ..q
        },
    )
    .unwrap();
    assert_eq!(uncertain.precision, "unresolved");
    assert!(!uncertain.candidates.is_empty());
    fs::write(installed.directory.join("style.json"), b"changed").unwrap();
    assert!(installed_packs(&root).is_err());
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    manifest["files"][0]["path"] = json!("../escape");
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    assert!(install_pack(&source, &root).is_err());
}

#[test]
fn equally_supported_same_name_sites_remain_ambiguous() {
    let tmp = tempfile::tempdir().unwrap();
    let source = pack_source(tmp.path());
    let file = source.join("features.geojsonl");
    let mut features: Vec<MapFeature> = fs::read_to_string(&file)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let mut duplicate = features[1].clone();
    duplicate.id = "another-same-name-site".into();
    features.push(duplicate);
    fs::write(
        &file,
        features
            .iter()
            .map(|f| serde_json::to_string(f).unwrap() + "\n")
            .collect::<String>(),
    )
    .unwrap();
    let manifest_path = source.join("manifest.json");
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest.files[0].bytes = fs::metadata(&file).unwrap().len();
    manifest.files[0].sha256 = sha256_file(&file).unwrap();
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let root = tmp.path().join("packs");
    install_pack(&source, &root).unwrap();
    let resolution = resolve(
        &root,
        &PlaceQuery {
            coordinate: Some(point(42., 8.)),
            measured_accuracy_m: Some(5.),
            capture_spread_m: None,
            source_name: Some("Example Office".into()),
        },
    )
    .unwrap();
    assert!(resolution.selected.is_none());
    assert_eq!(
        resolution
            .candidates
            .iter()
            .filter(|c| c.name_matches && c.contained)
            .count(),
        2
    );
}

#[test]
fn overlapping_regional_packs_count_an_identical_tile_fragment_once() {
    let tmp = tempfile::tempdir().unwrap();
    let source = pack_source(tmp.path());
    let packs = tmp.path().join("packs");
    let manifest_path = source.join("manifest.json");
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest.producer = regional::PRODUCER.into();
    manifest.sources[0].release = regional::source_pin().dataset_version;
    let install = |manifest: &mut PackManifest, id: &str| {
        manifest.pack_id = id.into();
        let sha = digest(id.as_bytes());
        manifest.sources[0].url = format!("urn:atlas:pmtiles-tile-manifest:sha256:{sha}");
        manifest.sources[0].sha256 = sha;
        fs::write(&manifest_path, serde_json::to_vec(manifest).unwrap()).unwrap();
        install_pack(&source, &packs).unwrap()
    };
    let left = install(&mut manifest, "overlap-left");
    let right = install(&mut manifest, "overlap-right");
    let query = PlaceQuery {
        coordinate: Some(point(42., 8.)),
        measured_accuracy_m: Some(5.),
        capture_spread_m: None,
        source_name: Some("Example Office".into()),
    };
    let resolution = resolve_in(&[left.clone(), right.clone()], &query).unwrap();
    assert_eq!(resolution.schema_version, PLACE_RESOLUTION_VERSION);
    assert_eq!(resolution.selected.unwrap().feature_id, "building-a");
    assert_eq!(
        resolution
            .candidates
            .iter()
            .filter(|c| c.name_matches && c.contained)
            .count(),
        1
    );

    let path = source.join("features.geojsonl");
    let mut features: Vec<MapFeature> = fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let Geometry::Polygon(rings) = &mut features[1].geometry else {
        panic!("expected office polygon");
    };
    rings[0][1][0] += 0.0001;
    let encoded = features
        .iter()
        .map(|f| serde_json::to_string(f).unwrap() + "\n")
        .collect::<String>();
    fs::write(&path, encoded.as_bytes()).unwrap();
    manifest.files[0].bytes = encoded.len() as u64;
    manifest.files[0].sha256 = digest(encoded.as_bytes());
    let other = install(&mut manifest, "different-fragment");
    let resolution = resolve_in(&[left, right, other], &query).unwrap();
    assert!(resolution.selected.is_none());
    assert_eq!(
        resolution
            .candidates
            .iter()
            .filter(|c| c.name_matches && c.contained)
            .count(),
        2
    );
}

#[test]
fn truncated_place_candidates_never_select_an_apparently_unique_winner() {
    let legacy = json!({"schema_version":"place-resolution-v1","precision":"unresolved","selected":null,"candidates":[],"coverage":"unavailable","reason":"old saved mapping"});
    let decoded: PlaceResolution = serde_json::from_value(legacy.clone()).unwrap();
    assert!(!decoded.lookup_complete);
    assert_eq!(serde_json::to_value(decoded).unwrap(), legacy);
    let tmp = tempfile::tempdir().unwrap();
    let source = pack_source(tmp.path());
    let file = source.join("features.geojsonl");
    let mut body = fs::read_to_string(&file).unwrap();
    for n in 0..64 {
        body.push_str(
            &(serde_json::to_string(&MapFeature {
                id: format!("nearby-street-{n}"),
                kind: FeatureKind::Street,
                names: BTreeMap::from([("name".into(), format!("Other Street {n}"))]),
                geometry: Geometry::LineString(vec![[8.00001, 41.99], [8.00001, 42.01]]),
            })
            .unwrap()
                + "\n"),
        );
    }
    fs::write(&file, body).unwrap();
    let manifest_path = source.join("manifest.json");
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest.files[0].bytes = fs::metadata(&file).unwrap().len();
    manifest.files[0].sha256 = sha256_file(&file).unwrap();
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let root = tmp.path().join("packs");
    install_pack(&source, &root).unwrap();
    let result = resolve(
        &root,
        &PlaceQuery {
            coordinate: Some(point(42., 8.)),
            measured_accuracy_m: Some(5.),
            capture_spread_m: None,
            source_name: Some("Example Office".into()),
        },
    )
    .unwrap();
    assert_eq!(result.candidates.len(), 64);
    assert!(result.candidates.iter().any(|c| c.rank == 4));
    assert_eq!(result.coverage, "partial");
    assert!(!result.lookup_complete);
    assert!(result.selected.is_none());
}

#[test]
fn geographic_lookup_retries_a_restored_pack_without_changing_its_pin() {
    use library_atlas::{
        model::{Asset, Metadata},
        prediction::{geographic, index::EvidenceIndex},
    };
    let tmp = tempfile::tempdir().unwrap();
    let source = pack_source(tmp.path());
    let packs = tmp.path().join("packs");
    let installed = install_pack(&source, &packs).unwrap();
    let font = installed.directory.join("font.ttf");
    let original = fs::read(&font).unwrap();
    fs::write(&font, b"damaged fixture font").unwrap();
    let store = Store::open(&tmp.path().join("run")).unwrap();
    let mut index = EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        schema_version: "dossier-evidence-index-v1".into(),
        revision: String::new(),
        entities: BTreeMap::new(),
        evidence: BTreeMap::new(),
        sources: BTreeMap::from([(
            "source-a".into(),
            Asset {
                id: "source-a".into(),
                kind: "still".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some("2020-01-01".into()),
                capture_utc: None,
                date_conflict: false,
                gps: Some([42., 8.]),
                gps_conflict: false,
                origin: "camera".into(),
            },
        )]),
        providers: BTreeMap::new(),
    };
    geographic::prepare_plan(&store, &index, &[], &packs, None).unwrap();
    let failed = geographic::augment(&store, &mut index).unwrap();
    assert!(!failed.sites[0].resolution.lookup_complete);
    assert!(failed.sites[0].resolution.selected.is_none());
    let pin = failed.sites[0].pack_set_hash.clone();
    fs::write(font, original).unwrap();
    geographic::prepare_plan(&store, &index, &[], &packs, None).unwrap();
    let recovered = geographic::augment(&store, &mut index).unwrap();
    assert_eq!(recovered.sites[0].pack_set_hash, pin);
    assert!(recovered.sites[0].resolution.lookup_complete);
    assert_eq!(recovered.sites[0].resolution.precision, "street");
}

#[test]
fn framing_preserves_precision_aspect_and_short_dateline_arc() {
    let extent = SpatialExtent {
        coordinate: Some(point(42., 8.)),
        ..Default::default()
    };
    let viewport = Viewport::fit(&extent).unwrap().unwrap();
    assert_eq!(extent.measured_accuracy_m, None);
    assert!((viewport.mercator_width_m * 42f64.to_radians().cos() - 1000.).abs() < 0.1);
    assert!((viewport.mercator_width_m / viewport.mercator_height_m - 360. / 224.).abs() < 1e-8);
    let uncertain = Viewport::fit(&SpatialExtent {
        measured_accuracy_m: Some(1_000.),
        ..extent.clone()
    })
    .unwrap()
    .unwrap();
    assert!(uncertain.mercator_height_m * 42f64.to_radians().cos() >= 2_800.);
    let dateline = Viewport::fit(&SpatialExtent {
        geometry: vec![point(10., 179.99), point(10., -179.99)],
        ..Default::default()
    })
    .unwrap()
    .unwrap();
    assert!(dateline.bounds.west > dateline.bounds.east);
    assert!(dateline.mercator_width_m < 4000.);
    assert!(
        Viewport::fit(&SpatialExtent {
            coordinate: Some(point(100., 8.)),
            ..Default::default()
        })
        .is_err()
    );
    assert!(Viewport::fit(&SpatialExtent::default()).unwrap().is_none());
    let region = Viewport::fit(&SpatialExtent {
        geometry: GeoBounds {
            west: 7.9,
            south: 41.9,
            east: 8.1,
            north: 42.1,
        }
        .corners(),
        ..Default::default()
    })
    .unwrap()
    .unwrap();
    assert!(region.bounds.south < 41.9 && region.bounds.north > 42.1);
}

#[test]
fn viewport_domain_fixtures_and_polygon_holes_preserve_evidence_extent() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../contracts/map-pack-v1.viewports.json")).unwrap();
    assert_eq!(fixture["schema_version"], VIEWPORT_POLICY);
    for row in fixture["fixtures"].as_array().unwrap() {
        let extent: SpatialExtent = serde_json::from_value(row["extent"].clone()).unwrap();
        let camera = Viewport::fit(&extent).unwrap().unwrap();
        assert_eq!(
            camera.bounds.west > camera.bounds.east,
            row["crosses_antimeridian"].as_bool().unwrap(),
            "{}",
            row["name"]
        );
        for p in extent.geometry.iter().chain(extent.coordinate.iter()) {
            assert!(
                camera.bounds.contains(*p),
                "{} cropped evidence",
                row["name"]
            );
        }
        assert_eq!(extent.measured_accuracy_m, None);
    }
    let polygon = Geometry::Polygon(vec![
        vec![
            [7.99, 41.99],
            [8.01, 41.99],
            [8.01, 42.01],
            [7.99, 42.01],
            [7.99, 41.99],
        ],
        vec![
            [7.999, 41.999],
            [8.001, 41.999],
            [8.001, 42.001],
            [7.999, 42.001],
            [7.999, 41.999],
        ],
    ]);
    polygon.validate().unwrap();
    assert!(!polygon.contains(point(42., 8.)));
    assert!(polygon.contains(point(42.005, 8.)));
    assert!(polygon.distance_m(point(42., 8.)) > 50.);
    assert!(
        Viewport::fit(&SpatialExtent {
            coordinate: Some(point(89., 8.)),
            ..Default::default()
        })
        .is_err()
    );
    assert!(point(f64::NAN, 8.).validate().is_err());
}

#[cfg(unix)]
fn mock_renderer(path: &Path) -> MapRenderer {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path,r#"#!/usr/bin/env python3
import json,struct,zlib,sys,pathlib
r=json.loads(pathlib.Path(sys.argv[1]).read_text());p=pathlib.Path(r['output_directory'])
def chunk(kind,data):return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data)&0xffffffff)
for scale in (1,2):
 w,h=360*scale,224*scale
 image=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',w,h,8,2,0,0,0))+chunk(b'IDAT',zlib.compress((b'\x00'+b'\xaa\xbb\xcc'*w)*h))+chunk(b'IEND',b'')
 (p/('map-%dx.png'%scale)).write_bytes(image)
(p/'result.json').write_text(json.dumps({'schema_version':'atlas-map-render-v1','render_input_hash':r['render_input_hash']}))
"#).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    MapRenderer::open(path).unwrap()
}
fn targets(n: usize) -> Vec<MapTarget> {
    (0..n)
        .map(|i| MapTarget {
            id: format!("finding-{i}"),
            site_id: format!("site-{i}"),
            extent: SpatialExtent {
                coordinate: Some(point(42. + i as f64 * 0.001, 8.)),
                ..Default::default()
            },
        })
        .collect()
}
#[test]
#[cfg(unix)]
fn durable_map_queue_reuses_successes_and_keeps_publications_separate() {
    let tmp = tempfile::tempdir().unwrap();
    let source = pack_source(tmp.path());
    let packs = tmp.path().join("packs");
    install_pack(&source, &packs).unwrap();
    let store = Store::open(&tmp.path().join("run")).unwrap();
    let worker = mock_renderer(&tmp.path().join("renderer.py"));
    let cancelled = AtomicBool::new(false);
    plan_maps(&store, "pub-a", &targets(14), &packs, Some(&worker)).unwrap();
    bind_map_publication(&store, "pub-a", "initial").unwrap();
    let resumed = plan_maps(&store, "pub-a", &targets(14), &packs, Some(&worker)).unwrap();
    assert_eq!(resumed.pending, 14);
    let mut changed = targets(14);
    changed[0].extent.coordinate = Some(point(42.01, 8.));
    assert!(plan_maps(&store, "pub-a", &changed, &packs, Some(&worker)).is_err());
    let first = prepare_maps(&store, "pub-a", &packs, &worker, false, &cancelled).unwrap();
    assert_eq!(
        first.terminal,
        12,
        "{:?}",
        map_cards(&store, "pub-a")
            .unwrap()
            .iter()
            .map(|c| (&c.state, &c.reason))
            .collect::<Vec<_>>()
    );
    assert_eq!(first.pending, 2);
    let second = prepare_maps(&store, "pub-a", &packs, &worker, false, &cancelled).unwrap();
    assert_eq!(second.state, MapWorkState::Complete);
    let before = map_cards(&store, "pub-a").unwrap();
    assert!(before.iter().all(|c| c.state == MapCardState::Ready));
    let remaining = second.remaining_ms;
    let replay = plan_maps(&store, "pub-a", &targets(14), &packs, Some(&worker)).unwrap();
    assert_eq!((replay.terminal, replay.remaining_ms), (14, remaining));
    let unchanged = prepare_maps(&store, "pub-a", &packs, &worker, false, &cancelled).unwrap();
    assert_eq!(unchanged.remaining_ms, remaining);
    plan_maps(&store, "pub-b", &targets(14), &packs, Some(&worker)).unwrap();
    let reused = prepare_maps(&store, "pub-b", &packs, &worker, false, &cancelled).unwrap();
    assert_eq!(reused.remaining_ms, remaining);
    assert!(plan_maps(&store, "pub-a", &targets(1), &packs, Some(&worker)).is_err());
    assert!(prepare_maps(&store, "pub-a", &packs, &worker, true, &cancelled).is_err());
    record_map_publication(&store, "pub-map-new").unwrap();
    assert_eq!(
        map_work_status(&store, "pub-a")
            .unwrap()
            .latest_map_publication_id
            .as_deref(),
        Some("pub-map-new")
    );
    assert!(store.root.join(&before[0].artifacts[0].path).exists());
    let pack = installed_packs(&packs).unwrap().remove(0);
    let lease = pack.lease().unwrap();
    assert!(remove_pack(&packs, &pack.manifest_hash).is_err());
    drop(lease);
    remove_pack(&packs, &pack.manifest_hash).unwrap();
    assert_eq!(
        map_cards(&store, "pub-a").unwrap()[0].state,
        MapCardState::Ready
    );
    fs::write(store.root.join(&before[0].artifacts[0].path), b"corrupt").unwrap();
    assert_eq!(
        map_cards(&store, "pub-a").unwrap()[0].state,
        MapCardState::RenderFailed
    );
    install_pack(&source, &packs).unwrap();
    let repaired = prepare_maps(&store, "pub-a", &packs, &worker, true, &cancelled).unwrap();
    assert_eq!(repaired.state, MapWorkState::Complete);
    let replacements = map_cards(&store, "pub-a").unwrap();
    assert_eq!(replacements[0].state, MapCardState::Ready);
    assert_ne!(
        replacements[0].artifacts[0].path,
        before[0].artifacts[0].path
    );
    assert_eq!(
        fs::read(store.root.join(&before[0].artifacts[0].path)).unwrap(),
        b"corrupt"
    );
}
#[test]
#[cfg(unix)]
fn legacy_geographic_queue_reuses_bound_jobs_even_if_card_display_changed() {
    use library_atlas::prediction::{fingerprint, geographic};
    let tmp = tempfile::tempdir().unwrap();
    let packs = tmp.path().join("packs");
    let pack = install_pack(&pack_source(tmp.path()), &packs).unwrap();
    let store = Store::open(&tmp.path().join("run")).unwrap();
    let worker = mock_renderer(&tmp.path().join("renderer.py"));
    let inputs = targets(1);
    // Reproduce the ID saved before the per-publication input digest existed.
    let hash = fingerprint(&(
        geographic::VERSION,
        &inputs,
        fingerprint(&[pack.manifest_hash]).unwrap(),
        Some((&worker.sha256, &worker.version)),
    ))
    .unwrap();
    let id = format!("geographic-maps-{hash}");
    plan_maps(&store, &id, &inputs, &packs, Some(&worker)).unwrap();
    let before = map_cards(&store, &id).unwrap()[0].render_input_hash.clone();
    store
        .write(|tx| {
            let body: String = tx.query_row(
                "SELECT body FROM derived_plans WHERE kind='map-work-v1'",
                [],
                |r| r.get(0),
            )?;
            let mut queue: serde_json::Value = serde_json::from_str(&body)?;
            queue.as_object_mut().unwrap().remove("plan_inputs");
            queue["publications"][&id][0]["reason"] = json!("Saved queue");
            queue["remaining_ms"] = json!(280000);
            tx.execute(
                "UPDATE derived_plans SET body=? WHERE kind='map-work-v1'",
                [queue.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    let mut changed = inputs.clone();
    changed[0].extent.coordinate = Some(point(42.01, 8.0));
    assert!(plan_maps(&store, &id, &changed, &packs, Some(&worker)).is_err());
    let resumed = plan_maps(&store, &id, &inputs, &packs, Some(&worker)).unwrap();
    assert_eq!((resumed.pending, resumed.remaining_ms), (1, 280000));
    assert_eq!(map_cards(&store, &id).unwrap()[0].render_input_hash, before);
    assert_eq!(
        prepare_maps(&store, &id, &packs, &worker, false, &AtomicBool::new(false))
            .unwrap()
            .state,
        MapWorkState::Complete
    );
}

#[test]
#[cfg(unix)]
fn interrupted_reserved_attempt_is_charged_and_pause_requires_resume() {
    let tmp = tempfile::tempdir().unwrap();
    let source = pack_source(tmp.path());
    let packs = tmp.path().join("packs");
    install_pack(&source, &packs).unwrap();
    let store = Store::open(&tmp.path().join("run")).unwrap();
    let worker = mock_renderer(&tmp.path().join("renderer.py"));
    plan_maps(&store, "pub", &targets(1), &packs, Some(&worker)).unwrap();
    store
        .write(|w| {
            let body: String = w.query_row(
                "SELECT body FROM derived_plans WHERE kind='map-work-v1'",
                [],
                |r| r.get(0),
            )?;
            let mut q: serde_json::Value = serde_json::from_str(&body)?;
            q["remaining_ms"] = json!(290000);
            let job = q["jobs"]
                .as_object_mut()
                .unwrap()
                .values_mut()
                .next()
                .unwrap();
            job["state"] = json!("running");
            job["reserved_ms"] = json!(10000);
            job["attempts"] = json!(1);
            w.execute(
                "UPDATE derived_plans SET body=? WHERE kind='map-work-v1'",
                [q.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    pause_maps(&store).unwrap();
    let paused = prepare_maps(
        &store,
        "pub",
        &packs,
        &worker,
        false,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(paused.state, MapWorkState::Paused);
    assert_eq!(paused.remaining_ms, 290000);
    resume_maps(&store).unwrap();
    let done = prepare_maps(
        &store,
        "pub",
        &packs,
        &worker,
        false,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(done.state, MapWorkState::Complete);
    assert!(done.remaining_ms < 290000);
}
#[test]
fn unavailable_maps_preserve_text_targets_without_charging_inference() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("run")).unwrap();
    let packs = tmp.path().join("empty");
    let mut t = targets(1);
    t.push(MapTarget {
        id: "documentary-address".into(),
        site_id: "unresolved".into(),
        extent: SpatialExtent::default(),
    });
    plan_maps(&store, "pub", &t, &packs, None).unwrap();
    let cards = map_cards(&store, "pub").unwrap();
    assert_eq!(cards[0].state, MapCardState::MissingPack);
    assert_eq!(cards[1].state, MapCardState::MissingGeometry);
    assert_eq!(map_work_status(&store, "pub").unwrap().remaining_ms, 300000);
}

#[test]
#[cfg(unix)]
fn cli_drains_bounded_checkpoints_and_binds_committed_revisions() {
    use clap::Parser;
    #[derive(Parser)]
    struct Args {
        #[command(subcommand)]
        action: cli::MapCommand,
    }
    let args = Args::try_parse_from(["atlas", "prepare-publication-maps", "original"]).unwrap();
    assert!(matches!(
        args.action,
        cli::MapCommand::PrepareMapWork { .. }
    ));
    // "Retry map" passes the model so a renamed place rewrites the profile;
    // the worker and the model come together.
    let args = Args::try_parse_from([
        "atlas",
        "prepare-publication-maps",
        "original",
        "--inference-worker",
        "/fictional/inference",
        "--model",
        "/fictional/model",
    ])
    .unwrap();
    assert!(matches!(
        args.action,
        cli::MapCommand::PrepareMapWork {
            inference_worker: Some(_),
            model: Some(_),
            ..
        }
    ));
    assert!(
        Args::try_parse_from([
            "atlas",
            "prepare-publication-maps",
            "original",
            "--model",
            "/fictional/model",
        ])
        .is_err()
    );
    assert!(
        Args::try_parse_from(["atlas", "map-work-status", "original"])
            .unwrap()
            .action
            .read_only()
    );
    let tmp = tempfile::tempdir().unwrap();
    let packs = tmp.path().join("packs");
    install_pack(&pack_source(tmp.path()), &packs).unwrap();
    let worker = mock_renderer(&tmp.path().join("renderer.py"));
    let store = Store::open(&tmp.path().join("run")).unwrap();
    plan_maps(&store, "original", &targets(13), &packs, Some(&worker)).unwrap();
    let mut checkpoints = 0;
    let result = cli::execute_with_checkpoint(
        &store,
        cli::MapCommand::PrepareMapWork {
            publication: Some("original".into()),
            publication_id: None,
            packs: Some(packs),
            map_worker: Some(worker.path),
            prepare_regions: false,
            resume: false,
            new_allowance: false,
            inference_worker: None,
            model: None,
        },
        |planned, status, cards| {
            assert_eq!(planned, "original");
            checkpoints += 1;
            assert_eq!(
                cards
                    .iter()
                    .filter(|c| c.state == MapCardState::Ready)
                    .count(),
                status.terminal
            );
            Ok(Some(format!("committed-{checkpoints}")))
        },
    )
    .unwrap();
    assert_eq!(checkpoints, 2);
    assert_eq!(result["state"], "complete");
    assert_eq!(result["latest_map_publication_id"], "committed-2");
    assert_eq!(map_cards(&store, "committed-2").unwrap().len(), 13);
}

#[test]
#[cfg(unix)]
fn replacement_publication_does_not_retry_obsolete_worker_jobs() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let packs = tmp.path().join("packs");
    install_pack(&pack_source(tmp.path()), &packs).unwrap();
    let path = tmp.path().join("worker.py");
    fs::write(&path, "#!/usr/bin/env python3\nraise SystemExit(1)\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let old = MapRenderer::open(&path).unwrap();
    let store = Store::open(&tmp.path().join("run")).unwrap();
    plan_maps(&store, "old", &targets(1), &packs, Some(&old)).unwrap();
    assert_eq!(
        prepare_maps(&store, "old", &packs, &old, false, &AtomicBool::new(false))
            .unwrap()
            .state,
        MapWorkState::Exhausted
    );
    let new = mock_renderer(&path);
    plan_maps(&store, "new", &targets(1), &packs, Some(&new)).unwrap();
    let result = prepare_maps(&store, "new", &packs, &new, false, &AtomicBool::new(false)).unwrap();
    assert_eq!(result.state, MapWorkState::Complete);
    assert_eq!(result.terminal, 1);
    assert_eq!(
        map_work_status(&store, "old").unwrap().state,
        MapWorkState::Exhausted
    );
}

#[test]
#[ignore = "requires explicitly prepared public pack and native worker; no private photo inputs"]
fn prepared_public_pack_native_acceptance() {
    let source = std::env::var_os("ATLAS_MAP_PACK_SOURCE").expect("ATLAS_MAP_PACK_SOURCE");
    let root = std::env::var_os("ATLAS_MAP_ACCEPTANCE_ROOT").expect("ATLAS_MAP_ACCEPTANCE_ROOT");
    let root = std::path::PathBuf::from(root);
    fs::create_dir_all(&root).unwrap();
    let pack = install_pack(Path::new(&source), &root.join("packs")).unwrap();
    let worker = MapRenderer::open(Path::new(
        &std::env::var_os("ATLAS_MAP_WORKER").expect("ATLAS_MAP_WORKER"),
    ))
    .unwrap();
    let store = Store::open(&root.join(format!("run-{}", &worker.sha256[..12]))).unwrap();
    let t = vec![MapTarget {
        id: "public-map-urban".into(),
        site_id: "public-example-mumbai".into(),
        extent: SpatialExtent {
            coordinate: Some(point(18.922, 72.834)),
            ..Default::default()
        },
    }];
    plan_maps(
        &store,
        "public-geographic-fixture",
        &t,
        &root.join("packs"),
        Some(&worker),
    )
    .unwrap();
    let status = prepare_maps(
        &store,
        "public-geographic-fixture",
        &root.join("packs"),
        &worker,
        false,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(status.state, MapWorkState::Complete);
    let cards = map_cards(&store, "public-geographic-fixture").unwrap();
    assert_eq!(cards[0].state, MapCardState::Ready, "{:?}", cards[0].reason);
    assert_eq!(cards[0].artifacts.len(), 2);
    fs::write(root.join(format!("map-engineering-result-{}.json",&worker.sha256[..12])),serde_json::to_vec_pretty(&json!({"status":status,"cards":cards,"manifest_hash":pack.manifest_hash,"run_root":store.root,"quality_gate":"not_evaluated"})).unwrap()).unwrap();
}

#[test]
fn limited_install_checks_cancellation_deadline_and_index_growth_before_promotion() {
    use std::time::{Duration, Instant};
    let tmp = tempfile::tempdir().unwrap();
    let source = pack_source(tmp.path());
    let root = tmp.path().join("limited-packs");
    let cancelled = AtomicBool::new(true);
    assert!(
        install_pack_limited(
            &source,
            &root,
            2 * 1024 * 1024,
            Instant::now() + Duration::from_secs(10),
            &cancelled
        )
        .unwrap_err()
        .to_string()
        .contains("cancelled")
    );
    assert!(!root.exists());
    let cancelled = AtomicBool::new(false);
    assert!(
        install_pack_limited(
            &source,
            &root,
            2 * 1024 * 1024,
            Instant::now() - Duration::from_secs(1),
            &cancelled
        )
        .unwrap_err()
        .to_string()
        .contains("deadline")
    );
    assert!(!root.exists());
    let features: String = (0..500)
        .map(|i| {
            serde_json::to_string(&MapFeature {
                id: format!("bounded-point-{i}"),
                kind: FeatureKind::Place,
                names: BTreeMap::from([(
                    "name".into(),
                    format!("Fictional place {i} {}", "a".repeat(450)),
                )]),
                geometry: Geometry::Point([8., 42.]),
            })
            .unwrap()
                + "\n"
        })
        .collect();
    fs::write(source.join("features.geojsonl"), features).unwrap();
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    let feature = manifest
        .files
        .iter_mut()
        .find(|f| f.role == "features")
        .unwrap();
    feature.bytes = fs::metadata(source.join(&feature.path)).unwrap().len();
    feature.sha256 = sha256_file(&source.join(&feature.path)).unwrap();
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let quota = manifest.files.iter().map(|f| f.bytes).sum::<u64>()
        + serde_json::to_vec_pretty(&manifest).unwrap().len() as u64
        + 16 * 1024
        + 64 * 1024;
    // Resources fit, but the generated index cannot. SQLite must stop growth
    // while writing rather than install first and report the overrun afterward.
    assert!(
        install_pack_limited(
            &source,
            &root,
            quota,
            Instant::now() + Duration::from_secs(10),
            &cancelled
        )
        .is_err()
    );
    assert!(installed_packs(&root).unwrap().is_empty());
    assert_eq!(fs::read_dir(root.join(".quarantine")).unwrap().count(), 0);
    let installed = install_pack_limited(
        &source,
        &root,
        2 * 1024 * 1024,
        Instant::now() + Duration::from_secs(10),
        &cancelled,
    )
    .unwrap();
    let bytes: u64 = fs::read_dir(&installed.directory)
        .unwrap()
        .map(|p| p.unwrap().metadata().unwrap().len())
        .sum();
    assert!(bytes <= 2 * 1024 * 1024);
    let again = install_pack_limited(
        &source,
        &root,
        2 * 1024 * 1024,
        Instant::now() + Duration::from_secs(10),
        &cancelled,
    )
    .unwrap();
    assert_eq!(again.manifest_hash, installed.manifest_hash);
    assert_eq!(again.index_sha256, installed.index_sha256);
}

#[test]
fn stopping_regional_preparation_before_any_render_queue_reports_a_durable_pause() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let result =
        library_atlas::maps::pause_map_preparation(&store, "historical-text-dossier").unwrap();
    assert_eq!(result.state, MapWorkState::Paused);
    assert_eq!(result.pending, 0);
    assert_eq!(result.terminal, 0);
    assert_eq!(result.allowance_generation, 0);
    assert!(map_work_status(&store, "historical-text-dossier").is_err());
    let current = plan_maps(
        &store,
        "replacement-map-plan",
        &[],
        &root.path().join("packs"),
        None,
    )
    .unwrap();
    assert_eq!(current.state, MapWorkState::Paused);
    resume_maps(&store).unwrap();
    assert_eq!(
        map_work_status(&store, "replacement-map-plan")
            .unwrap()
            .state,
        MapWorkState::Complete
    );
}

#[test]
fn the_area_is_the_nearest_neighbourhood_that_is_not_a_housing_estate() {
    let tmp = tempfile::tempdir().unwrap();
    let source = pack_source(tmp.path());
    let file = source.join("features.geojsonl");
    let mut features: Vec<MapFeature> = fs::read_to_string(&file)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let area = |id: &str, name: &str, lat: f64| MapFeature {
        id: id.into(),
        kind: FeatureKind::Neighborhood,
        names: BTreeMap::from([("name".into(), name.into())]),
        geometry: Geometry::Point([8., lat]),
    };
    // A district 600 m north, a housing estate 300 m south mapped as a
    // neighbourhood (its towers carry its name), and a district 2.2 km off.
    features.extend([
        area("fernhill", "Fernhill", 42.0054),
        area("estate", "Green Acres", 41.9973),
        area("farside", "Farside", 42.02),
        MapFeature {
            id: "tower".into(),
            kind: FeatureKind::Building,
            names: BTreeMap::from([("name".into(), "Green Acres Tower B".into())]),
            geometry: Geometry::Polygon(vec![vec![
                [8.0010, 41.9970],
                [8.0012, 41.9970],
                [8.0012, 41.9972],
                [8.0010, 41.9972],
                [8.0010, 41.9970],
            ]]),
        },
    ]);
    fs::write(
        &file,
        features
            .iter()
            .map(|f| serde_json::to_string(f).unwrap() + "\n")
            .collect::<String>(),
    )
    .unwrap();
    let manifest_path = source.join("manifest.json");
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest.files[0].bytes = fs::metadata(&file).unwrap().len();
    manifest.files[0].sha256 = sha256_file(&file).unwrap();
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let root = tmp.path().join("packs");
    install_pack(&source, &root).unwrap();
    let packs = installed_packs(&root).unwrap();
    assert_eq!(
        nearest_area(&packs, point(42., 8.)).as_deref(),
        Some("Fernhill")
    );
    // Beyond every district's reach, and outside the map.
    assert_eq!(nearest_area(&packs, point(42.05, 8.)), None);
    assert_eq!(nearest_area(&packs, point(10., 10.)), None);
}
