use super::*;
fn pack(root: &Path) -> maps::InstalledPack {
    let source = root.join("source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("features.jsonl"),"{\"id\":\"fictional\",\"kind\":\"park\",\"names\":{},\"geometry\":{\"type\":\"Point\",\"coordinates\":[8,42]}}\n").unwrap();
    fs::write(
        source.join("style.json"),
        include_bytes!("../../../contracts/map-pack-v1.style.json"),
    )
    .unwrap();
    fs::write(source.join("font.ttf"), b"fictional font").unwrap();
    fs::write(source.join("LICENSE.txt"), b"fictional test").unwrap();
    let files: Vec<_> = [
        ("features.jsonl", "features"),
        ("style.json", "style"),
        ("font.ttf", "font"),
        ("LICENSE.txt", "license"),
    ]
    .into_iter()
    .map(|(path, role)| maps::PackFile {
        path: path.into(),
        role: role.into(),
        sha256: maps::sha256_file(&source.join(path)).unwrap(),
        bytes: fs::metadata(source.join(path)).unwrap().len(),
    })
    .collect();
    let manifest = maps::PackManifest {
        schema_version: maps::PACK_SCHEMA.into(),
        pack_id: "fictional".into(),
        revision: "v1".into(),
        producer: "unit test".into(),
        coverage: maps::GeoBounds {
            west: 7.,
            south: 41.,
            east: 9.,
            north: 43.,
        },
        feature_coverage: Default::default(),
        sources: vec![maps::PackSource {
            url: "fictional:no-network".into(),
            release: "fixture".into(),
            sha256: digest(b"fixture"),
            license: "fixture".into(),
            attribution: "Authored fixture".into(),
        }],
        files,
        font_postscript_name: "Fixture".into(),
    };
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    maps::install_pack(&source, &root.join("MapPacks")).unwrap()
}
#[test]
fn interrupted_verified_stage_never_commits_a_partial_selection() {
    let root = tempfile::tempdir().unwrap();
    let pack = pack(root.path());
    let source_manifest = fs::read(pack.directory.join("manifest.json")).unwrap();
    let result = freeze_checked(
        root.path(),
        std::slice::from_ref(&pack),
        &AtomicBool::new(false),
        None,
        || anyhow::bail!("injected before commit"),
    );
    assert!(result.unwrap_err().to_string().contains("injected"));
    assert_eq!(
        fs::read(pack.directory.join("manifest.json")).unwrap(),
        source_manifest
    );
    assert!(
        fs::read_dir(root.path().join("MapSelections"))
            .unwrap()
            .all(|entry| {
                let p = entry.unwrap().path();
                p.file_name().unwrap() == ".staging" || p.file_name().unwrap() == "install.lock"
            })
    );
    let frozen = freeze(root.path(), &[pack], &AtomicBool::new(false)).unwrap();
    verify(&frozen).unwrap();
}

#[test]
fn explicit_empty_selection_stays_empty_until_a_new_explicit_adoption() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("run");
    let store = crate::store::Store::open(&work).unwrap();
    let missing = root.path().join("initially-missing-packs");
    let selected = resolve_for_maps(&store, Some(&missing)).unwrap();
    assert!(!missing.exists());
    let empty = saved_for_run(&store).unwrap().unwrap();
    assert!(empty.receipt.generations.is_empty());
    assert_eq!(empty.directory, selected);
    verify(&empty).unwrap();
    let receipt = fs::read(selected.join("selection.json")).unwrap();
    let original = store.get(RUN_SELECTION).unwrap();

    // A later global install must not make the missing-pack publication appear
    // to have silently selected that data on an ordinary export or reopen.
    pack(root.path());
    maps::install_pack(&root.path().join("source"), &missing).unwrap();
    assert_eq!(resolve_for_maps(&store, None).unwrap(), selected);
    assert_eq!(store.get(RUN_SELECTION).unwrap(), original);
    drop(store);
    let store = crate::store::Store::open(&work).unwrap();
    assert_eq!(resolve_for_maps(&store, None).unwrap(), selected);
    assert!(maps::prepared_catalog(&selected).unwrap().is_empty());

    let expanded = resolve_for_maps(&store, Some(&missing)).unwrap();
    assert_ne!(expanded, selected);
    assert_eq!(maps::prepared_catalog(&expanded).unwrap().len(), 1);
    assert_eq!(resolve_for_maps(&store, None).unwrap(), expanded);
    assert_eq!(fs::read(selected.join("selection.json")).unwrap(), receipt);
    verify(&empty).unwrap();
}

#[test]
fn legacy_empty_pin_can_be_isolated_but_fresh_setup_still_requires_seeds() {
    let root = tempfile::tempdir().unwrap();
    let asset_root = root.path().join("assets");
    let store = crate::store::Store::open(&root.path().join("legacy-run")).unwrap();
    let original = serde_json::json!({
        "schema_version":crate::analysis_assets::VERSION,
        "root":asset_root,"ready":false,"reason":"No prepared maps",
        "animal":null,"map_manifests":[]
    })
    .to_string();
    store
        .write(|tx| {
            tx.set(crate::analysis_assets::SELECTION, &original)?;
            tx.set(
                "dossier_map_packs",
                &asset_root.join("MapPacks").to_string_lossy(),
            )
        })
        .unwrap();
    let isolated = resolve_for_maps(&store, None).unwrap();
    assert!(maps::prepared_catalog(&isolated).unwrap().is_empty());
    assert_eq!(
        store.get(crate::analysis_assets::SELECTION).unwrap(),
        Some(original)
    );
    assert!(crate::analysis_assets::validate_run_selection(&store).is_err());

    let fresh = crate::store::Store::open(&root.path().join("fresh-run")).unwrap();
    assert!(crate::analysis_assets::freeze_for_new_regional_run(&fresh, &asset_root).is_err());
    assert!(fresh.get("fresh_pipeline").unwrap().is_none());
}
#[test]
fn bounded_verification_and_freeze_reject_cancel_and_expired_deadline() {
    let root = tempfile::tempdir().unwrap();
    let pack = pack(root.path());
    let expired = Instant::now() - std::time::Duration::from_millis(1);
    assert!(
        freeze_bounded(
            root.path(),
            std::slice::from_ref(&pack),
            &AtomicBool::new(false),
            expired
        )
        .is_err()
    );
    let frozen = freeze(root.path(), &[pack], &AtomicBool::new(false)).unwrap();
    assert!(verify_bounded(&frozen, expired, &AtomicBool::new(false)).is_err());
    assert!(
        verify_bounded(
            &frozen,
            Instant::now() + std::time::Duration::from_secs(5),
            &AtomicBool::new(true)
        )
        .is_err()
    );
    verify(&frozen).unwrap();
}

#[test]
fn fallback_copy_enforces_exact_length_before_writing_excess_bytes() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.bin");
    let output = root.path().join("copy.bin");
    fs::write(&source, vec![7u8; 128 * 1024 + 1]).unwrap();
    assert!(
        copy_exact(&source, &output, 128 * 1024, None, &AtomicBool::new(false))
            .unwrap_err()
            .to_string()
            .contains("grew")
    );
    assert_eq!(fs::metadata(&output).unwrap().len(), 128 * 1024);
    assert!(
        copy_exact(
            &source,
            &output,
            128 * 1024 + 2,
            None,
            &AtomicBool::new(false)
        )
        .unwrap_err()
        .to_string()
        .contains("shrank")
    );
    copy_exact(
        &source,
        &output,
        128 * 1024 + 1,
        None,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(fs::read(&source).unwrap(), fs::read(&output).unwrap());
}

#[cfg(unix)]
#[test]
fn selection_lock_rejects_symlink_and_nonregular_file() {
    let root = tempfile::tempdir().unwrap();
    let outside = root.path().join("unrelated");
    fs::write(&outside, b"untouched").unwrap();
    let link = root.path().join("install.lock");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(lock_file(&link).is_err());
    assert_eq!(fs::read(&outside).unwrap(), b"untouched");
    fs::remove_file(&link).unwrap();
    fs::create_dir(&link).unwrap();
    assert!(lock_file(&link).is_err());
}
