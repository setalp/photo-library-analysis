//! Fictional receipts exercise publication recovery, not renderer correctness.
use library_atlas::{
    maps::{MapArtifact, MapCardState},
    model::{Asset, FORMAT, Inventory, Metadata, Occurrence, digest},
    prediction::{
        domains,
        persistence::{self, RecordKind},
        publication::{self, Artifact, Manifest, Publication},
        *,
    },
    store::Store,
};
use serde_json::json;
use std::{collections::BTreeSet, fs, io::Write, process::Command};

const SOURCE: &[u8] = b"fictional documentary source for map recovery";

fn persist(
    store: &Store,
    mut saved: Publication,
    change_manifest: impl FnOnce(&mut Manifest),
) -> Publication {
    saved.dossier.basis_hash = saved.dossier.fingerprint().unwrap();
    let snapshot = serde_json::to_vec(&saved.dossier).unwrap();
    saved.manifest.basis_hash = saved.dossier.basis_hash.clone();
    saved.manifest.revision = saved.dossier.basis_hash.clone();
    saved.manifest.snapshot_file = format!("dossier-{}.json", digest(&snapshot));
    saved.manifest.reader_file = format!("dossier-{}.md", digest(saved.reader.as_bytes()));
    saved.manifest.artifacts = vec![
        Artifact {
            path: saved.manifest.snapshot_file.clone(),
            sha256: digest(&snapshot),
            bytes: snapshot.len() as u64,
            media_type: "application/json".into(),
        },
        Artifact {
            path: saved.manifest.reader_file.clone(),
            sha256: digest(saved.reader.as_bytes()),
            bytes: saved.reader.len() as u64,
            media_type: "text/markdown".into(),
        },
    ];
    for image in saved.dossier.maps.iter().flat_map(|c| &c.artifacts) {
        saved.manifest.artifacts.push(Artifact {
            path: image.path.clone(),
            sha256: image.sha256.clone(),
            bytes: image.bytes,
            media_type: "image/png".into(),
        });
    }
    change_manifest(&mut saved.manifest);
    saved.manifest.publication_id = format!(
        "dossier-publication-{}",
        fingerprint(&(&saved.manifest.basis_hash, &saved.manifest.artifacts)).unwrap()
    );
    fs::write(store.root.join(&saved.manifest.snapshot_file), snapshot).unwrap();
    fs::write(store.root.join(&saved.manifest.reader_file), &saved.reader).unwrap();
    store
        .write(|tx| {
            persistence::immutable(
                tx,
                RecordKind::Publication,
                &saved.manifest.publication_id,
                &saved.manifest.basis_hash,
                &saved,
            )?;
            tx.set("dossier_latest", &saved.manifest.publication_id)
        })
        .unwrap();
    saved
}

fn fixture() -> (tempfile::TempDir, Store, Publication) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("run")).unwrap();
    let archive = root.path().join("fictional.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    zip.start_file("fixture.jpg", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(SOURCE).unwrap();
    zip.finish().unwrap();
    let source = format!("A{}", digest(SOURCE));
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "fictional-recovery".into(),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: vec![Asset {
            id: source.clone(),
            kind: "still".into(),
            copies: vec![Occurrence {
                archive: archive.to_string_lossy().into(),
                member: "fixture.jpg".into(),
                index: 0,
                bytes: SOURCE.len() as u64,
            }],
            metadata: Metadata::default(),
            capture_day: Some("2020-01-01".into()),
            capture_utc: None,
            date_conflict: false,
            gps: Some([42., 8.]),
            gps_conflict: false,
            origin: "camera".into(),
        }],
    };
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO snapshots(id,body) VALUES(?,?)",
                rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?],
            )?;
            tx.set("inventory", &inventory.snapshot)?;
            tx.set("scout_version", "fictional-map-recovery")?;
            let faces = json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.0,0.0],"thumbnail":""}]});
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES('fixture-face',?,'faces','fictional-map-recovery','done',?,1)",rusqlite::params![source,faces.to_string()])?;
            let observed = json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"person","detail":"A fictional person outdoors","face_id":null}],"documentary":[],"uncertainties":[]},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fictional engineering fixture","native_fields":[]});
            tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES('fixture-observe',?,'observe','fictional-map-recovery','done',1,'{}',?)",rusqlite::params![source,observed.to_string()])?;
            Ok(())
        })
        .unwrap();
    library_atlas::scouting::freeze_identity_base(&store).unwrap();
    let people = library_atlas::scouting::people(&store).unwrap();
    assert_eq!(people.len(), 1);
    library_atlas::scouting::feedback(&store, "owner", json!({"person":people[0].id})).unwrap();
    publication::export_with_checkpoint(&store, || Ok(())).unwrap();
    let mut saved = publication::load(&store, None).unwrap();
    let (mut index, _) = publication::derive(&store).unwrap();
    // The saved receipt intentionally represents a historical publication with
    // a documentary finding. Its current-run CLI recovery still has the actual
    // fictional owner above, while historical validation keeps its old scope.
    index.scope = None;
    saved.dossier.scope = None;
    saved.dossier.policy_versions.remove("scope");
    let person = SubjectRef {
        kind: SubjectKind::Person,
        id: "documentary-fixture".into(),
        generation: "fixture-v1".into(),
        membership_revision: None,
    };
    index.entities.insert(
        person.id.clone(),
        DossierEntity {
            subject: person.clone(),
            entity_revision: "fixture-v1".into(),
            display_label: "Fictional person".into(),
            aliases: vec![],
            origin: EntityOrigin::Documentary,
            owner: false,
            source_subject_links: Default::default(),
            thumbnail_source: None,
            distinct_days: 1,
            coverage: Default::default(),
        },
    );
    index
        .insert(EvidenceRecord {
            id: String::new(),
            feature: EvidenceFeature::LiteralField {
                field: "name".into(),
                literal: "Ada Fixture".into(),
                normalized: None,
                subject: person,
                document_role: "passport_holder".into(),
            },
            producer_version: "fictional-source-v1".into(),
            sources: vec![SourceRegion {
                source_id: source.clone(),
                region_id: None,
                bbox: None,
                utf8_span: None,
            }],
            root_sources: BTreeSet::from([source.clone()]),
            copy_units: BTreeSet::from([source.clone()]),
            episode_units: BTreeSet::from(["fixture-episode".into()]),
            dependencies: Default::default(),
            binding: BindingReliability::SourceBound,
            transcription: TranscriptionQuality::LiteralSource,
            observed: Period::default(),
        })
        .unwrap();
    saved.dossier.predictions = domains::derive(&mut index, &[], "unavailable").unwrap();
    assert!(!saved.dossier.predictions.is_empty());
    saved.dossier.input_revision = index.analytical_revision().unwrap();
    saved.dossier.entities = index.entities.into_values().collect();
    saved.dossier.evidence = index.evidence;
    let card = &mut saved.dossier.maps[0];
    card.state = MapCardState::Ready;
    card.render_input_hash = Some("a".repeat(64));
    card.pack_manifest_hash = Some("b".repeat(64));
    card.artifacts = vec![MapArtifact {
        path: "map-artifacts/fictional/map-1x.png".into(),
        sha256: digest(b"frozen opaque map bytes"),
        bytes: b"frozen opaque map bytes".len() as u64,
        width: 360,
        height: 224,
        scale: 1,
        render_input_hash: "a".repeat(64),
        renderer_sha256: "c".repeat(64),
    }];
    saved.manifest.prediction_revisions = saved
        .dossier
        .predictions
        .iter()
        .map(|p| (p.id.clone(), p.revision.clone()))
        .collect();
    let saved = persist(&store, saved, |_| {});
    (root, store, saved)
}

#[test]
fn damaged_map_keeps_core_evidence_readable_and_cli_preparation_reachable() {
    let (root, store, saved) = fixture();
    let id = &saved.manifest.publication_id;
    let receipt = &saved.dossier.maps[0].artifacts[0];
    // A missing pixel file does not rewrite its ready state or expected hash.
    let missing = publication::load(&store, Some(id)).unwrap();
    assert_eq!(fingerprint(&missing).unwrap(), fingerprint(&saved).unwrap());
    let path = store.root.join(&receipt.path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"corrupt map pixels").unwrap();
    let corrupt = publication::load(&store, Some(id)).unwrap();
    assert_eq!(fingerprint(&corrupt).unwrap(), fingerprint(&saved).unwrap());
    let evidence = publication::evidence(&store, id, &saved.dossier.predictions[0].id).unwrap();
    assert!(!evidence["sources"].as_array().unwrap().is_empty());
    let source = saved.dossier.sources.keys().next().unwrap();
    let extracted = root.path().join("historical-source.jpg");
    publication::extract_source(&store, id, source, &extracted).unwrap();
    assert_eq!(fs::read(extracted).unwrap(), SOURCE);
    let worker = root.path().join("not-dispatched-worker");
    fs::write(&worker, b"fixture worker pin; no pack means no rendering").unwrap();
    let work = store.root.clone();
    drop(store);
    let output = Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .arg("--work")
        .arg(&work)
        .arg("prepare-publication-maps")
        .arg(id)
        .arg("--packs")
        .arg(root.path().join("missing-packs"))
        .arg("--map-worker")
        .arg(worker)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let store = Store::open(&work).unwrap();
    assert_ne!(
        store.get("dossier_latest").unwrap().as_deref(),
        Some(id.as_str())
    );
    // Only the latest report is kept; the replaced one is not read any more.
    let error = publication::load(&store, Some(id)).unwrap_err().to_string();
    assert!(error.contains("missing_saved_artifact"), "{error}");
    assert_ne!(
        fingerprint(&publication::load(&store, None).unwrap()).unwrap(),
        fingerprint(&saved).unwrap()
    );
    assert_eq!(fs::read(path).unwrap(), b"corrupt map pixels");
}

#[test]
fn map_only_regional_recovery_adopts_default_path_for_a_dossier_without_a_locator() {
    use library_atlas::analysis_assets::{regional, selection};
    use std::path::PathBuf;

    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("run")).unwrap();
    // No coordinates or prepared packs, so the map-only path stays offline.
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "no-map-locator".into(),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: vec![],
    };
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO snapshots(id,body) VALUES(?,?)",
                rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?],
            )?;
            tx.set("inventory", &inventory.snapshot)
        })
        .unwrap();
    let old = publication::export_with_checkpoint(&store, || Ok(())).unwrap();
    let old_id = old["publication_id"].as_str().unwrap();
    let saved = fingerprint(&publication::load(&store, Some(old_id)).unwrap()).unwrap();
    assert!(store.get("dossier_map_packs").unwrap().is_none());
    let preflight = root.path().join("empty-default-map-region");
    let result = regional::prepare_for_map_only(&store, &preflight, |_| {}).unwrap();
    assert_eq!(result["state"], "complete");
    assert_eq!(result["charged_transfer_bytes"], 0);
    let selected = selection::resolve_for_maps(&store, None).unwrap();
    assert_eq!(
        selected,
        PathBuf::from(store.get("dossier_map_packs").unwrap().unwrap())
    );
    assert!(
        library_atlas::maps::installed_packs(&selected)
            .unwrap()
            .is_empty()
    );

    let state = store.get(regional::MAP_ONLY_STATE).unwrap().unwrap();
    regional::prepare_for_map_only(&store, &selected, |_| {}).unwrap();
    assert_eq!(store.get(regional::MAP_ONLY_STATE).unwrap().unwrap(), state);
    assert_eq!(
        fingerprint(&publication::load(&store, Some(old_id)).unwrap()).unwrap(),
        saved
    );
}

#[test]
fn damaged_map_does_not_relax_core_snapshot_or_reader_verification() {
    for snapshot in [true, false] {
        let (_root, store, saved) = fixture();
        let path = if snapshot {
            &saved.manifest.snapshot_file
        } else {
            &saved.manifest.reader_file
        };
        fs::write(store.root.join(path), b"tampered core artifact").unwrap();
        assert!(
            publication::load(&store, None)
                .unwrap_err()
                .to_string()
                .contains("hash_mismatch")
        );
    }
}

#[test]
fn skipped_pixels_still_require_safe_paths_and_matching_frozen_receipts() {
    let (_root, store, saved) = fixture();
    let mut traversal = saved.clone();
    traversal.dossier.maps[0].artifacts[0].path = "../escape.png".into();
    let traversal = persist(&store, traversal, |_| {});
    assert!(
        publication::load(&store, Some(&traversal.manifest.publication_id))
            .unwrap_err()
            .to_string()
            .contains("Invalid saved artifact metadata")
    );
    let mismatch = persist(&store, saved.clone(), |m| {
        m.artifacts[2].sha256 = "d".repeat(64)
    });
    assert!(
        publication::load(&store, Some(&mismatch.manifest.publication_id))
            .unwrap_err()
            .to_string()
            .contains("immutable receipt")
    );
    let missing = persist(&store, saved, |m| m.artifacts.truncate(2));
    assert!(
        publication::load(&store, Some(&missing.manifest.publication_id))
            .unwrap_err()
            .to_string()
            .contains("missing from the artifact manifest")
    );
}
