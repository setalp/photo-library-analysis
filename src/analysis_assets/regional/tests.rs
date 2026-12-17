//! Fictional local packs exercise accounting/recovery, never map coverage quality.
use super::*;
use crate::{maps::*, model::digest};

fn pack(root: &Path, id: &str, coverage: GeoBounds) -> maps::InstalledPack {
    pack_custom(root, id, id, coverage, |_, _| {})
}

/// `label` names the staging folder, so one region can have several packs.
fn pack_custom(
    root: &Path,
    label: &str,
    id: &str,
    coverage: GeoBounds,
    edit: impl FnOnce(&Path, &mut PackManifest),
) -> maps::InstalledPack {
    let source = root.join(format!("source-{label}"));
    fs::create_dir_all(&source).unwrap();
    let feature = MapFeature {
        id: format!("fictional-{id}"),
        kind: FeatureKind::Park,
        names: BTreeMap::from([("name:en".into(), "Fictional test park".into())]),
        geometry: Geometry::Point([
            (coverage.west + coverage.east) / 2.,
            (coverage.north + coverage.south) / 2.,
        ]),
    };
    fs::write(
        source.join("features.jsonl"),
        serde_json::to_string(&feature).unwrap() + "\n",
    )
    .unwrap();
    fs::write(
        source.join("style.json"),
        include_str!("../../../contracts/map-pack-v1.style.json"),
    )
    .unwrap();
    fs::write(source.join("font.ttf"), b"fictional font; never rendered").unwrap();
    fs::write(source.join("LICENSE.txt"), b"fictional test resources").unwrap();
    let files = [
        ("features.jsonl", "features"),
        ("style.json", "style"),
        ("font.ttf", "font"),
        ("LICENSE.txt", "license"),
    ]
    .into_iter()
    .map(|(path, role)| PackFile {
        path: path.into(),
        role: role.into(),
        sha256: sha256_file(&source.join(path)).unwrap(),
        bytes: fs::metadata(source.join(path)).unwrap().len(),
    })
    .collect();
    let manifest = PackManifest {
        schema_version: PACK_SCHEMA.into(),
        pack_id: id.into(),
        revision: "fixture-1".into(),
        producer: "fictional-test".into(),
        coverage,
        feature_coverage: BTreeMap::from([("parks".into(), "fixture_only".into())]),
        sources: vec![PackSource {
            url: "https://example.invalid/fictional".into(),
            release: "fictional".into(),
            sha256: "a".repeat(64),
            license: "fixture-only".into(),
            attribution: "Fictional engineering fixture".into(),
        }],
        files,
        font_postscript_name: "Fictional".into(),
    };
    let mut manifest = manifest;
    edit(&source, &mut manifest);
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    install_pack(&source, &root.join("MapPacks")).unwrap()
}

fn fixture() -> (tempfile::TempDir, Store, Plan) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("run")).unwrap();
    let initial = pack(
        root.path(),
        "base",
        GeoBounds {
            west: 7.,
            south: 41.,
            east: 9.,
            north: 43.,
        },
    );
    let selected = selection::freeze(root.path(), &[initial], &AtomicBool::new(false)).unwrap();
    let base = RegionalBase {
        schema_version: "regional-asset-base-1".into(),
        root: root.path().into(),
        maps: selected.clone(),
    };
    store
        .write(|tx| {
            tx.set(REGIONAL_BASE, &serde_json::to_string(&base)?)?;
            tx.set("dossier_map_packs", &selected.directory.to_string_lossy())?;
            tx.set("inventory", "fictional-inventory")?;
            tx.execute(
                "INSERT INTO snapshots(id,body) VALUES(?,?)",
                rusqlite::params![
                    "fictional-inventory",
                    json!({"assets":[{"gps":[12.,77.],"gps_conflict":false,"origin":"camera"}]})
                        .to_string()
                ],
            )?;
            Ok(())
        })
        .unwrap();
    let plan = create_plan(&store, &base).unwrap();
    assert_eq!(plan.tasks.len(), 1);
    (root, store, plan)
}

fn prepare_cached(root: &Path, spec: &adapter::RegionSpec) -> (Cached, u64) {
    let pack = pack(root, "cached", spec.coverage);
    let size = installed_size(&pack).unwrap();
    let cached = Cached {
        policy: POLICY.into(),
        spec_hash: identity(spec).unwrap(),
        generation: selection::Generation {
            manifest_sha256: pack.manifest_hash.clone(),
            index_sha256: pack.index_sha256.clone(),
        },
        receipt: adapter::PreparationReceipt {
            schema_version: "fictional-preparation-1".into(),
            region_id: spec.id.clone(),
            pack_directory: pack.directory,
            pack_manifest_sha256: pack.manifest_hash,
            source_receipt_sha256: digest(b"fictional source receipt"),
            tile_count: 1,
            feature_counts: BTreeMap::from([("park".into(), 1)]),
            transferred_bytes: 7,
            reused_bytes: 0,
            elapsed_ms: 1,
            warnings: vec![],
        },
        content: Some(content_version()),
    };
    let directory = root.join("RegionalMaps/receipts");
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join(format!("{}.json", cached.spec_hash)),
        serde_json::to_vec(&cached).unwrap(),
    )
    .unwrap();
    (cached, size)
}

fn no_work(
    _: &Path,
    _: &Task,
    _: &adapter::Limits,
    _: u64,
    _: &AtomicBool,
    _: &mut u64,
) -> Result<(Cached, u64)> {
    panic!("saved cache/recovery must not dispatch preparation")
}

/// These prepare closures write tiny authored packs, not the production-sized
/// regional staging reservation. Make external free space deterministic.
fn run_with_disk(
    store: &Store,
    cancelled: &AtomicBool,
    available: u64,
    prepare: impl FnMut(
        &Path,
        &Task,
        &adapter::Limits,
        u64,
        &AtomicBool,
        &mut u64,
    ) -> Result<(Cached, u64)>,
) -> Result<Value> {
    let context = RunContext {
        state: STATE,
        origin: "regional_preparation",
        base: store.get_json(REGIONAL_BASE)?.unwrap(),
    };
    run_context_with_space(
        store,
        &context,
        cancelled,
        |_| {},
        prepare,
        |_| Ok(available),
    )
}

#[test]
fn cached_regions_charge_full_installed_bytes_and_reopen_without_dispatch() {
    let (root, store, plan) = fixture();
    let (_, size) = prepare_cached(root.path(), &plan.tasks[0].spec);
    let initial = plan.base_installed_bytes;
    save(&store, None, &plan).unwrap();
    let result = run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap();
    assert_eq!(result["state"], "complete");
    assert_eq!(result["charged_installed_bytes"], initial + size);
    assert_eq!(result["actual_installed_bytes"], initial + size);
    assert_eq!(result["outstanding_installed_reservation_bytes"], 0);
    assert_eq!(result["charged_transfer_bytes"], 0);
    assert!(result["observed_ms"].as_u64().unwrap() > 0);
    let saved = store.get(STATE).unwrap();
    run_with(
        &store,
        &AtomicBool::new(false),
        |_| panic!("completed progress"),
        no_work,
    )
    .unwrap();
    assert_eq!(store.get(STATE).unwrap(), saved);
    assert_eq!(
        installed_packs(Path::new(&store.get("dossier_map_packs").unwrap().unwrap()))
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn interrupted_commit_reconciles_only_proven_storage_not_network_or_time() {
    let (root, store, mut plan) = fixture();
    let (_, size) = prepare_cached(root.path(), &plan.tasks[0].spec);
    let reserved = MAX_INSTALLED - plan.base_installed_bytes;
    plan.tasks[0].attempt = Some(Attempt {
        network_bytes: 64,
        wall_ms: 100_000,
        installed_bytes: reserved,
    });
    plan.tasks[0].status = "running".into();
    plan.charged_network_bytes = 64;
    plan.charged_wall_ms = 100_000;
    plan.installed_bytes = MAX_INSTALLED;
    save(&store, None, &plan).unwrap();
    let result = run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap();
    assert_eq!(result["state"], "complete");
    assert_eq!(result["charged_transfer_bytes"], 64);
    assert!(result["charged_ms"].as_u64().unwrap() >= 100_000);
    assert_eq!(
        result["charged_installed_bytes"],
        plan.base_installed_bytes + size
    );
    let recovered = decode_plan(&store.get(STATE).unwrap().unwrap()).unwrap();
    assert!(recovered.tasks[0].attempt.is_none());
}

#[test]
fn interrupted_missing_receipt_keeps_reservation_and_never_retries() {
    let (_root, store, mut plan) = fixture();
    plan.tasks[0].attempt = Some(Attempt {
        network_bytes: 64,
        wall_ms: 100_000,
        installed_bytes: MAX_INSTALLED - plan.base_installed_bytes,
    });
    plan.tasks[0].status = "running".into();
    plan.charged_network_bytes = 64;
    plan.charged_wall_ms = 100_000;
    plan.installed_bytes = MAX_INSTALLED;
    save(&store, None, &plan).unwrap();
    let result = run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap();
    assert_eq!(result["state"], "complete_with_gaps");
    assert_eq!(result["charged_installed_bytes"], MAX_INSTALLED);
    assert_eq!(result["charged_transfer_bytes"], 64);
    let saved = store.get(STATE).unwrap();
    run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap();
    assert_eq!(store.get(STATE).unwrap(), saved);
}

#[test]
fn cached_adoption_cannot_exceed_total_allowance_and_counts_metadata() {
    let (root, _store, mut plan) = fixture();
    let (cached, size) = prepare_cached(root.path(), &plan.tasks[0].spec);
    let installed = installed_packs(&root.path().join("MapPacks"))
        .unwrap()
        .into_iter()
        .find(|p| p.manifest_hash == cached.generation.manifest_sha256)
        .unwrap();
    assert!(
        size > installed
            .manifest
            .files
            .iter()
            .map(|f| f.bytes)
            .sum::<u64>()
            + fs::metadata(installed.directory.join("index.sqlite3"))
                .unwrap()
                .len()
    );
    plan.installed_bytes = MAX_INSTALLED - size + 1;
    let before = serde_json::to_vec(&plan).unwrap();
    assert!(!adopt_cached(&mut plan, 0, cached, size).unwrap());
    assert_eq!(serde_json::to_vec(&plan).unwrap(), before);
}

#[test]
fn observed_overrun_stays_visible_and_interrupted_check_is_not_refunded() {
    let (_root, store, mut plan) = fixture();
    plan.charged_wall_ms = MAX_WALL_MS - 10;
    let reserve = reserve_check(&mut plan, VERIFY_MS).unwrap();
    settle_check(&mut plan, reserve, 25).unwrap();
    assert_eq!(plan.charged_wall_ms, MAX_WALL_MS + 15);
    assert_eq!(outcome(&plan, false)["wall_overshoot_ms"], 15);
    assert!(reserve_check(&mut plan, 1).is_err());
    plan.charged_wall_ms = 1000;
    plan.active_check_ms = Some(1000);
    save(&store, None, &plan).unwrap();
    let cancelled = AtomicBool::new(true);
    let result = run_with(&store, &cancelled, |_| {}, no_work).unwrap();
    assert_eq!(result["cancelled"], true);
    assert_eq!(result["charged_ms"], 1000);
}

#[test]
fn cancellation_after_success_is_resumable_without_repeating_preparation() {
    let (root, store, plan) = fixture();
    save(&store, None, &plan).unwrap();
    let cancelled = AtomicBool::new(false);
    let first = run_with_disk(
        &store,
        &cancelled,
        u64::MAX,
        |_, task, _, _, cancelled, committed| {
            let result = prepare_cached(root.path(), &task.spec);
            *committed = result.1;
            cancelled.store(true, Ordering::Relaxed);
            Ok(result)
        },
    )
    .unwrap();
    assert_eq!(first["state"], "interrupted");
    assert_eq!(first["cancelled"], true);
    assert_eq!(first["charged_transfer_bytes"], 7);
    let intermediate = decode_plan(&store.get(STATE).unwrap().unwrap()).unwrap();
    assert!(intermediate.selection.is_none());
    assert_eq!(intermediate.tasks[0].status, "complete");
    cancelled.store(false, Ordering::Relaxed);
    let resumed = run_with(&store, &cancelled, |_| {}, no_work).unwrap();
    assert_eq!(resumed["state"], "complete");
    assert_eq!(resumed["charged_transfer_bytes"], 7);
}

#[test]
fn cache_verification_and_metadata_are_bounded() {
    let (root, _store, plan) = fixture();
    let (mut receipt, _) = prepare_cached(root.path(), &plan.tasks[0].spec);
    assert!(
        cached(
            root.path(),
            &plan.tasks[0].spec,
            Instant::now(),
            &AtomicBool::new(false)
        )
        .is_err()
    );
    assert!(
        cached(
            root.path(),
            &plan.tasks[0].spec,
            Instant::now() + Duration::from_secs(1),
            &AtomicBool::new(true)
        )
        .is_err()
    );
    receipt.receipt.warnings = vec!["x".repeat(MAX_RECEIPT_BYTES + 1)];
    assert!(validate_receipt(&receipt.receipt).is_err());
    assert!(decode_plan(&" ".repeat(MAX_STATE_BYTES + 1)).is_err());
}

#[test]
fn final_adoption_honors_stop_and_rechecks_inventory_inside_writer() {
    let (_root, store, mut plan) = fixture();
    let before = save(&store, None, &plan).unwrap();
    let locator = store.get("dossier_map_packs").unwrap();
    let selected = plan.base.clone();
    let stopped = commit_selection(
        &store,
        &mut plan,
        Some(&before),
        selected.clone(),
        &AtomicBool::new(true),
    )
    .unwrap();
    assert_eq!(stopped["state"], "interrupted");
    assert_eq!(store.get(STATE).unwrap().as_deref(), Some(before.as_str()));
    assert_eq!(store.get("dossier_map_packs").unwrap(), locator);
    store
        .write(|tx| tx.set("inventory", "changed-inventory"))
        .unwrap();
    assert!(
        commit_selection(
            &store,
            &mut plan,
            Some(&before),
            selected,
            &AtomicBool::new(false)
        )
        .unwrap_err()
        .to_string()
        .contains("Inventory changed")
    );
    assert_eq!(store.get(STATE).unwrap().as_deref(), Some(before.as_str()));
    assert_eq!(store.get("dossier_map_packs").unwrap(), locator);
}

#[test]
fn failed_committed_install_never_retries_or_double_counts_after_stop() {
    let (root, store, plan) = fixture();
    save(&store, None, &plan).unwrap();
    let cancelled = AtomicBool::new(false);
    let first = run_with_disk(
        &store,
        &cancelled,
        u64::MAX,
        |_, task, _, _, cancelled, committed| {
            let (_, size) = prepare_cached(root.path(), &task.spec);
            *committed = size;
            cancelled.store(true, Ordering::Relaxed);
            anyhow::bail!("injected failure after committed local install")
        },
    )
    .unwrap();
    assert_eq!(first["state"], "interrupted");
    let bytes = first["charged_installed_bytes"].clone();
    let network = first["charged_transfer_bytes"].clone();
    cancelled.store(false, Ordering::Relaxed);
    let resumed = run_with(&store, &cancelled, |_| {}, no_work).unwrap();
    assert_eq!(resumed["state"], "complete_with_gaps");
    assert_eq!(resumed["charged_installed_bytes"], bytes);
    assert_eq!(resumed["charged_transfer_bytes"], network);
}

#[test]
fn map_only_context_is_separate_idempotent_and_rejects_changed_base() {
    let (_root, store, plan) = fixture();
    let original = save(&store, None, &plan).unwrap();
    let original_base = store.get(REGIONAL_BASE).unwrap();
    let cancelled = AtomicBool::new(false);
    let context = map_only_context(&store, &plan.base.directory, &cancelled).unwrap();
    prepare_cached(&context.base.root, &plan.tasks[0].spec);
    let first = run_context(&store, &context, &cancelled, |_| {}, no_work).unwrap();
    assert_eq!(first["state"], "complete");
    let completed = store.get(MAP_ONLY_STATE).unwrap();
    let again = map_only_context(&store, &plan.base.directory, &cancelled).unwrap();
    run_context(&store, &again, &cancelled, |_| {}, no_work).unwrap();
    assert_eq!(store.get(MAP_ONLY_STATE).unwrap(), completed);
    assert_eq!(
        store.get(STATE).unwrap().as_deref(),
        Some(original.as_str())
    );
    assert_eq!(store.get(REGIONAL_BASE).unwrap(), original_base);
    assert!(store.get("dossier_map_plan").unwrap().is_none());
    store
        .write(|tx| {
            tx.set(
                "dossier_map_packs",
                "/fictional/explicitly-changed-selection",
            )
        })
        .unwrap();
    assert!(
        map_only_context(&store, &plan.base.directory, &cancelled)
            .err()
            .unwrap()
            .to_string()
            .contains("allowance cannot be reset")
    );
    assert_eq!(store.get(MAP_ONLY_STATE).unwrap(), completed);
}

#[test]
fn interrupted_local_planning_retains_charge_and_terminal_failure_never_restarts() {
    let (_root, store, plan) = fixture();
    let context = RunContext {
        state: STATE,
        origin: "regional_preparation",
        base: store.get_json(REGIONAL_BASE).unwrap().unwrap(),
    };
    let receipt = Planning {
        policy: POLICY.into(),
        inventory: plan.inventory.clone(),
        base_id: plan.base.id.clone(),
        charged_wall_ms: VERIFY_MS,
        observed_wall_ms: 0,
        active_ms: Some(VERIFY_MS),
        terminal: false,
        reason: None,
    };
    store
        .write(|tx| tx.set(&planning_key(STATE), &serde_json::to_string(&receipt)?))
        .unwrap();
    let created = initialize_plan_with(&store, &context, &AtomicBool::new(false), |s, b, _, _| {
        create_plan(s, b)
    })
    .unwrap();
    assert!(created.charged_wall_ms > VERIFY_MS);
    let failure = initialize_plan_with(&store, &context, &AtomicBool::new(false), |_, _, _, _| {
        anyhow::bail!("fictional bounded planning failure")
    });
    assert!(failure.is_err());
    let before = store.get(&planning_key(STATE)).unwrap();
    assert!(
        initialize_plan_with(
            &store,
            &context,
            &AtomicBool::new(false),
            |_, _, _, _| panic!("terminal planning must not restart")
        )
        .is_err()
    );
    assert_eq!(store.get(&planning_key(STATE)).unwrap(), before);
    assert_eq!(
        planning_status(&store, STATE).unwrap().unwrap()["state"],
        "complete_with_gaps"
    );
}

#[test]
fn damaged_base_cannot_be_silently_dropped_from_final_selection() {
    let (_root, store, mut plan) = fixture();
    plan.tasks.clear();
    save(&store, None, &plan).unwrap();
    let base = installed_packs(&plan.base.directory).unwrap().remove(0);
    fs::remove_file(base.directory.join("manifest.json")).unwrap();
    let result = run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap();
    assert_eq!(result["state"], "complete_with_gaps");
    assert_eq!(result["ready"], false);
    assert_eq!(result["selection_id"], plan.base.id);
    let saved = decode_plan(&store.get(STATE).unwrap().unwrap()).unwrap();
    assert_eq!(saved.selection.unwrap().receipt, plan.base.receipt);
}

#[test]
fn longitude_endpoints_select_their_correct_fixed_edge_cells() {
    assert_eq!(
        grid(Coordinate {
            latitude_deg: 0.,
            longitude_deg: -180.
        })
        .unwrap()
        .0,
        0
    );
    assert_eq!(
        grid(Coordinate {
            latitude_deg: 0.,
            longitude_deg: 180.
        })
        .unwrap()
        .0,
        adapter::GRID_SIZE - 1
    );
    assert!(
        grid(Coordinate {
            latitude_deg: 0.,
            longitude_deg: 180.00001
        })
        .is_none()
    );
}

#[test]
fn completed_unavailable_maps_are_transient_gaps_without_ledger_rewrites() {
    let (root, store, plan) = fixture();
    prepare_cached(root.path(), &plan.tasks[0].spec);
    save(&store, None, &plan).unwrap();
    run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap();
    let before = store.get(STATE).unwrap();
    let completed = decode_plan(before.as_deref().unwrap()).unwrap();
    let selected = completed.selection.as_ref().unwrap();
    let pack = installed_packs(&selected.directory).unwrap().remove(0);
    let file = pack.directory.join("font.ttf");
    let bytes = fs::read(&file).unwrap();
    fs::remove_file(&file).unwrap();
    let missing = run_with(
        &store,
        &AtomicBool::new(false),
        |_| panic!("no dispatch"),
        no_work,
    )
    .unwrap();
    assert_eq!(missing["state"], "complete_with_gaps");
    assert_eq!(missing["ready"], false);
    assert_eq!(store.get(STATE).unwrap(), before);
    let stopped = run_with(&store, &AtomicBool::new(true), |_| {}, no_work).unwrap();
    assert_eq!(stopped["state"], "interrupted");
    assert_eq!(stopped["cancelled"], true);
    assert_eq!(store.get(STATE).unwrap(), before);
    fs::write(file, bytes).unwrap();
    assert_eq!(
        run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap()["state"],
        "complete"
    );
    assert_eq!(store.get(STATE).unwrap(), before);
}

#[test]
fn preparation_lock_rejects_nonregular_files_and_symlinks() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("directory");
    fs::create_dir(&directory).unwrap();
    assert!(preparation_lock(&directory).is_err());
    let plain = root.path().join("ordinary");
    fs::write(&plain, b"unchanged").unwrap();
    drop(preparation_lock(&plain).unwrap());
    assert_eq!(fs::read(&plain).unwrap(), b"unchanged");
    #[cfg(unix)]
    {
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&plain, &link).unwrap();
        assert!(preparation_lock(&link).is_err());
        assert_eq!(fs::read(plain).unwrap(), b"unchanged");
    }
}

#[test]
fn late_stop_overrides_success_payload_without_rewriting_completed_receipt() {
    let (_root, store, mut plan) = fixture();
    plan.tasks.clear();
    plan.selection = Some(plan.base.clone());
    plan.charged_wall_ms = 123;
    plan.charged_network_bytes = 7;
    let saved = save(&store, None, &plan).unwrap();
    let complete = outcome(&plan, false);
    let stopped =
        prepared_result(&store, STATE, Ok(complete.clone()), &AtomicBool::new(true)).unwrap();
    assert_eq!(stopped["state"], "interrupted");
    assert_eq!(stopped["cancelled"], true);
    assert_eq!(stopped["selection_id"], complete["selection_id"]);
    assert_eq!(stopped["charged_ms"], 123);
    assert_eq!(stopped["charged_transfer_bytes"], 7);
    assert_eq!(store.get(STATE).unwrap().as_deref(), Some(saved.as_str()));
    assert_eq!(
        prepared_result(&store, STATE, Ok(complete.clone()), &AtomicBool::new(false)).unwrap(),
        complete
    );
}

#[test]
fn insufficient_space_defers_without_dispatch_and_preserves_safety_reserve() {
    let (_root, store, plan) = fixture();
    save(&store, None, &plan).unwrap();
    let required = DISK_RESERVE
        + (MAX_INSTALLED - plan.installed_bytes)
        + (MAX_NETWORK - plan.charged_network_bytes)
        + 1024 * 1024 * 1024;
    let result = run_with_disk(&store, &AtomicBool::new(false), required - 1, no_work).unwrap();
    assert_eq!(result["state"], "complete_with_gaps");
    assert_eq!(result["cancelled"], false);
    assert_eq!(result["charged_transfer_bytes"], 0);
    let saved = decode_plan(&store.get(STATE).unwrap().unwrap()).unwrap();
    assert_eq!(saved.tasks[0].status, "deferred");
    assert!(
        saved.tasks[0]
            .reason
            .as_deref()
            .unwrap()
            .contains("Insufficient disk space")
    );
    assert!(saved.tasks[0].attempt.is_none());
    assert_eq!(saved.installed_bytes, plan.installed_bytes);
}

/// A fictional pack shaped like the regional producer's output for `spec`.
fn producer_pack(root: &Path, label: &str, spec: &adapter::RegionSpec) -> maps::InstalledPack {
    pack_custom(root, label, &spec.id, spec.coverage, |source, manifest| {
        let provenance = serde_json::to_vec(&json!({
            "schema_version": "atlas-pmtiles-tile-manifest-v1",
            "region_id": spec.id,
            "source": spec.source,
            "coverage": spec.coverage,
            "zoom": spec.zoom,
            "metadata_sha256": "b".repeat(64),
            "tiles": [],
        }))
        .unwrap();
        fs::write(source.join("source-provenance.json"), &provenance).unwrap();
        // Distinct fictional feature bytes give each label its own generation.
        fs::write(source.join("label.txt"), label).unwrap();
        let provenance_sha = sha256_file(&source.join("source-provenance.json")).unwrap();
        manifest.producer = adapter::PRODUCER.into();
        manifest.revision = spec.revision.clone();
        manifest.sources[0].release = spec.source.dataset_version.clone();
        manifest.sources[0].sha256 = provenance_sha.clone();
        manifest.sources[0].url =
            format!("urn:atlas:pmtiles-tile-manifest:sha256:{provenance_sha}");
        for (path, role) in [
            ("source-provenance.json", "license"),
            ("label.txt", "license"),
        ] {
            manifest.files.push(PackFile {
                path: path.into(),
                role: role.into(),
                sha256: sha256_file(&source.join(path)).unwrap(),
                bytes: fs::metadata(source.join(path)).unwrap().len(),
            });
        }
    })
}

#[test]
fn progress_counts_only_real_reuse_and_fresh_regions_are_not_reused() {
    let (root, store, plan) = fixture();
    save(&store, None, &plan).unwrap();
    let mut reported = vec![];
    let context = RunContext {
        state: STATE,
        origin: "regional_preparation",
        base: store.get_json(REGIONAL_BASE).unwrap().unwrap(),
    };
    let result = run_context_with_space(
        &store,
        &context,
        &AtomicBool::new(false),
        |p| reported.push((p.completed, p.total, p.reused)),
        |root, task, _, _, _, committed| {
            let (cached, size) = prepare_cached(root, &task.spec);
            *committed = size;
            Ok((cached, size))
        },
        |_| Ok(u64::MAX),
    )
    .unwrap();
    assert_eq!(result["completed_regions"], 1);
    assert_eq!(result["reused_regions"], 0);
    // The fresh region was announced before it ran, with nothing reused.
    assert_eq!(reported, vec![(0, 1, 0), (1, 1, 0)]);
    let saved = decode_plan(&store.get(STATE).unwrap().unwrap()).unwrap();
    assert!(!saved.tasks[0].reused);
    drop(root);
}

#[test]
fn a_second_run_reuses_the_shared_receipt_without_downloading() {
    let (root, store, plan) = fixture();
    prepare_cached(root.path(), &plan.tasks[0].spec);
    save(&store, None, &plan).unwrap();
    let result = run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap();
    assert_eq!(result["reused_regions"], 1);
    assert_eq!(result["charged_transfer_bytes"], 0);
}

#[test]
fn receipts_survive_budget_policy_changes_but_not_content_changes() {
    let (root, store, plan) = fixture();
    let spec = &plan.tasks[0].spec;
    let (mut saved, _) = prepare_cached(root.path(), spec);
    let path = receipt_path(root.path(), &identity(spec).unwrap());
    let deadline = || Instant::now() + Duration::from_secs(30);
    let no = AtomicBool::new(false);
    // A receipt written under the earlier budget policy stays valid.
    saved.policy = LEGACY_POLICY.into();
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    assert!(
        cached(root.path(), spec, deadline(), &no)
            .unwrap()
            .is_some()
    );
    // An unmarked receipt from the build that had the current converter too.
    saved.policy = UNMARKED_CURRENT_POLICY.into();
    saved.content = None;
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    assert!(
        cached(root.path(), spec, deadline(), &no)
            .unwrap()
            .is_some()
    );
    // A different converter revision means different pack bytes: rebuild.
    saved.content = Some("fictional-older-converter".into());
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    assert!(cached(root.path(), spec, deadline(), &no).is_err());
    let base = store.get_json(REGIONAL_BASE).unwrap().unwrap();
    assert!(!create_plan(&store, &base).unwrap().tasks[0].cache_only);
}

#[test]
fn an_installed_pack_without_receipt_is_adopted_once_verified() {
    let (root, store, plan) = fixture();
    let spec = plan.tasks[0].spec.clone();
    let installed = producer_pack(root.path(), "springfield-a", &spec);
    save(&store, None, &plan).unwrap();
    let result = run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap();
    assert_eq!(result["reused_regions"], 1, "{result}");
    assert_eq!(result["charged_transfer_bytes"], 0);
    let saved = decode_plan(&store.get(STATE).unwrap().unwrap()).unwrap();
    assert_eq!(
        saved.tasks[0].generation.as_ref().unwrap().manifest_sha256,
        installed.manifest_hash
    );
    // The adoption wrote a receipt, so the next run takes the fast path.
    let receipt: Cached =
        super::super::read_json(&receipt_path(root.path(), &identity(&spec).unwrap())).unwrap();
    assert_eq!(receipt.generation.manifest_sha256, installed.manifest_hash);
    assert!(receipt.current_content());
}

#[test]
fn receiptless_packs_are_not_guessed_between_generations_or_other_inputs() {
    let (root, _store, plan) = fixture();
    let spec = plan.tasks[0].spec.clone();
    let deadline = Instant::now() + Duration::from_secs(30);
    let no = AtomicBool::new(false);
    // A pack for the same region from another source release is not reused.
    let mut other = spec.clone();
    other.source.dataset_version = "fictional-other-release".into();
    producer_pack(root.path(), "springfield-old-release", &other);
    assert!(cached(root.path(), &spec, deadline, &no).unwrap().is_none());
    // Two candidate generations for one region: nothing is guessed.
    producer_pack(root.path(), "springfield-a", &spec);
    producer_pack(root.path(), "springfield-b", &spec);
    assert!(cached(root.path(), &spec, deadline, &no).unwrap().is_none());
    assert!(!receipt_path(root.path(), &identity(&spec).unwrap()).exists());
}

#[test]
fn only_unreferenced_superseded_regional_generations_are_pruned() {
    let (root, _store, plan) = fixture();
    let spec = plan.tasks[0].spec.clone();
    let packs_root = root.path().join("MapPacks");
    let base = installed_packs(&packs_root).unwrap().remove(0);
    fs::write(
        packs_root.join("defaults.json"),
        serde_json::to_vec(&json!({
            "schema_version": "analysis-default-map-seeds-1",
            "manifests": [base.manifest_hash],
        }))
        .unwrap(),
    )
    .unwrap();
    let old = producer_pack(root.path(), "springfield-old", &spec);
    let current = producer_pack(root.path(), "springfield-current", &spec);
    // A lone unreferenced region (no referenced sibling) is kept.
    let lone_spec = adapter::grid_region(1, 1).unwrap();
    let lone = producer_pack(root.path(), "shelbyville", &lone_spec);
    // An imported pack from another producer is never touched.
    let imported = pack(
        root.path(),
        "imported-springfield",
        GeoBounds {
            west: 1.,
            south: 1.,
            east: 2.,
            north: 2.,
        },
    );
    // Nothing references the current generation yet: nothing is superseded.
    assert!(prune_superseded_packs(root.path()).unwrap().is_empty());
    // Once a receipt pins the current generation, the old one goes.
    let receipt = Cached {
        policy: POLICY.into(),
        spec_hash: identity(&spec).unwrap(),
        receipt: adapter::PreparationReceipt {
            schema_version: "atlas-regional-preparation-v1".into(),
            region_id: spec.id.clone(),
            pack_directory: current.directory.clone(),
            pack_manifest_sha256: current.manifest_hash.clone(),
            source_receipt_sha256: digest(b"fictional"),
            tile_count: 0,
            feature_counts: BTreeMap::new(),
            transferred_bytes: 0,
            reused_bytes: 0,
            elapsed_ms: 0,
            warnings: vec![],
        },
        generation: selection::Generation {
            manifest_sha256: current.manifest_hash.clone(),
            index_sha256: current.index_sha256.clone(),
        },
        content: Some(content_version()),
    };
    fs::create_dir_all(root.path().join("RegionalMaps/receipts")).unwrap();
    fs::write(
        receipt_path(root.path(), &receipt.spec_hash),
        serde_json::to_vec(&receipt).unwrap(),
    )
    .unwrap();
    // A pack in use is skipped rather than removed.
    let lease = old.lease().unwrap();
    assert!(prune_superseded_packs(root.path()).unwrap().is_empty());
    drop(lease);
    assert_eq!(
        prune_superseded_packs(root.path()).unwrap(),
        vec![old.manifest_hash.clone()]
    );
    let left: std::collections::BTreeSet<_> = installed_packs(&packs_root)
        .unwrap()
        .into_iter()
        .map(|p| p.manifest_hash)
        .collect();
    for kept in [&base, &current, &lone, &imported] {
        assert!(left.contains(&kept.manifest_hash));
    }
    assert!(!left.contains(&old.manifest_hash));
    // An unreadable receipt stops the cleanup: a reference could be missed.
    let again = producer_pack(root.path(), "springfield-again", &spec);
    fs::write(root.path().join("RegionalMaps/receipts/broken.json"), b"{").unwrap();
    assert!(prune_superseded_packs(root.path()).is_err());
    assert!(again.directory.is_dir());
}

#[test]
fn cached_regions_free_slots_without_permitting_extra_network_requests() {
    let (root, store, old) = fixture();
    let base = store.get_json(REGIONAL_BASE).unwrap().unwrap();
    prepare_cached(root.path(), &old.tasks[0].spec);
    let assets: Vec<_> = (0..=MAX_REGIONS)
        .map(|n| json!({"gps":[12.,77. + n as f64],"gps_conflict":false,"origin":"camera"}))
        .collect();
    store
        .write(|tx| {
            tx.execute(
                "UPDATE snapshots SET body=? WHERE id='fictional-inventory'",
                [json!({"assets":assets}).to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    let mut plan = create_plan(&store, &base).unwrap();
    assert_eq!(plan.tasks.len(), MAX_REGIONS + 1);
    assert_eq!(
        plan.tasks.iter().filter(|t| !t.cache_only).count(),
        MAX_REGIONS
    );
    plan.tasks.retain(|t| t.cache_only);
    // Even if a stale receipt is damaged, no fallback download is allowed.
    let path = receipt_path(root.path(), &identity(&plan.tasks[0].spec).unwrap());
    std::fs::write(path, "damaged").unwrap();
    save(&store, None, &plan).unwrap();
    let result = run_with(&store, &AtomicBool::new(false), |_| {}, no_work).unwrap();
    assert_eq!(result["deferred_regions"], 1);
    assert_eq!(result["charged_transfer_bytes"], 0);
}

#[test]
fn padding_covers_nearby_photos_across_a_grid_boundary_once() {
    let (_root, store, _) = fixture();
    let base = store.get_json(REGIONAL_BASE).unwrap().unwrap();
    store
        .write(|tx| {
            tx.execute(
                "UPDATE snapshots SET body=? WHERE id='fictional-inventory'",
                [json!({"assets":[{"gps":[12.,-0.0001]},{"gps":[12.,0.0001]}]}).to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    let plan = create_plan(&store, &base).unwrap();
    assert_eq!(plan.tasks.len(), 1);
    assert_eq!(plan.tasks[0].sources, 2);
    assert_eq!(plan.deferred_sources, 0);
}

#[test]
fn pack_removed_before_planning_is_eligible_for_a_normal_download_slot() {
    let (root, store, old) = fixture();
    let base = store.get_json(REGIONAL_BASE).unwrap().unwrap();
    let (cached, _) = prepare_cached(root.path(), &old.tasks[0].spec);
    let maps = root.path().join("MapPacks");
    assert!(create_plan(&store, &base).unwrap().tasks[0].cache_only);
    remove_pack(&maps, &cached.generation.manifest_sha256).unwrap();
    assert!(receipt_path(root.path(), &cached.spec_hash).is_file());
    let plan = create_plan(&store, &base).unwrap();
    assert_eq!(plan.tasks.len(), 1);
    assert!(!plan.tasks[0].cache_only);
    assert_eq!(plan.deferred_regions, 0);
}
