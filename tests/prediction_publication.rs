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
            metadata: Metadata::default(),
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
fn review_publication_receipt_preserves_committed_state_when_busy_or_alias_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let held = Store::open(dir.path()).unwrap();
    seed(&held, vec![]);
    let initial = publication::export(&held).unwrap();
    let live = Store::open_live(dir.path()).unwrap();
    live.write(|tx| tx.set("dossier_refresh_needed", "true"))
        .unwrap();
    let busy = publication::refresh_after_review(&live);
    assert_eq!(busy["state"], "refresh_needed");
    assert_eq!(publication::status(&live).unwrap()["refresh_needed"], true);
    drop(held);

    let alias = dir.path().join("dossier.md");
    std::fs::remove_file(&alias).unwrap();
    std::fs::create_dir(&alias).unwrap();
    let failed_alias = publication::refresh_after_review(&live);
    assert_eq!(failed_alias["state"], "refresh_needed");
    assert_eq!(publication::status(&live).unwrap()["refresh_needed"], true);
    assert_eq!(
        publication::load(&live, None)
            .unwrap()
            .manifest
            .publication_id,
        initial["publication_id"]
    );
    std::fs::remove_dir(&alias).unwrap();
    assert_eq!(publication::refresh_after_review(&live), initial);
    assert_eq!(publication::status(&live).unwrap()["refresh_needed"], false);
}
