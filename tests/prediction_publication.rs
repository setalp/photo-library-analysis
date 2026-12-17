use library_atlas::{
    model::{Asset, FORMAT, Inventory, Metadata, Occurrence, digest},
    prediction::{jobs, policy::EffortPolicy, publication},
    store::Store,
};
use std::{collections::BTreeSet, io::Write};

fn seed(store: &Store, assets: Vec<Asset>) {
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "fictional".into(),
        complete: true,
        coverage: Default::default(),
        assets,
        issues: vec![],
    };
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO snapshots(id,body) VALUES(?,?)",
                rusqlite::params![inv.snapshot, serde_json::to_string(&inv)?],
            )?;
            tx.set("inventory", &inv.snapshot)
        })
        .unwrap();
}
#[test]
fn unrelated_runtime_writes_do_not_reject_atomic_publication() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    seed(&store, vec![]);
    store
        .write(|tx| jobs::freeze(tx, EffortPolicy::freeze(0, BTreeSet::new())))
        .unwrap();
    let other = Store::open_live(dir.path()).unwrap();
    let mut calls = 0;
    let manifest = publication::export_with_checkpoint(&store, || {
        calls += 1;
        other.write(|tx| tx.set("unrelated-runtime", "saved"))
    })
    .unwrap();
    assert_eq!(calls, 1);
    let saved = publication::load(&store, None).unwrap();
    assert_eq!(manifest["publication_id"], saved.manifest.publication_id);
    let unchanged = publication::export(&store).unwrap();
    assert_eq!(unchanged, manifest);
}
#[test]
fn cyclic_numeric_source_metadata_preserves_publications_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut metadata = Metadata::default();
    metadata.add(
        "fictional",
        "numeric-regression",
        serde_json::json!({
            "cycle":5.904_683_541_031_949e-251,"tail":-8.084_917_856_989_876e-44
        }),
    );
    seed(
        &store,
        vec![Asset {
            id: "fictional-numeric-source".into(),
            kind: "still".into(),
            copies: vec![],
            metadata,
            capture_day: None,
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "camera".into(),
        }],
    );
    let manifest = publication::export(&store).unwrap();
    let snapshot = dir.path().join(manifest["snapshot_file"].as_str().unwrap());
    let original = std::fs::read(&snapshot).unwrap();
    let first = publication::load(&store, None).unwrap();
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    let reloaded = publication::load(&store, None).unwrap();
    assert_eq!(
        first.manifest.publication_id,
        reloaded.manifest.publication_id
    );
    assert_eq!(publication::export(&store).unwrap(), manifest);
    assert_eq!(std::fs::read(snapshot).unwrap(), original);
}
#[test]
fn changed_targets_cannot_relabel_an_old_map_plan_as_current() {
    use library_atlas::prediction::{fingerprint, geographic};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let asset = Asset {
        id: "source-at-old-site".into(),
        kind: "still".into(),
        copies: vec![],
        metadata: Metadata::default(),
        capture_day: None,
        capture_utc: None,
        date_conflict: false,
        gps: Some([19.0, 72.8]),
        gps_conflict: false,
        origin: "camera".into(),
    };
    seed(&store, vec![asset]);
    store.write(|tx| {
        tx.set("scout_version", "fictional-map-owner")?;
        let faces = serde_json::json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.0,0.0],"thumbnail":""}]});
        tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES('map-owner-face','source-at-old-site','faces','fictional-map-owner','done',?,1)",[faces.to_string()])?;
        let observed = serde_json::json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"person","detail":"A fictional person outdoors","face_id":null}],"documentary":[],"uncertainties":[]},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fictional engineering fixture","native_fields":[]});
        tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES('map-owner-observe','source-at-old-site','observe','fictional-map-owner','done',1,'{}',?)",[observed.to_string()])?;
        Ok(())
    }).unwrap();
    library_atlas::scouting::freeze_identity_base(&store).unwrap();
    let people = library_atlas::scouting::people(&store).unwrap();
    assert_eq!(people.len(), 1);
    library_atlas::scouting::feedback(&store, "owner", serde_json::json!({"person":people[0].id}))
        .unwrap();
    let old =
        publication::prepare_maps_plan(&store, &dir.path().join("absent-packs"), None).unwrap();
    let mut inventory = store.inventory().unwrap();
    inventory.snapshot = "changed-map-targets".into();
    inventory.assets[0].gps = Some([28.6, 77.2]);
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO snapshots(id,body) VALUES(?,?)",
                rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?],
            )?;
            tx.set("inventory", &inventory.snapshot)
        })
        .unwrap();
    let (index, current) = publication::derive(&store).unwrap();
    let targets =
        geographic::map_targets(&index, &current.predictions, &current.geography).unwrap();
    assert_ne!(
        fingerprint(&(geographic::VERSION, &targets)).unwrap(),
        old.target_fingerprint
    );
    // Simulate an edit between preparation and the former second derive: the
    // convenience hash alone cannot make old geometry a current map result.
    store
        .write(|tx| {
            tx.set(
                "dossier_map_plan",
                &serde_json::json!({"plan":old,"targets_hash":fingerprint(&targets)?}).to_string(),
            )
        })
        .unwrap();
    let (_, current) = publication::derive(&store).unwrap();
    assert_eq!(current.maps.len(), 1);
    let viewport = current.maps[0].viewport.as_ref().unwrap();
    assert!((viewport.center.latitude_deg - 28.6).abs() < 0.01);
    assert!((viewport.center.longitude_deg - 77.2).abs() < 0.01);
    assert_eq!(
        current.maps[0].state,
        library_atlas::maps::MapCardState::RenderDeferred
    );
}
#[test]
fn historical_sources_survive_unsupported_policy_and_current_exclusion() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let source = b"fictional source bytes, not a photograph";
    let archive = dir.path().join("fixture.zip");
    let file = std::fs::File::create(&archive).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    zip.start_file(
        "Takeout/Photos/fixture.jpg",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(source).unwrap();
    zip.finish().unwrap();
    let id = format!("A{}", digest(source));
    seed(
        &store,
        vec![Asset {
            id: id.clone(),
            kind: "still".into(),
            copies: vec![Occurrence {
                archive: archive.to_string_lossy().into(),
                member: "Takeout/Photos/fixture.jpg".into(),
                index: 0,
                bytes: source.len() as u64,
            }],
            // A caption makes the saved dossier cite this source; a
            // publication keeps only the sources it refers to.
            metadata: {
                let mut metadata = Metadata::default();
                metadata.add("sidecar", "description", "Fictional caption");
                metadata
            },
            capture_day: None,
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "camera".into(),
        }],
    );
    let manifest = publication::export(&store).unwrap();
    let publication = manifest["publication_id"].as_str().unwrap();
    store
        .write(|tx| {
            tx.set("fresh_pipeline", r#"{"version":"unknown-future-policy"}"#)?;
            tx.set("execution_policy", r#"{"version":"unsupported"}"#)?;
            tx.execute(
                "INSERT INTO exclusions VALUES(?,1,'fictional exclusion')",
                [&id],
            )?;
            Ok(())
        })
        .unwrap();
    let output = dir.path().join("historical.jpg");
    publication::extract_source(&store, publication, &id, &output).unwrap();
    assert_eq!(std::fs::read(&output).unwrap(), source);
    std::fs::write(&output, b"unrelated existing file").unwrap();
    assert!(publication::extract_source(&store, publication, &id, &output).is_err());
    assert_eq!(std::fs::read(output).unwrap(), b"unrelated existing file");
    assert!(publication::load(&store, Some(publication)).is_ok());
}
#[test]
fn tampered_saved_artifact_never_falls_back_to_current_state() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    seed(&store, vec![]);
    let manifest = publication::export(&store).unwrap();
    let path = dir.path().join(manifest["snapshot_file"].as_str().unwrap());
    std::fs::write(path, b"{}").unwrap();
    let error = publication::load(&store, None).unwrap_err().to_string();
    assert!(error.contains("hash_mismatch"));
}

#[test]
fn a_publication_keeps_only_the_sources_it_refers_to() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let asset = |id: &str, caption: Option<&str>| Asset {
        id: id.into(),
        kind: "still".into(),
        copies: vec![],
        metadata: {
            let mut metadata = Metadata::default();
            if let Some(caption) = caption {
                metadata.add("sidecar", "description", caption);
            }
            metadata
        },
        capture_day: None,
        capture_utc: None,
        date_conflict: false,
        gps: None,
        gps_conflict: false,
        origin: "camera".into(),
    };
    seed(
        &store,
        vec![
            asset("Acited", Some("Fictional caption")),
            asset("Aunrelated", None),
        ],
    );
    let (_, dossier) = publication::derive(&store).unwrap();
    assert!(dossier.sources.contains_key("Acited"));
    assert!(!dossier.sources.contains_key("Aunrelated"));
}

#[test]
fn refreshes_keep_only_the_latest_report_and_one_evidence_index() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store
        .write(|tx| jobs::freeze(tx, EffortPolicy::freeze(0, BTreeSet::new())))
        .unwrap();
    let mut ids = vec![];
    for round in 0..4 {
        // A different library snapshot each round makes a new publication.
        let inv = Inventory {
            format: FORMAT.into(),
            run_id: store.run_id.clone(),
            snapshot: format!("fictional-{round}"),
            complete: true,
            coverage: Default::default(),
            // A captioned photo is cited, so each round's dossier differs.
            assets: vec![Asset {
                id: format!("fictional-photo-{round}"),
                kind: "still".into(),
                copies: vec![],
                metadata: {
                    let mut metadata = Metadata::default();
                    metadata.add(
                        "sidecar",
                        "description",
                        format!("Fictional caption {round}"),
                    );
                    metadata
                },
                capture_day: None,
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "camera".into(),
            }],
            issues: vec![],
        };
        store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO snapshots(id,body) VALUES(?,?)",
                    rusqlite::params![inv.snapshot, serde_json::to_string(&inv)?],
                )?;
                tx.set("inventory", &inv.snapshot)
            })
            .unwrap();
        let manifest = publication::export(&store).unwrap();
        ids.push(manifest["publication_id"].as_str().unwrap().to_owned());
    }
    let distinct: BTreeSet<_> = ids.iter().collect();
    assert!(distinct.len() >= 3, "fixture must publish new dossiers");
    let count = |kind: &str| -> i64 {
        store
            .snapshot()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM derived_plans WHERE kind=?",
                [kind],
                |r| r.get(0),
            )
            .unwrap()
    };
    // Only the latest report is kept, with its files; older ones are gone
    // together with their files, findings and evidence rows.
    assert_eq!(count("dossier-publication-v1"), 1);
    assert_eq!(count("dossier-evidence-index-v1"), 1);
    let latest = ids.last().unwrap();
    let saved = publication::load(&store, Some(latest)).unwrap();
    assert_eq!(
        count("dossier-prediction-v1") as usize,
        saved.dossier.predictions.len()
    );
    assert_eq!(
        count("dossier-evidence-v1") as usize,
        saved.dossier.evidence.len()
    );
    let mut files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("dossier-"))
        .collect();
    files.sort();
    let mut expected = vec![
        saved.manifest.snapshot_file.clone(),
        saved.manifest.reader_file.clone(),
    ];
    expected.sort();
    assert_eq!(files, expected);
    for id in ids.iter().filter(|id| *id != latest) {
        let error = publication::load(&store, Some(id)).unwrap_err().to_string();
        assert!(error.contains("missing_saved_artifact"), "{error}");
    }
    assert!(dir.path().join("dossier.md").exists());
}

#[test]
fn report_from_another_build_is_refused_whole_and_kept_without_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    seed(&store, vec![]);
    let manifest = publication::export(&store).unwrap();
    let id = manifest["publication_id"].as_str().unwrap().to_owned();
    let status = publication::status(&store).unwrap();
    assert_eq!(status["current_version"], true);
    // The seeded report is about nobody, so no cloud dossier is offered.
    assert_eq!(status["owner"], false);
    // A report saved by a build with another reader version.
    store
        .write(|tx| {
            tx.execute(
                "UPDATE derived_plans SET body=json_set(body,'$.manifest.policy_versions.reader','fictional-reader-0') WHERE id=?",
                [&id],
            )?;
            Ok(())
        })
        .unwrap();
    let error = publication::load(&store, None).unwrap_err().to_string();
    assert!(error.contains("other_version"), "{error}");
    assert!(error.contains("start a new run"), "{error}");
    // The app asks for a new run: the report is neither rebuilt nor deleted.
    let status = publication::status(&store).unwrap();
    assert_eq!(status["current_version"], false);
    // Nor is a cloud dossier offered for it.
    assert_eq!(status["owner"], false);
    assert_eq!(status["publication_id"], id.as_str());
    assert!(status.get("refresh_needed").is_none());
    assert!(status.get("legacy_available").is_none());
}

#[test]
fn a_report_about_its_owner_offers_the_cloud_dossier() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let asset = Asset {
        id: "source-with-owner".into(),
        kind: "still".into(),
        copies: vec![],
        metadata: Metadata::default(),
        capture_day: Some("2021-03-02".into()),
        capture_utc: Some("2021-03-02T12:00:00Z".into()),
        date_conflict: false,
        gps: None,
        gps_conflict: false,
        origin: "camera".into(),
    };
    seed(&store, vec![asset]);
    store.write(|tx| {
        tx.set("scout_version", "fictional-owner")?;
        let faces = serde_json::json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.0,0.0],"thumbnail":""}]});
        tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES('owner-face','source-with-owner','faces','fictional-owner','done',?,1)",[faces.to_string()])?;
        Ok(())
    }).unwrap();
    library_atlas::scouting::freeze_identity_base(&store).unwrap();
    let people = library_atlas::scouting::people(&store).unwrap();
    library_atlas::scouting::feedback(&store, "owner", serde_json::json!({"person":people[0].id}))
        .unwrap();
    publication::export(&store).unwrap();
    let status = publication::status(&store).unwrap();
    assert_eq!(status["current_version"], true);
    assert_eq!(status["owner"], true);
    assert!(
        publication::load(&store, None)
            .unwrap()
            .dossier
            .scope
            .is_some_and(|s| s.owner.is_some())
    );
}

#[test]
fn a_remembered_derivation_never_outlives_a_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    seed(&store, vec![]);
    let first = publication::derive(&store).unwrap().1.basis_hash;
    assert_eq!(publication::derive(&store).unwrap().1.basis_hash, first);
    // A library snapshot with a captioned (so cited) photo changes the dossier.
    let mut metadata = Metadata::default();
    metadata.add("sidecar", "description", "Fictional caption in Springfield");
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "fictional-2".into(),
        complete: true,
        coverage: Default::default(),
        assets: vec![Asset {
            id: "Afictional".into(),
            kind: "still".into(),
            copies: vec![],
            metadata,
            capture_day: None,
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "camera".into(),
        }],
        issues: vec![],
    };
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO snapshots(id,body) VALUES(?,?)",
                rusqlite::params![inv.snapshot, serde_json::to_string(&inv)?],
            )?;
            tx.set("inventory", &inv.snapshot)
        })
        .unwrap();
    let second = publication::derive(&store).unwrap().1;
    assert_ne!(second.basis_hash, first);
    assert!(second.sources.contains_key("Afictional"));
    // Another connection's write is seen as well.
    let other = Store::open_live(dir.path()).unwrap();
    other.write(|tx| tx.set("inventory", "fictional")).unwrap();
    drop(other);
    assert_eq!(publication::derive(&store).unwrap().1.basis_hash, first);
}
