use library_atlas::{
    analysis_assets as assets,
    animals::{cli, identity::EvaluationScope, provider},
    maps::*,
    model::digest,
    store::Store,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
#[cfg(unix)]
#[path = "support/pipeline.rs"]
#[allow(dead_code)]
mod pipeline_fixture;

fn fixture_policy(generation: &str) -> library_atlas::animals::identity::Policy {
    let mut policy = assets::provisional_policy(assets::SUPPORTED_ANIMAL_GENERATION, 2).unwrap();
    policy.generation = generation.into();
    policy.acceptance.generation = generation.into();
    policy.acceptance.development_manifest = "fictional-authored-policy".into();
    policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
    policy
}

fn animal(root: &Path, revision: &str) -> PathBuf {
    fs::create_dir_all(root.join("animal.mlpackage")).unwrap();
    let weights = format!("fictional animal weights {revision}");
    fs::write(root.join("animal.mlpackage/weights.bin"), &weights).unwrap();
    let manifest = provider::Manifest {
        version: provider::VERSION.into(),
        model_id: format!("fictional-{revision}"),
        revision: revision.repeat(40),
        source_weight_sha256: digest(weights.as_bytes()),
        license: "fixture-only".into(),
        crop: provider::Crop::Body,
        preprocessing: "rgb-224-scale-fill-imagenet-model-normalization-1".into(),
        dimensions: 2,
        input_name: "image".into(),
        output_name: "embedding".into(),
        package: "animal.mlpackage".into(),
        files: vec![provider::ModelFile {
            path: "animal.mlpackage/weights.bin".into(),
            sha256: digest(weights.as_bytes()),
            bytes: weights.len() as u64,
        }],
    };
    let path = root.join("manifest.json");
    fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    fs::write(
        root.join("policy.json"),
        serde_json::to_vec(&fixture_policy(&digest(&fs::read(&path).unwrap()))).unwrap(),
    )
    .unwrap();
    path
}

fn pack(root: &Path) -> PathBuf {
    fs::create_dir_all(root).unwrap();
    let feature = MapFeature {
        id: "fictional-park".into(),
        kind: FeatureKind::Park,
        names: BTreeMap::from([("name:en".into(), "Fictional park".into())]),
        geometry: Geometry::Point([8., 42.]),
    };
    fs::write(
        root.join("features.jsonl"),
        serde_json::to_string(&feature).unwrap() + "\n",
    )
    .unwrap();
    fs::write(
        root.join("style.json"),
        include_str!("../contracts/map-pack-v1.style.json"),
    )
    .unwrap();
    fs::write(root.join("font.ttf"), "fictional-font-not-renderable").unwrap();
    fs::write(root.join("LICENSE.txt"), "fictional test resources").unwrap();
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
        sha256: sha256_file(&root.join(path)).unwrap(),
        bytes: fs::metadata(root.join(path)).unwrap().len(),
    })
    .collect();
    let manifest = PackManifest {
        schema_version: PACK_SCHEMA.into(),
        pack_id: "fictional-region".into(),
        revision: "fixture-v1".into(),
        producer: "test".into(),
        coverage: GeoBounds {
            west: 7.,
            south: 41.,
            east: 9.,
            north: 43.,
        },
        feature_coverage: BTreeMap::from([("park".into(), "fictional".into())]),
        sources: vec![PackSource {
            url: "fictional:no-network".into(),
            release: "fixture".into(),
            sha256: digest(b"fixture"),
            license: "fixture-only".into(),
            attribution: "Fictional fixture".into(),
        }],
        files,
        font_postscript_name: "FixtureFont".into(),
    };
    fs::write(
        root.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    root.into()
}

fn ready(root: &Path) -> (PathBuf, PathBuf) {
    let manifest = animal(&root.join("animal-source"), "a");
    let source = pack(&root.join("map-source"));
    let installed = root.join("shared");
    assert_eq!(
        assets::install(
            &installed,
            Some(&manifest),
            Some(&manifest.with_file_name("policy.json")),
            &[source]
        )
        .unwrap()["ready"],
        true
    );
    (installed, manifest)
}

#[test]
fn global_status_needs_no_workspace_and_creates_nothing() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("missing-assets");
    let work = t.path().join("unused-workspace");
    for workspace in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_library-atlas"));
        if workspace {
            command.arg("--work").arg(&work);
        }
        let output = command
            .args(["analysis-assets-status", "--root"])
            .arg(&root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(status["schema_version"], assets::VERSION);
        assert_eq!(status["ready"], false);
        assert_eq!(status["animal"]["state"], "missing");
        assert_eq!(status["maps"]["state"], "missing");
        assert!(!work.exists() && !root.exists());
    }
    let output = Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .arg("status")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--work is required"));
}

#[test]
fn copies_survive_source_removal_and_engineering_policy_never_claims_acceptance() {
    let t = tempfile::tempdir().unwrap();
    let (root, manifest) = ready(t.path());
    let original = fs::read(&manifest).unwrap();
    fs::remove_dir_all(t.path().join("animal-source")).unwrap();
    fs::remove_dir_all(t.path().join("map-source")).unwrap();
    let status = assets::status(&root).unwrap();
    assert_eq!(status["ready"], true);
    assert_eq!(status["animal"]["state"], "ready_experimental");
    assert_eq!(status["maps"]["regions"][0]["id"], "fictional-region");
    let store = Store::open(&t.path().join("run")).unwrap();
    assets::freeze_for_new_run(&store, &root).unwrap();
    let c = cli::configuration(&store).unwrap().unwrap();
    assert_eq!(c.generation, digest(&original));
    assert_eq!(fs::read(&c.manifest).unwrap(), original);
    assert!(c.experimental);
    let policy = c.policy.unwrap();
    assert_eq!(policy.merge_cosine, 0.85);
    assert_eq!(policy.uncertain_cosine, 0.75);
    assert_eq!(policy.duplicate_box_iou, 0.8);
    assert_eq!(policy.acceptance.scope, EvaluationScope::Engineering);
    assert!(policy.acceptance.development_households.is_empty());
    assert!(policy.acceptance.acceptance_households.is_empty());
    assert_eq!(policy.acceptance.independent_identities, 0);
    assert_eq!(policy.acceptance.accepted_links, 0);
    assert!(!policy.production_ready());
}

#[test]
fn global_default_changes_only_affect_new_runs_and_resume_needs_no_global_lookup() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let first = Store::open(&t.path().join("first")).unwrap();
    assets::freeze_for_new_run(&first, &root).unwrap();
    let pin = first.get("analysis_assets_selection_v1").unwrap();
    let generation = cli::configuration(&first).unwrap().unwrap().generation;
    let newer = animal(&t.path().join("new-source"), "b");
    assets::install(
        &root,
        Some(&newer),
        Some(&newer.with_file_name("policy.json")),
        &[],
    )
    .unwrap();
    assets::freeze_for_new_run(&first, &root).unwrap();
    assert_eq!(first.get("analysis_assets_selection_v1").unwrap(), pin);
    let second = Store::open(&t.path().join("second")).unwrap();
    assets::freeze_for_new_run(&second, &root).unwrap();
    assert_ne!(
        cli::configuration(&second).unwrap().unwrap().generation,
        generation
    );
    fs::remove_file(root.join("AnimalModels/selected.json")).unwrap();
    assets::validate_run_selection(&first).unwrap();
    assets::freeze_for_new_run(&first, &t.path().join("unrelated-missing-root")).unwrap();
    assert_eq!(
        cli::configuration(&first).unwrap().unwrap().generation,
        generation
    );
}

#[test]
fn regional_freeze_isolated_from_later_global_pack_installation_and_removal() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let store = Store::open(&t.path().join("new-policy-run")).unwrap();
    assets::freeze_for_new_regional_run(&store, &root).unwrap();
    let original = store
        .get("analysis_assets_regional_base_v1")
        .unwrap()
        .unwrap();
    let selected = PathBuf::from(store.get("dossier_map_packs").unwrap().unwrap());
    assert!(selected.starts_with(fs::canonicalize(root.join("MapSelections")).unwrap()));
    let initial = installed_packs(&selected).unwrap();
    assert_eq!(initial.len(), 1);
    let source = pack(&t.path().join("another-map"));
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    manifest.pack_id = "another-region".into();
    manifest.revision = "fixture-v2".into();
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    install_pack(&source, &root.join("MapPacks")).unwrap();
    assert_eq!(installed_packs(&root.join("MapPacks")).unwrap().len(), 2);
    remove_pack(&root.join("MapPacks"), &initial[0].manifest_hash).unwrap();
    assets::freeze_for_new_regional_run(&store, &t.path().join("ignored-new-root")).unwrap();
    assert_eq!(
        store
            .get("analysis_assets_regional_base_v1")
            .unwrap()
            .as_deref(),
        Some(original.as_str())
    );
    let retained = installed_packs(&selected).unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].manifest_hash, initial[0].manifest_hash);
    assert_eq!(retained[0].index_sha256, initial[0].index_sha256);
    assert_eq!(
        retained[0]
            .features(
                GeoBounds {
                    west: 7.,
                    south: 41.,
                    east: 9.,
                    north: 43.
                },
                8
            )
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn fresh_regional_setup_rejects_missing_seeds_even_with_a_valid_animal_model() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let seed = installed_packs(&root.join("MapPacks")).unwrap().remove(0);
    remove_pack(&root.join("MapPacks"), &seed.manifest_hash).unwrap();
    let status = assets::status(&root).unwrap();
    assert_eq!(status["animal"]["state"], "ready_experimental");
    assert_eq!(status["ready"], false);
    let store = Store::open(&t.path().join("fresh-missing-seed")).unwrap();
    let error = assets::freeze_for_new_regional_run(&store, &root).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Frozen map generation is missing")
    );
    assert!(
        store
            .get("analysis_assets_regional_base_v1")
            .unwrap()
            .is_none()
    );
    assert!(store.get("fresh_pipeline").unwrap().is_none());
}

#[test]
fn new_regional_runs_begin_with_declared_seeds_not_the_growing_global_cache() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let source = pack(&t.path().join("cached-region"));
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    manifest.pack_id = "unrelated-cached-region".into();
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    install_pack(&source, &root.join("MapPacks")).unwrap();
    let new = Store::open(&t.path().join("new")).unwrap();
    assets::freeze_for_new_regional_run(&new, &root).unwrap();
    let initial: Value =
        serde_json::from_str(&new.get("analysis_assets_selection_v1").unwrap().unwrap()).unwrap();
    assert_eq!(initial["map_manifests"].as_array().unwrap().len(), 1);
    assert_eq!(
        installed_packs(Path::new(&new.get("dossier_map_packs").unwrap().unwrap()))
            .unwrap()
            .len(),
        1
    );
    // The unchanged legacy workflow continues its previous fresh-selection
    // behavior; this new default does not reinterpret a saved legacy policy.
    let legacy = Store::open(&t.path().join("legacy")).unwrap();
    assets::freeze_for_new_run(&legacy, &root).unwrap();
    let initial: Value =
        serde_json::from_str(&legacy.get("analysis_assets_selection_v1").unwrap().unwrap())
            .unwrap();
    assert_eq!(initial["map_manifests"].as_array().unwrap().len(), 2);
}

#[test]
fn setup_readiness_ignores_unrelated_corrupt_cache_but_rejects_required_seed_damage() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let seed = installed_packs(&root.join("MapPacks")).unwrap().remove(0);
    let source = pack(&t.path().join("cached-for-readiness"));
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    manifest.pack_id = "unrelated-cache".into();
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let cached = install_pack(&source, &root.join("MapPacks")).unwrap();
    fs::write(
        cached.directory.join("features.jsonl"),
        b"damaged unrelated cache",
    )
    .unwrap();
    let before = fs::read(seed.directory.join("installed.json")).unwrap();
    let status = assets::status(&root).unwrap();
    assert_eq!(status["ready"], true);
    assert_eq!(status["maps"]["count"], 1);
    assert_eq!(
        status["maps"]["cache_diagnostics"]["unverified_cached_regions"],
        1
    );
    assert_eq!(
        fs::read(seed.directory.join("installed.json")).unwrap(),
        before
    );
    fs::write(
        seed.directory.join("features.jsonl"),
        b"damaged required seed",
    )
    .unwrap();
    let status = assets::status(&root).unwrap();
    assert_eq!(status["ready"], false);
    assert_eq!(status["maps"]["state"], "invalid");
    assets::install(&root, None, None, &[t.path().join("map-source")]).unwrap();
    assert_eq!(assets::status(&root).unwrap()["ready"], true);
    assert_eq!(
        fs::read(cached.directory.join("features.jsonl")).unwrap(),
        b"damaged unrelated cache"
    );
}

#[test]
fn regional_selection_rejects_later_membership_and_byte_changes() {
    use std::sync::atomic::AtomicBool;
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let initial = installed_packs(&root.join("MapPacks")).unwrap();
    let frozen = assets::selection::freeze(&root, &initial, &AtomicBool::new(false)).unwrap();
    assert_eq!(
        assets::selection::freeze(&root, &initial, &AtomicBool::new(false)).unwrap(),
        frozen
    );
    let source = pack(&t.path().join("unexpected-map"));
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    manifest.pack_id = "unexpected-region".into();
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let unexpected = install_pack(&source, &frozen.directory).unwrap();
    assert!(
        assets::selection::verify(&frozen)
            .unwrap_err()
            .to_string()
            .contains("membership")
    );
    remove_pack(&frozen.directory, &unexpected.manifest_hash).unwrap();
    assets::selection::verify(&frozen).unwrap();
    fs::write(
        installed_packs(&frozen.directory).unwrap()[0]
            .directory
            .join("font.ttf"),
        b"changed",
    )
    .unwrap();
    assert!(assets::selection::verify(&frozen).is_err());
}

#[cfg(unix)]
#[test]
fn regional_workflow_prepares_after_import_before_candidates_and_reuses_frozen_completion() {
    use library_atlas::workflow::pipeline::{self, Options};
    let t = tempfile::tempdir().unwrap();
    let (assets_root, _) = ready(t.path());
    let (archive, worker, model) = pipeline_fixture::fixture(
        t.path(),
        ["fictional.jpg".to_owned()],
        r#"#!/usr/bin/python3
import sys,json
from pathlib import Path
print(json.dumps({'ready':'atlas-guided-v3'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 with Path(__file__).with_suffix('.requests').open('a') as f:f.write(json.dumps(r)+'\n')
 if 'measure' in r:
  assert all(q['id']=='startup-check' and not q.get('image') for q in r['measure']),'Source inference ran before candidates'
  body={'measurements':[{'id':q['id'],'input_tokens':100} for q in r['measure']]}
 else:
  assert r.get('operation')=='metadata','Source inference ran before candidates'
  body={'values':[],'warnings':[],'extraction':'fictional-no-gps'}
 print(json.dumps(body),flush=True)
"#,
    );
    let mut store = Store::open(&t.path().join("regional-workflow")).unwrap();
    let options = |archives, stop_after| Options {
        archives,
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 100.,
        max_seconds: None,
        stop_after,
    };
    let imported = pipeline::run(
        &mut store,
        options(std::slice::from_ref(&archive), Some("import")),
        false,
        Some(&assets_root),
        |_| {},
    )
    .unwrap();
    assert_eq!(imported["plan"]["version"], pipeline::RUN_VERSION);
    assert_eq!(imported["plan"]["stage"], "regional_assets");
    assert!(store.get("candidates").unwrap().is_none());
    assert!(assets::regional::status(&store).unwrap().is_none());
    let source = pack(&t.path().join("global-after-import"));
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    manifest.pack_id = "later-global-region".into();
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    install_pack(&source, &assets_root.join("MapPacks")).unwrap();
    let result = pipeline::run(
        &mut store,
        options(&[], Some("candidates")),
        false,
        None,
        |_| {},
    )
    .unwrap();
    assert_eq!(
        result["plan"]["outcomes"]["regional_assets"]["state"],
        "complete"
    );
    assert_eq!(result["plan"]["outcomes"]["regional_assets"]["regions"], 0);
    assert_eq!(result["plan"]["stage"], "scout_bootstrap");
    let selected = PathBuf::from(store.get("dossier_map_packs").unwrap().unwrap());
    assert_eq!(installed_packs(&selected).unwrap().len(), 1);
    let state = store.get(assets::regional::STATE).unwrap();
    let requests = fs::read(worker.with_extension("requests")).unwrap();
    let before_candidates = store.get("candidates").unwrap();
    let resumed = assets::regional::prepare_for_run(&store, |_| {
        panic!("Completed preparation repeated work")
    })
    .unwrap();
    assert_eq!(resumed["ready"], true);
    assert_eq!(store.get(assets::regional::STATE).unwrap(), state);
    assert_eq!(store.get("candidates").unwrap(), before_candidates);
    assert_eq!(
        fs::read(worker.with_extension("requests")).unwrap(),
        requests
    );
    assert_eq!(
        store
            .snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM visual_jobs", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn plain_export_and_name_edit_preserve_old_map_order_until_explicit_expansion() {
    use library_atlas::{
        model::{Asset, FORMAT, Inventory, Metadata},
        prediction::{publication, review},
    };
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let store = Store::open(&t.path().join("old-policy-run")).unwrap();
    assets::freeze_for_new_run(&store, &root).unwrap();
    let original_selection = store.get("analysis_assets_selection_v1").unwrap();
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "map-isolation-fixture".into(),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: vec![Asset {
            id: "fictional-location-source".into(),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some("2024-01-01".into()),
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
            tx.set("scout_version", "map-isolation-faces-fixture")?;
            tx.execute(
                "INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','map-isolation-faces-fixture','done',?,1)",
                rusqlite::params!["map-isolation-face", inventory.assets[0].id, json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.0,0.0],"thumbnail":""}]}).to_string()],
            )?;
            let observed = json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"person","detail":"A person stands in the scene","face_id":null}],"documentary":[],"uncertainties":[]},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fictional engineering fixture","native_fields":[]});
            tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES('map-owner-scene',?,'observe','map-isolation-fixture','done',1,'{}',?)",rusqlite::params![inventory.assets[0].id, observed.to_string()])?;
            Ok(())
        })
        .unwrap();
    library_atlas::scouting::freeze_identity_base(&store).unwrap();
    let owner = library_atlas::scouting::people(&store).unwrap()[0]
        .id
        .clone();
    library_atlas::scouting::feedback(&store, "owner", json!({"person":owner})).unwrap();
    let worker = t.path().join("fictional-AtlasMap");
    fs::write(&worker, b"fictional renderer; never executed").unwrap();
    let renderer = MapRenderer::open(&worker).unwrap();
    let global = root.join("MapPacks");
    let first = publication::prepare_maps_plan(&store, &global, Some(&renderer)).unwrap();
    publication::export_with_checkpoint(&store, || Ok(())).unwrap();
    let original = publication::load(&store, None).unwrap();
    let original_plan = store.get("dossier_map_plan").unwrap();
    let original_inputs: Vec<_> = original
        .dossier
        .maps
        .iter()
        .map(|c| c.render_input_hash.clone())
        .collect();
    assert!(original_inputs.iter().any(Option::is_some));
    let allowance = map_work_status(&store, &first.queue_id)
        .unwrap()
        .remaining_ms;
    let source = pack(&t.path().join("new-global-source"));
    let mut manifest: PackManifest =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    // Sorts before the old pack and covers the same view: accidental global
    // adoption would change both lookup precedence and the render input hash.
    manifest.pack_id = "aaa-new-global".into();
    fs::write(
        source.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let newer = install_pack(&source, &global).unwrap();
    publication::export(&store).unwrap();
    assert_eq!(store.get("dossier_map_plan").unwrap(), original_plan);
    let isolated = PathBuf::from(store.get("dossier_map_packs").unwrap().unwrap());
    assert_eq!(installed_packs(&isolated).unwrap().len(), 1);
    let unchanged = publication::load(&store, None).unwrap();
    assert_eq!(
        unchanged
            .dossier
            .maps
            .iter()
            .map(|c| c.render_input_hash.clone())
            .collect::<Vec<_>>(),
        original_inputs
    );
    let entity = &unchanged
        .dossier
        .entities
        .iter()
        .find(|e| e.subject.kind == library_atlas::prediction::SubjectKind::Person)
        .unwrap()
        .subject
        .id;
    let context = review::context(&store, &unchanged.manifest.publication_id, None).unwrap();
    review::save(
        &store,
        review::Request {
            schema_version: review::VERSION.into(),
            publication_id: unchanged.manifest.publication_id.clone(),
            prediction_id: None,
            basis_hash: context["basis_hash"].as_str().unwrap().into(),
            edit_revision: context["edit_revision"].as_str().unwrap().into(),
            edit: review::Edit::Rename {
                entity: entity.clone(),
                label: "Fictional person label".into(),
            },
        },
    )
    .unwrap();
    publication::export(&store).unwrap();
    assert_eq!(
        store.get("dossier_map_packs").unwrap().unwrap(),
        isolated.to_string_lossy()
    );
    assert_eq!(
        map_work_status(&store, &first.queue_id)
            .unwrap()
            .remaining_ms,
        allowance
    );
    assert_eq!(
        store.get("analysis_assets_selection_v1").unwrap(),
        original_selection
    );
    let expanded = assets::selection::resolve_for_maps(&store, Some(&global)).unwrap();
    let expanded_packs = installed_packs(&expanded).unwrap();
    assert_eq!(expanded_packs.len(), 2);
    assert_eq!(expanded_packs[0].manifest_hash, newer.manifest_hash);
    publication::prepare_maps_plan(&store, &expanded, Some(&renderer)).unwrap();
    publication::export(&store).unwrap();
    assert_eq!(
        store.get("dossier_map_packs").unwrap().unwrap(),
        expanded.to_string_lossy()
    );
    assert_eq!(
        installed_packs(&assets::selection::resolve_for_maps(&store, None).unwrap())
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        map_work_status(&store, &first.queue_id)
            .unwrap()
            .remaining_ms,
        allowance
    );
    assert_eq!(
        store.get("analysis_assets_selection_v1").unwrap(),
        original_selection
    );
    assert_eq!(
        publication::load(&store, Some(&original.manifest.publication_id))
            .unwrap()
            .dossier
            .maps
            .iter()
            .map(|c| c.render_input_hash.clone())
            .collect::<Vec<_>>(),
        original_inputs
    );
}

#[test]
fn old_runs_never_adopt_and_negative_setup_selection_survives_retry() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("shared");
    let old = Store::open(&t.path().join("old")).unwrap();
    old.write(|tx| tx.set("fresh_pipeline", "{\"version\":\"legacy\"}"))
        .unwrap();
    let interrupted = Store::open(&t.path().join("interrupted")).unwrap();
    assert!(assets::freeze_for_new_run(&interrupted, &root).is_err());
    let frozen = interrupted.get("analysis_assets_selection_v1").unwrap();
    ready(t.path());
    assets::freeze_for_new_run(&old, &root).unwrap();
    assert!(cli::configuration(&old).unwrap().is_none());
    assert!(old.get("analysis_assets_selection_v1").unwrap().is_none());
    assert!(assets::freeze_for_new_run(&interrupted, &root).is_err());
    assert_eq!(
        interrupted.get("analysis_assets_selection_v1").unwrap(),
        frozen
    );
    assert!(cli::configuration(&interrupted).unwrap().is_none());
}

#[test]
fn failed_installation_keeps_previous_selection_and_corruption_is_reported() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let previous = fs::read(root.join("AnimalModels/selected.json")).unwrap();
    let broken = animal(&t.path().join("broken-source"), "b");
    fs::write(
        t.path().join("broken-source/animal.mlpackage/weights.bin"),
        "corrupt",
    )
    .unwrap();
    assert!(
        assets::install(
            &root,
            Some(&broken),
            Some(&broken.with_file_name("policy.json")),
            &[]
        )
        .is_err()
    );
    assert_eq!(
        fs::read(root.join("AnimalModels/selected.json")).unwrap(),
        previous
    );
    assert_eq!(assets::status(&root).unwrap()["ready"], true);
    let receipt: Value = serde_json::from_slice(&previous).unwrap();
    let manifest = PathBuf::from(receipt["configuration"]["manifest"].as_str().unwrap());
    fs::write(
        manifest
            .parent()
            .unwrap()
            .join("animal.mlpackage/weights.bin"),
        "tampered",
    )
    .unwrap();
    let status = assets::status(&root).unwrap();
    assert_eq!(status["ready"], false);
    assert_eq!(status["animal"]["state"], "invalid");
}

#[test]
fn incompatible_policy_and_unsupported_crop_do_not_replace_selection() {
    let t = tempfile::tempdir().unwrap();
    let (root, manifest) = ready(t.path());
    let selected = fs::read(root.join("AnimalModels/selected.json")).unwrap();
    let policy = fixture_policy("wrong-generation");
    let path = t.path().join("policy.json");
    fs::write(&path, serde_json::to_vec(&policy).unwrap()).unwrap();
    assert!(assets::install(&root, Some(&manifest), Some(&path), &[]).is_err());
    let mut m: provider::Manifest = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    m.crop = provider::Crop::Head;
    fs::write(&manifest, serde_json::to_vec(&m).unwrap()).unwrap();
    assert!(
        assets::install(
            &root,
            Some(&manifest),
            Some(&manifest.with_file_name("policy.json")),
            &[]
        )
        .is_err()
    );
    assert_eq!(
        fs::read(root.join("AnimalModels/selected.json")).unwrap(),
        selected
    );
}

#[test]
fn unpinned_runtime_package_files_are_rejected_before_and_after_installation() {
    let t = tempfile::tempdir().unwrap();
    let (root, manifest) = ready(t.path());
    fs::write(
        manifest
            .parent()
            .unwrap()
            .join("animal.mlpackage/unpinned.bin"),
        "extra",
    )
    .unwrap();
    assert!(
        assets::install(
            &root,
            Some(&manifest),
            Some(&manifest.with_file_name("policy.json")),
            &[]
        )
        .is_err()
    );
    let receipt: Value =
        serde_json::from_slice(&fs::read(root.join("AnimalModels/selected.json")).unwrap())
            .unwrap();
    let installed = PathBuf::from(receipt["configuration"]["manifest"].as_str().unwrap());
    fs::write(
        installed
            .parent()
            .unwrap()
            .join("animal.mlpackage/unpinned.bin"),
        "extra",
    )
    .unwrap();
    let status = assets::status(&root).unwrap();
    assert_eq!(status["ready"], false);
    assert_eq!(status["animal"]["state"], "invalid");
}

#[test]
fn explicit_run_configuration_is_preserved_and_pin_changes_fail_resume() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let store = Store::open(&t.path().join("run")).unwrap();
    let explicit = animal(&t.path().join("explicit"), "b");
    let generation = provider::prepare(&explicit).unwrap().generation;
    let policy = t.path().join("policy.json");
    fs::write(
        &policy,
        serde_json::to_vec(&fixture_policy(&generation)).unwrap(),
    )
    .unwrap();
    cli::prepare(&store, &explicit, Some(&policy), true).unwrap();
    assets::freeze_for_new_run(&store, &root).unwrap();
    assert_eq!(
        cli::configuration(&store).unwrap().unwrap().generation,
        generation
    );
    store
        .write(|tx| tx.set("dossier_map_packs", "/different"))
        .unwrap();
    assets::validate_run_selection(&store).unwrap();
    let replacement = animal(&t.path().join("replacement"), "c");
    cli::prepare(
        &store,
        &replacement,
        Some(&replacement.with_file_name("policy.json")),
        true,
    )
    .unwrap();
    assert!(assets::validate_run_selection(&store).is_err());
}

#[cfg(unix)]
#[test]
fn symlink_resources_cannot_become_installed_animal_inputs() {
    let t = tempfile::tempdir().unwrap();
    let manifest = animal(&t.path().join("source"), "a");
    let target = t.path().join("source/animal.mlpackage/weights.bin");
    let relocated = t.path().join("source/animal.mlpackage/other.bin");
    fs::rename(&target, &relocated).unwrap();
    std::os::unix::fs::symlink(&relocated, &target).unwrap();
    assert!(
        assets::install(
            &t.path().join("assets"),
            Some(&manifest),
            Some(&manifest.with_file_name("policy.json")),
            &[]
        )
        .is_err()
    );
    assert!(!t.path().join("assets/AnimalModels/selected.json").exists());
}

#[test]
fn command_installs_assets_without_creating_supplied_workspace() {
    let t = tempfile::tempdir().unwrap();
    let manifest = animal(&t.path().join("source"), "a");
    let source = pack(&t.path().join("map"));
    let work = t.path().join("not-a-run");
    let output = Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .arg("--work")
        .arg(&work)
        .args(["install-analysis-assets", "--root"])
        .arg(t.path().join("assets"))
        .arg("--animal-manifest")
        .arg(&manifest)
        .arg("--animal-policy")
        .arg(manifest.with_file_name("policy.json"))
        .arg("--map-pack")
        .arg(source)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["ready"],
        true
    );
    assert!(!work.exists());
}

#[test]
fn map_integrity_is_required_for_setup_readiness() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let installed = installed_packs(&root.join("MapPacks")).unwrap();
    fs::write(installed[0].directory.join("font.ttf"), "bad").unwrap();
    let status = assets::status(&root).unwrap();
    assert_eq!(status["ready"], false);
    assert_eq!(status["maps"]["state"], "invalid");
    assert_eq!(status["animal"]["state"], "ready_experimental");
    assert_eq!(json!(fixture_policy("fixture").production_ready()), false);
}

#[test]
fn same_generation_repair_preserves_quarantine_run_pins_and_valid_file_identity() {
    let t = tempfile::tempdir().unwrap();
    let (root, seed) = ready(t.path());
    let store = Store::open(&t.path().join("existing-run")).unwrap();
    assets::freeze_for_new_run(&store, &root).unwrap();
    let selection = store.get("analysis_assets_selection_v1").unwrap();
    let configuration = cli::configuration(&store).unwrap().unwrap();
    let pointer = fs::read(root.join("AnimalModels/selected.json")).unwrap();
    let weights = configuration
        .manifest
        .parent()
        .unwrap()
        .join("animal.mlpackage/weights.bin");
    let expected = fs::read(&weights).unwrap();
    fs::write(&weights, b"damaged managed weights").unwrap();
    assert_eq!(assets::status(&root).unwrap()["animal"]["state"], "invalid");
    assert!(
        assets::install(
            &root,
            Some(&seed),
            Some(&seed.with_file_name("policy.json")),
            &[]
        )
        .is_ok()
    );
    assert_eq!(fs::read(&weights).unwrap(), expected);
    assert_eq!(
        fs::read(root.join("AnimalModels/selected.json")).unwrap(),
        pointer
    );
    assert_eq!(
        store.get("analysis_assets_selection_v1").unwrap(),
        selection
    );
    assets::validate_run_selection(&store).unwrap();
    let quarantine = root.join("AnimalModels/.quarantine");
    let damaged: Vec<_> = fs::read_dir(&quarantine)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(damaged.len(), 1);
    assert_eq!(
        fs::read(damaged[0].join("animal.mlpackage/weights.bin")).unwrap(),
        b"damaged managed weights"
    );
    let before = fs::metadata(&weights).unwrap();
    assets::install(
        &root,
        Some(&seed),
        Some(&seed.with_file_name("policy.json")),
        &[],
    )
    .unwrap();
    assert_eq!(
        fs::metadata(&weights).unwrap().modified().unwrap(),
        before.modified().unwrap()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&weights).unwrap().ino(), before.ino());
    }
    assert_eq!(fs::read_dir(&quarantine).unwrap().count(), 1);
}

#[test]
fn interrupted_after_animal_repair_keeps_pointer_and_recovers_without_recopy() {
    let t = tempfile::tempdir().unwrap();
    let (root, seed) = ready(t.path());
    let selected = root.join("AnimalModels/selected.json");
    let pointer = fs::read(&selected).unwrap();
    let receipt: Value = serde_json::from_slice(&pointer).unwrap();
    let manifest = PathBuf::from(receipt["configuration"]["manifest"].as_str().unwrap());
    fs::write(&manifest, b"broken manifest").unwrap();
    // The map phase fails after the animal directory commit, before selected.json.
    assert!(
        assets::install(
            &root,
            Some(&seed),
            Some(&seed.with_file_name("policy.json")),
            &[t.path().join("missing-pack")]
        )
        .is_err()
    );
    assert_eq!(fs::read(&selected).unwrap(), pointer);
    assert_eq!(fs::read(&manifest).unwrap(), fs::read(&seed).unwrap());
    assert_eq!(assets::status(&root).unwrap()["ready"], true);
    let quarantine = root.join("AnimalModels/.quarantine");
    let count = fs::read_dir(&quarantine).unwrap().count();
    assets::install(
        &root,
        Some(&seed),
        Some(&seed.with_file_name("policy.json")),
        &[],
    )
    .unwrap();
    assert_eq!(fs::read_dir(quarantine).unwrap().count(), count);
}

#[test]
fn repair_refuses_unbound_directories_and_invalid_seed_without_changing_existing_assets() {
    let t = tempfile::tempdir().unwrap();
    let (root, seed) = ready(t.path());
    let pointer = fs::read(root.join("AnimalModels/selected.json")).unwrap();
    let receipt: Value = serde_json::from_slice(&pointer).unwrap();
    let manifest = PathBuf::from(receipt["configuration"]["manifest"].as_str().unwrap());
    let weights = manifest
        .parent()
        .unwrap()
        .join("animal.mlpackage/weights.bin");
    fs::write(&weights, b"existing damage").unwrap();
    let seed_weights = seed.parent().unwrap().join("animal.mlpackage/weights.bin");
    let expected = fs::read(&seed_weights).unwrap();
    fs::write(&seed_weights, b"invalid seed").unwrap();
    assert!(
        assets::install(
            &root,
            Some(&seed),
            Some(&seed.with_file_name("policy.json")),
            &[]
        )
        .is_err()
    );
    assert_eq!(fs::read(&weights).unwrap(), b"existing damage");
    assert_eq!(
        fs::read(root.join("AnimalModels/selected.json")).unwrap(),
        pointer
    );
    fs::write(&seed_weights, expected).unwrap();
    fs::remove_file(root.join("AnimalModels/selected.json")).unwrap();
    fs::write(&manifest, b"unbound directory").unwrap();
    assert!(
        assets::install(
            &root,
            Some(&seed),
            Some(&seed.with_file_name("policy.json")),
            &[]
        )
        .is_err()
    );
    assert_eq!(fs::read(&manifest).unwrap(), b"unbound directory");
    assert_eq!(fs::read(&weights).unwrap(), b"existing damage");
}

#[test]
fn damaged_map_repair_preserves_original_in_quarantine_and_ignores_staged_packs() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let packs = root.join("MapPacks");
    let old = installed_packs(&packs).unwrap().remove(0);
    let expected = fs::read(old.directory.join("font.ttf")).unwrap();
    let reader_lease = old.lease().unwrap();
    fs::write(old.directory.join("font.ttf"), b"damaged font").unwrap();
    assert!(install_pack(&t.path().join("map-source"), &packs).is_err());
    assert_eq!(
        fs::read(old.directory.join("font.ttf")).unwrap(),
        b"damaged font"
    );
    drop(reader_lease);
    let repaired = install_pack(&t.path().join("map-source"), &packs).unwrap();
    assert_eq!(repaired.directory, old.directory);
    assert_eq!(repaired.manifest_hash, old.manifest_hash);
    assert_eq!(
        fs::read(repaired.directory.join("font.ttf")).unwrap(),
        expected
    );
    let quarantine: Vec<_> = fs::read_dir(packs.join(".quarantine"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(quarantine.len(), 1);
    assert_eq!(
        fs::read(quarantine[0].join("font.ttf")).unwrap(),
        b"damaged font"
    );
    assert_eq!(installed_packs(&packs).unwrap().len(), 1);
    let before = fs::metadata(repaired.directory.join("font.ttf"))
        .unwrap()
        .modified()
        .unwrap();
    install_pack(&t.path().join("map-source"), &packs).unwrap();
    assert_eq!(
        fs::metadata(repaired.directory.join("font.ttf"))
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
    fs::write(old.directory.join("font.ttf"), b"second damage").unwrap();
    fs::write(t.path().join("map-source/font.ttf"), b"bad seed").unwrap();
    assert!(install_pack(&t.path().join("map-source"), &packs).is_err());
    assert_eq!(
        fs::read(old.directory.join("font.ttf")).unwrap(),
        b"second damage"
    );
    assert_eq!(fs::read_dir(packs.join(".quarantine")).unwrap().count(), 1);
}

#[test]
fn automatic_policy_is_generation_bound_and_contains_no_accuracy_measurements() {
    let p = assets::provisional_policy(assets::SUPPORTED_ANIMAL_GENERATION, 768).unwrap();
    assert_eq!(p.merge_cosine, 0.85);
    assert_eq!(p.uncertain_cosine, 0.75);
    assert_eq!(p.acceptance.scope, EvaluationScope::Engineering);
    assert_eq!(p.acceptance.accepted_links, 0);
    assert_eq!(p.acceptance.pairwise_merge_precision, 0.);
    assert!(p.acceptance.acceptance_manifest.is_empty());
    assert!(!p.production_ready());
    assert!(assets::provisional_policy("unknown-generation", 768).is_err());
    let t = tempfile::tempdir().unwrap();
    let manifest = animal(&t.path().join("unknown"), "a");
    let error = assets::install(&t.path().join("assets"), Some(&manifest), None, &[]).unwrap_err();
    assert!(error.to_string().contains("explicit policy"));
    assert!(!t.path().join("assets/AnimalModels/selected.json").exists());
}

#[test]
fn a_local_conversion_of_the_pinned_weight_installs_with_the_built_in_policy() {
    let t = tempfile::tempdir().unwrap();
    let path = animal(&t.path().join("converted"), "b");
    let mut manifest: provider::Manifest =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest.model_id = "BVRA/MegaDescriptor-T-224".into();
    manifest.revision = "3ea58ff6c6195bc748bb86c111ff40c32bdddcba".into();
    manifest.source_weight_sha256 =
        "62f53e6335d5f8ea4d764c91b442f8daa5ce7f316d388cc890e06c943218190c".into();
    manifest.dimensions = 768;
    fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let generation = digest(&fs::read(&path).unwrap());
    assert_ne!(generation, assets::SUPPORTED_ANIMAL_GENERATION);
    let status = assets::install(&t.path().join("assets"), Some(&path), None, &[]).unwrap();
    assert_eq!(status["animal"]["state"], "ready_experimental");
    assert_eq!(status["animal"]["generation"], generation);
    // The same package under another upstream weight still needs its own policy.
    manifest.source_weight_sha256 = "0".repeat(64);
    fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    assert!(assets::install(&t.path().join("other"), Some(&path), None, &[]).is_err());
}

#[cfg(unix)]
#[test]
fn pilot_flag_freezes_setup_and_resume_keeps_pins_after_global_change() {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    let t = tempfile::tempdir().unwrap();
    let (root, _) = ready(t.path());
    let archive = t.path().join("fixture.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    zip.start_file("fixture.jpg", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"fictional image bytes").unwrap();
    zip.finish().unwrap();
    let worker = t.path().join("worker.py");
    fs::write(
        &worker,
        r#"#!/usr/bin/python3
import json,sys
print(json.dumps({'ready':'atlas-guided-v3' if '--model' in sys.argv else 'atlas-native-v4'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'measure' in r: out={'measurements':[{'id':q['id'],'input_tokens':100} for q in r['measure']]}
 elif 'batch' in r: out={'results':[{'id':q['id'],'body':{'status':'ready'},'input_tokens':100,'output_tokens':4} for q in r['batch']]}
 else: out={'values':[],'warnings':[],'extraction':'fictional-test'}
 print(json.dumps(out),flush=True)
"#,
    )
    .unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
    let model = t.path().join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), "{}").unwrap();
    fs::write(model.join("weights.safetensors"), "fictional").unwrap();
    let workspace = t.path().join("pilot");
    let result = Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .arg("--work")
        .arg(&workspace)
        .arg("run-pilot")
        .arg("--analysis-assets")
        .arg(&root)
        .arg("--native-worker")
        .arg(&worker)
        .arg("--inference-worker")
        .arg(&worker)
        .arg("--model")
        .arg(&model)
        .args(["--stop-after", "import"])
        .arg(&archive)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let store = Store::open(&workspace).unwrap();
    let selection = store.get("analysis_assets_selection_v1").unwrap();
    assert!(selection.is_some());
    let generation = cli::configuration(&store).unwrap().unwrap().generation;
    drop(store);
    let newer = animal(&t.path().join("new-animal"), "b");
    assets::install(
        &root,
        Some(&newer),
        Some(&newer.with_file_name("policy.json")),
        &[],
    )
    .unwrap();
    // Resume contains no setup flag, as desktop does. Candidates uses only saved
    // import data, so this checks routing without model/animal inference.
    let result = Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .arg("--work")
        .arg(&workspace)
        .arg("run-pilot")
        .arg("--native-worker")
        .arg(&worker)
        .arg("--inference-worker")
        .arg(&worker)
        .arg("--model")
        .arg(&model)
        .args(["--stop-after", "candidates"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let store = Store::open(&workspace).unwrap();
    assert_eq!(
        store.get("analysis_assets_selection_v1").unwrap(),
        selection
    );
    assert_eq!(
        cli::configuration(&store).unwrap().unwrap().generation,
        generation
    );
}
