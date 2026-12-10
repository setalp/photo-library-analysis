#![cfg(unix)]
mod support;

use library_atlas::{
    analysis_assets,
    animals::{
        self, cli, feedback,
        identity::{self, Appearance, Policy},
        provider, scene,
    },
    grounding, inventory,
    model::digest,
    prediction::{index, publication},
    scouting,
    store::Store,
    visual,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, io::Write, path::Path, process::Command};
use support::{FixtureStore, executable};

// Authored bytes and mock responses test dispatch and persistence, not animal accuracy.
const WORKER: &str = r#"#!/usr/bin/python3
import json, sys
from pathlib import Path
log = Path(__file__).with_suffix('.calls')
Path(__file__).with_suffix('.started').touch()
print(json.dumps({'ready':'atlas-native-v4'}), flush=True)
for line in sys.stdin:
 r = json.loads(line)
 assert r['operation'] == 'animal-embed'
 region = r['regions'][0]
 with log.open('a') as f: f.write(region['id'] + '\n')
 print(json.dumps({'status':'complete','schema_version':'animal-embedding-coreml-1','generation':r['animal_generation'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','embeddings':[dict(region,vector=[1,0])]}), flush=True)
"#;

fn fixture(root: &Path, count: usize) -> (Store, Vec<String>) {
    let archive = root.join("fixture.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for n in 0..count {
        zip.start_file(
            format!("animal-{n}.jpg"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(format!("fictional image bytes {n}").as_bytes())
            .unwrap();
    }
    zip.finish().unwrap();
    let mut store = Store::open(&root.join("run")).unwrap();
    let inventory = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    store.write(|tx| {
        tx.set("fresh_pipeline", &json!({"version":library_atlas::workflow::pipeline::RUN_VERSION,"archives":[],"percent":2.0,"native_digest":"","inference_digest":"","model_digest":"","requested_max_seconds":null,"visual_max_seconds":null,"forecast":{},"stage":"finished","state":"complete","started_ms":0,"updated_ms":0,"completed":["face_review"],"outcomes":{},"error":null,"recoveries":[]}).to_string())?;
        tx.set("scout_version", "animal-dossier-fixture")?;
        for (n, asset) in inventory.assets.iter().enumerate() {
            let animal = json!({"schema_version":animals::SCHEMA,"coordinate_space":"normalized-oriented-top-left","width":100,"height":100,"detector_version":"fixture-detector","animals":[{"box":[0.1,0.1,0.3,0.3],"species_candidates":[{"species":"dog","score":0.9}],"detection_confidence":0.9,"scene_status":"unknown","individual_identity":"unavailable","thumbnail":""}]});
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts,body) VALUES(?,?,'animals','fixture','done',1,?)", rusqlite::params![format!("animals-{n}"), asset.id, animal.to_string()])?;
            if n == 0 {
                let faces = json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.,0.],"thumbnail":""},{"box":[0.5,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[0.,1.],"thumbnail":""}]});
                tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts,body) VALUES('faces',?,'faces','animal-dossier-fixture','done',1,?)", rusqlite::params![asset.id, faces.to_string()])?;
            }
        }
        Ok(())
    }).unwrap();
    scouting::freeze_identity_base(&store).unwrap();
    let people = scouting::people(&store).unwrap();
    let ids = (0..2)
        .map(|n| {
            people
                .iter()
                .find(|p| p.faces.iter().any(|f| f.index == n))
                .unwrap()
                .id
                .clone()
        })
        .collect();
    (store, ids)
}

fn configure(store: &Store, root: &Path) -> (provider::Prepared, Policy) {
    let package = root.join("animal.mlpackage");
    fs::create_dir(&package).unwrap();
    fs::write(package.join("weights"), b"fixture").unwrap();
    let manifest = provider::Manifest {
        version: provider::VERSION.into(),
        model_id: "fixture".into(),
        revision: "a".repeat(40),
        source_weight_sha256: digest(b"fixture"),
        license: "fixture-only".into(),
        crop: provider::Crop::Body,
        preprocessing: "rgb-224-scale-fill-imagenet-model-normalization-1".into(),
        dimensions: 2,
        input_name: "image".into(),
        output_name: "embedding".into(),
        package: "animal.mlpackage".into(),
        files: vec![provider::ModelFile {
            path: "animal.mlpackage/weights".into(),
            sha256: digest(b"fixture"),
            bytes: 7,
        }],
    };
    let path = root.join("manifest.json");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let prepared = provider::prepare(&path).unwrap();
    let mut policy =
        analysis_assets::provisional_policy(analysis_assets::SUPPORTED_ANIMAL_GENERATION, 2)
            .unwrap();
    policy.generation = prepared.generation.clone();
    policy.acceptance.generation = prepared.generation.clone();
    policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
    let policy_path = root.join("policy.json");
    fs::write(&policy_path, serde_json::to_vec(&policy).unwrap()).unwrap();
    cli::prepare(store, &path, Some(&policy_path), true).unwrap();
    let config = visual::Config {
        version: "fixture".into(),
        contract: "fixture".into(),
        model_digest: "fixture-model".into(),
        worker_digest: "fixture-worker".into(),
        sample: "fixture".into(),
        max_tokens: 900,
        max_seconds: 300,
        max_repairs: 1,
        max_batch_width: 1,
        max_alignment_tokens: 1024,
        max_input_tokens: 6144,
        mode: "fixture".into(),
    };
    store
        .set("visual_config", &serde_json::to_string(&config).unwrap())
        .unwrap();
    (prepared, policy)
}

fn name_detection(store: &Store, id: &str) {
    feedback::prepare(store, Path::new("/unavailable-fixture-worker"), 0).unwrap();
    let review = feedback::review(store).unwrap();
    let group = review
        .groups
        .iter()
        .find(|g| g.members.contains(id))
        .unwrap();
    feedback::apply(
        store,
        &feedback::Feedback::Edit {
            keep: group.id.clone(),
            merging: vec![],
            label: Some("Fictional pet".into()),
            expected_revision: review.revision,
        },
    )
    .unwrap();
}

fn physical_scenes(store: &Store) {
    for d in animals::detections(store).unwrap() {
        let context = json!({"faces":[],"face_aliases":{},"ocr":[],"coordinate_space":"normalized-oriented-top-left","animal_scene_contract":scene::VERSION,"animal_source_id":d.source_id,"animal_aliases":{"A1":d.id},"animals":[{"id":"A1","box":d.box_normalized,"species_candidates":d.species_candidates,"detector_generation":d.generation}]});
        let body = json!({"medium":"photograph","layout":"single_scene","visible":[{"subject":"dog","detail":"A dog stands on the ground.","face_id":null}],"documentary":[],"uncertainties":[],"animal_observations":[{"animal_id":"A1","scene_status":"physical","detail":"The dog stands on the ground.","visible_refs":[0],"mirror_or_uncertain_reflection":false,"interactions":[]}]});
        let mut grounded =
            grounding::validate(&scene::strip_body(&body, &context).unwrap(), &context).unwrap();
        scene::validate_into(&body, &context, &mut grounded).unwrap();
        store.seed("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,?,?)", rusqlite::params![format!("scene-{}",d.id),d.source_id,context.to_string(),serde_json::to_string(&grounded).unwrap()]).unwrap();
    }
}

fn work_snapshot(store: &Store) -> Value {
    let snapshot = store.snapshot().unwrap();
    let collect = |sql: &str| -> Vec<String> {
        snapshot
            .prepare(sql)
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    json!({
        "ledger": collect("SELECT json_array(id,phase,started_ms,elapsed_ms,status,detail) FROM runtime_ledger ORDER BY id"),
        "observations": collect("SELECT json_array(request_id,asset,stage,version,status,attempts,body,error) FROM observations ORDER BY request_id"),
        "visual": collect("SELECT json_array(id,asset,phase,version,status,attempts,context,body,error) FROM visual_jobs ORDER BY id"),
        "appearances": store.get("animal_appearances_current").unwrap(),
        "membership": store.get("animal_identity_current").unwrap(),
        "model_membership": store.get("animal_identity_model_current").unwrap(),
        "visual_config": store.get("visual_config").unwrap(),
    })
}

#[test]
fn absent_owner_or_unnamed_pets_never_dispatch_or_change_saved_work() {
    for (has_owner, has_name) in [(false, false), (false, true), (true, false)] {
        let root = tempfile::tempdir().unwrap();
        let (store, people) = fixture(root.path(), 1);
        configure(&store, root.path());
        if has_owner {
            scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
        }
        if has_name {
            name_detection(&store, &animals::detections(&store).unwrap()[0].id);
        }
        let worker = root.path().join("worker.py");
        executable(&worker, WORKER);
        let before = work_snapshot(&store);
        let status = cli::run_configured_for_dossier(&store, &worker).unwrap();
        assert_eq!(status.state, "not_selected");
        assert_eq!(work_snapshot(&store), before);
        assert!(!worker.with_extension("calls").exists());
        assert!(!worker.with_extension("started").exists());
    }
}

#[test]
fn named_crop_dispatch_preserves_unrelated_successes_memberships_and_repeat_allowance() {
    let root = tempfile::tempdir().unwrap();
    let (store, people) = fixture(root.path(), 4);
    let (prepared, policy) = configure(&store, root.path());
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    let detections = animals::detections(&store).unwrap();
    let named: BTreeSet<_> = detections.iter().skip(2).map(|d| d.id.clone()).collect();
    for id in &named {
        name_detection(&store, id);
    }
    physical_scenes(&store);
    let mut index = index::build(&store).unwrap();
    let inputs: Vec<_> = scene::augment(&store, &mut index)
        .unwrap()
        .inputs
        .into_iter()
        .filter(|i| !named.contains(&i.observation_id))
        .collect();
    let worker = root.path().join("worker.py");
    executable(&worker, WORKER);
    let retained = provider::run_prepared(&store, &worker, &prepared, &inputs, 300).unwrap();
    assert_eq!(retained.len(), 2);
    let membership = identity::group(&retained, &policy, None).unwrap();
    assert_eq!(membership.groups.len(), 2);
    store
        .set(
            "animal_identity_model_current",
            &serde_json::to_string(&membership).unwrap(),
        )
        .unwrap();
    let revision = identity::persist(&store, &membership).unwrap();
    let old_key = format!("animal_identity_revision:{revision}");
    let old_bytes = store.get(&old_key).unwrap().unwrap();
    fs::write(worker.with_extension("calls"), "").unwrap();
    let status = cli::run_configured_for_dossier(&store, &worker).unwrap();
    assert_eq!(status.appearances, 4);
    assert_eq!(
        fs::read_to_string(worker.with_extension("calls")).unwrap(),
        named.iter().map(|id| format!("{id}\n")).collect::<String>()
    );
    let current: Vec<Appearance> =
        serde_json::from_str(&store.get("animal_appearances_current").unwrap().unwrap()).unwrap();
    for prior in &retained {
        assert_eq!(
            serde_json::to_value(
                current
                    .iter()
                    .find(|a| a.observation_id == prior.observation_id)
                    .unwrap()
            )
            .unwrap(),
            serde_json::to_value(prior).unwrap()
        );
    }
    let grouped = identity::current(&store).unwrap().unwrap();
    for prior in &membership.groups {
        assert_eq!(
            grouped.groups.iter().find(|g| g.id == prior.id),
            Some(prior)
        );
    }
    assert_eq!(store.get(&old_key).unwrap().unwrap(), old_bytes);
    let before = work_snapshot(&store);
    fs::remove_file(&worker).unwrap();
    cli::run_configured_for_dossier(&store, &worker).unwrap();
    assert_eq!(work_snapshot(&store), before);
}

#[test]
fn named_detection_beyond_preview_cap_is_selected_before_dispatch_limit() {
    let root = tempfile::tempdir().unwrap();
    let (store, people) = fixture(root.path(), 513);
    configure(&store, root.path());
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    let detections = animals::detections(&store).unwrap();
    let named = &detections[512].id;
    name_detection(&store, named);
    let worker = root.path().join("worker.py");
    executable(&worker, WORKER);
    let status = cli::run_configured_for_dossier(&store, &worker).unwrap();
    assert_eq!(status.appearances, 1);
    assert_eq!(
        fs::read_to_string(worker.with_extension("calls")).unwrap(),
        format!("{named}\n")
    );
    let current: Vec<Appearance> =
        serde_json::from_str(&store.get("animal_appearances_current").unwrap().unwrap()).unwrap();
    assert_eq!(
        current
            .iter()
            .map(|a| a.observation_id.clone())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([named.clone()])
    );
}

#[test]
fn full_saved_appearance_catalog_defers_new_named_crop_without_dispatch_or_eviction() {
    use animals::{SceneStatus, Species, identity::SceneEvidence};
    let root = tempfile::tempdir().unwrap();
    let (store, people) = fixture(root.path(), 513);
    let (prepared, policy) = configure(&store, root.path());
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    let detections = animals::detections(&store).unwrap();
    name_detection(&store, &detections[512].id);
    // Successful vectors can precede physical scene support. They still occupy
    // the fixed catalog and must remain available to the identity editor.
    let retained: Vec<_> = detections
        .iter()
        .take(512)
        .map(|d| Appearance {
            observation_id: d.id.clone(),
            source_id: d.source_id.clone(),
            species: Species::Dog,
            day: None,
            generation: prepared.generation.clone(),
            box_normalized: d.box_normalized,
            detection_confidence: d.detection_confidence,
            vector: vec![1., 0.],
            scene: SceneEvidence {
                status: SceneStatus::Unknown,
                evidence_ids: BTreeSet::new(),
                root_source_ids: BTreeSet::from([d.source_id.clone()]),
                mirror_or_uncertain_reflection: false,
            },
        })
        .collect();
    store
        .set(
            "animal_appearances_current",
            &serde_json::to_string(&retained).unwrap(),
        )
        .unwrap();
    let membership = identity::group(&retained, &policy, None).unwrap();
    store
        .set(
            "animal_identity_model_current",
            &serde_json::to_string(&membership).unwrap(),
        )
        .unwrap();
    let revision = identity::persist(&store, &membership).unwrap();
    let old_key = format!("animal_identity_revision:{revision}");
    let old_bytes = store.get(&old_key).unwrap();
    let before = work_snapshot(&store);
    let worker = root.path().join("worker.py");
    executable(&worker, WORKER);
    let result = cli::run_configured_for_dossier(&store, &worker).unwrap();
    assert_eq!(result.state, "partial");
    assert_eq!(result.appearances, 512);
    assert!(result.reason.contains("512"), "{}", result.reason);
    assert!(!worker.with_extension("calls").exists());
    assert!(!worker.with_extension("started").exists());
    assert_eq!(work_snapshot(&store), before);
    assert_eq!(store.get(&old_key).unwrap(), old_bytes);
}

fn named_pair(store: &Store) {
    feedback::prepare(store, Path::new("/unavailable-fixture-worker"), 0).unwrap();
    let review = feedback::review(store).unwrap();
    assert_eq!(review.groups.len(), 2);
    feedback::apply(
        store,
        &feedback::Feedback::Edit {
            keep: review.groups[0].id.clone(),
            merging: vec![review.groups[1].id.clone()],
            label: Some("Fictional pet".into()),
            expected_revision: review.revision,
        },
    )
    .unwrap();
}

fn live_edit_worker(root: &Path, startup: bool) -> std::path::PathBuf {
    let path = root.join("worker.py");
    executable(&path, &r#"#!/usr/bin/python3
import json, sys, time
from pathlib import Path
base = Path(__file__)
base.with_suffix('.started').touch()
def wait_edit():
 base.with_suffix('.waiting').touch()
 deadline = time.monotonic() + 8
 while not base.with_suffix('.release').exists():
  assert time.monotonic() < deadline, 'fixture edit did not finish'
  time.sleep(.005)
if __STARTUP__: wait_edit()
print(json.dumps({'ready':'atlas-native-v4'}), flush=True)
seen = 0
for line in sys.stdin:
 r = json.loads(line)
 assert r['operation'] == 'animal-embed'
 region = r['regions'][0]
 with base.with_suffix('.calls').open('a') as f: f.write(region['id'] + '\n')
 seen += 1
 if not __STARTUP__ and seen == 1: wait_edit()
 print(json.dumps({'status':'complete','schema_version':'animal-embedding-coreml-1','generation':r['animal_generation'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','embeddings':[dict(region,vector=[1,0])]}), flush=True)
"#.replace("__STARTUP__", if startup {"True"} else {"False"}));
    path
}

fn clear_live_selection(store: &Store, worker: &Path, owner: bool) -> std::thread::JoinHandle<()> {
    let root = store.root.clone();
    let waiting = worker.with_extension("waiting");
    let release = worker.with_extension("release");
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while !waiting.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "fixture worker did not reach edit checkpoint"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let live = Store::open_live(&root).unwrap();
        if owner {
            scouting::feedback(&live, "owner", json!({"person":null})).unwrap();
        } else {
            let review = feedback::review(&live).unwrap();
            let keep = review
                .groups
                .iter()
                .find(|g| g.label.is_some())
                .unwrap()
                .id
                .clone();
            feedback::apply(
                &live,
                &feedback::Feedback::Edit {
                    keep,
                    merging: vec![],
                    label: Some(String::new()),
                    expected_revision: review.revision,
                },
            )
            .unwrap();
        }
        fs::write(release, b"edited").unwrap();
    })
}

#[test]
fn live_name_clear_during_first_response_stops_second_reservation_and_preserves_success() {
    let root = tempfile::tempdir().unwrap();
    let (store, people) = fixture(root.path(), 2);
    configure(&store, root.path());
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    named_pair(&store);
    let worker = live_edit_worker(root.path(), false);
    let edit = clear_live_selection(&store, &worker, false);
    let status = cli::run_configured_for_dossier(&store, &worker).unwrap();
    edit.join().unwrap();
    assert_eq!(status.state, "partial");
    assert_eq!(status.appearances, 1);
    assert!(status.reason.contains("Concurrent saved changes"));
    let calls = fs::read_to_string(worker.with_extension("calls")).unwrap();
    assert_eq!(calls.lines().count(), 1);
    let snapshot = store.snapshot().unwrap();
    let jobs: (i64, i64) = snapshot.query_row("SELECT count(*),sum(attempts) FROM observations WHERE stage='animal_embedding' AND status='done'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(jobs, (1, 1));
    let ledger: (i64, i64) = snapshot.query_row("SELECT count(*),sum(elapsed_ms) FROM runtime_ledger WHERE phase='visual-native-source'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(ledger.0, 1);
    assert!(ledger.1 > 0);
    drop(snapshot);
    let before = work_snapshot(&store);
    assert_eq!(
        cli::run_configured_for_dossier(&store, &worker)
            .unwrap()
            .state,
        "not_selected"
    );
    assert_eq!(work_snapshot(&store), before);
    assert_eq!(
        fs::read_to_string(worker.with_extension("calls")).unwrap(),
        calls
    );
}

#[test]
fn live_owner_clear_during_startup_sends_no_crop_and_keeps_spent_attempt_charge() {
    let root = tempfile::tempdir().unwrap();
    let (store, people) = fixture(root.path(), 2);
    configure(&store, root.path());
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    named_pair(&store);
    let worker = live_edit_worker(root.path(), true);
    let edit = clear_live_selection(&store, &worker, true);
    let status = cli::run_configured_for_dossier(&store, &worker).unwrap();
    edit.join().unwrap();
    assert_eq!(status.state, "partial");
    assert_eq!(status.appearances, 0);
    assert!(status.reason.contains("Concurrent saved changes"));
    assert!(!worker.with_extension("calls").exists());
    let snapshot = store.snapshot().unwrap();
    let jobs: (i64, i64) = snapshot.query_row("SELECT count(*),sum(attempts) FROM observations WHERE stage='animal_embedding' AND status='failed'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(jobs, (1, 1));
    let ledger: (i64, i64) = snapshot.query_row("SELECT count(*),sum(elapsed_ms) FROM runtime_ledger WHERE phase='visual-native-source' AND status='failed'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(ledger.0, 1);
    assert!(ledger.1 > 0);
    drop(snapshot);
    let before = work_snapshot(&store);
    assert_eq!(
        cli::run_configured_for_dossier(&store, &worker)
            .unwrap()
            .state,
        "not_selected"
    );
    assert_eq!(work_snapshot(&store), before);
}

fn run_cli(root: &Path, args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .arg("--work")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["saved"],
        true
    );
}

#[test]
fn post_publication_feedback_and_undo_invalidate_promptly_then_refresh_from_saved_data() {
    let root = tempfile::tempdir().unwrap();
    let (store, people) = fixture(root.path(), 1);
    physical_scenes(&store);
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    let initial = publication::export(&store).unwrap();
    let old = publication::load(&store, None).unwrap();
    let original_files: Vec<_> = old
        .manifest
        .artifacts
        .iter()
        .map(|a| {
            (
                store.root.join(&a.path),
                fs::read(store.root.join(&a.path)).unwrap(),
            )
        })
        .collect();
    let before = work_snapshot(&store);
    let work = store.root.clone();
    drop(store);
    run_cli(
        &work,
        &[
            "feedback",
            "name",
            "--json",
            &json!({"person":people[1],"label":"Fictional connection"}).to_string(),
        ],
    );
    let store = Store::open(&work).unwrap();
    assert_eq!(
        store.get("dossier_refresh_needed").unwrap().as_deref(),
        Some("true")
    );
    assert_eq!(
        store.get("dossier_latest").unwrap().as_deref(),
        Some(old.manifest.publication_id.as_str())
    );
    assert_eq!(work_snapshot(&store), before);
    let named_refresh = publication::status(&store).unwrap()["refresh_revision"].clone();
    assert!(named_refresh.is_string());
    assert_eq!(
        publication::status(&store).unwrap()["refresh_revision"],
        named_refresh
    );
    publication::export(&store).unwrap();
    assert!(publication::status(&store).unwrap()["refresh_revision"].is_null());
    let named = publication::load(&store, None).unwrap();
    assert_ne!(named.manifest.publication_id, initial["publication_id"]);
    assert!(
        named
            .dossier
            .entities
            .iter()
            .any(|e| e.subject.id == people[1] && e.display_label == "Fictional connection")
    );
    assert_eq!(work_snapshot(&store), before);
    let named_files: Vec<_> = named
        .manifest
        .artifacts
        .iter()
        .map(|a| (work.join(&a.path), fs::read(work.join(&a.path)).unwrap()))
        .collect();
    drop(store);
    run_cli(&work, &["undo"]);
    let store = Store::open(&work).unwrap();
    assert_eq!(
        store.get("dossier_refresh_needed").unwrap().as_deref(),
        Some("true")
    );
    assert_eq!(
        store.get("dossier_latest").unwrap().as_deref(),
        Some(named.manifest.publication_id.as_str())
    );
    assert_eq!(work_snapshot(&store), before);
    assert_ne!(
        publication::status(&store).unwrap()["refresh_revision"],
        named_refresh
    );
    publication::export(&store).unwrap();
    let undone = publication::load(&store, None).unwrap();
    assert!(
        !undone
            .dossier
            .entities
            .iter()
            .any(|e| e.subject.id == people[1])
    );
    assert_eq!(work_snapshot(&store), before);
    for (path, bytes) in original_files.into_iter().chain(named_files) {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert_eq!(
        publication::load(&store, Some(&old.manifest.publication_id))
            .unwrap()
            .manifest
            .publication_id,
        old.manifest.publication_id
    );
    assert_eq!(
        publication::load(&store, Some(&named.manifest.publication_id))
            .unwrap()
            .manifest
            .publication_id,
        named.manifest.publication_id
    );
}
