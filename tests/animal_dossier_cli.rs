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
    scene_fixture(root, count, false, true)
}

fn scene_fixture(root: &Path, count: usize, pair: bool, with_faces: bool) -> (Store, Vec<String>) {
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
        tx.set("fresh_pipeline", &json!({"version":library_atlas::workflow::pipeline::RUN_VERSION,"archives":[],"percent":2.0,"native_digest":"","inference_digest":"","model_digest":"","requested_max_seconds":null,"visual_max_seconds":null,"forecast":{},"stage":"face_review","state":"awaiting_face_review","started_ms":0,"updated_ms":0,"completed":[],"outcomes":{},"error":null,"recoveries":[]}).to_string())?;
        tx.set("scout_version", "animal-dossier-fixture")?;
        for (n, asset) in inventory.assets.iter().enumerate() {
            let mut animal = json!({"schema_version":animals::SCHEMA,"coordinate_space":"normalized-oriented-top-left","width":100,"height":100,"detector_version":"fixture-detector","animals":[{"box":[0.1,0.1,0.3,0.3],"species_candidates":[{"species":"dog","score":0.9}],"detection_confidence":0.9,"scene_status":"unknown","individual_identity":"unavailable","thumbnail":""}]});
            if pair && n==0 {
                let mut second = animal["animals"][0].clone();
                second["box"]=json!([0.55,0.1,0.3,0.3]);
                animal["animals"].as_array_mut().unwrap().push(second);
            }
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts,body) VALUES(?,?,'animals','fixture','done',1,?)", rusqlite::params![format!("animals-{n}"), asset.id, animal.to_string()])?;
            if n == 0 {
                let faces = if !with_faces {json!({"faces":[]})} else { json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.,0.],"thumbnail":""},{"box":[0.5,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[0.,1.],"thumbnail":""}]})};
                tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts,body) VALUES('faces',?,'faces','animal-dossier-fixture','done',1,?)", rusqlite::params![asset.id, faces.to_string()])?;
            }
        }
        Ok(())
    }).unwrap();
    scouting::freeze_identity_base(&store).unwrap();
    let people = scouting::people(&store).unwrap();
    let ids = (0..if with_faces { 2 } else { 0 })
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

/// The fixture waits at the review; this confirms Continue, after which
/// people and pets can no longer be changed.
fn continue_analysis(store: &Store) {
    let mut plan: Value =
        serde_json::from_str(&store.get("fresh_pipeline").unwrap().unwrap()).unwrap();
    plan["stage"] = json!("finished");
    plan["state"] = json!("complete");
    plan["completed"] = json!(["face_review"]);
    plan["outcomes"]["face_review"] =
        json!({"state":"confirmed","outcome":"user_confirmed","confirmed_ms":1});
    store.set("fresh_pipeline", &plan.to_string()).unwrap();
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
    let all = animals::detections(store).unwrap();
    let mut seen = BTreeSet::new();
    for d in &all {
        if !seen.insert(d.source_id.clone()) {
            continue;
        }
        let mut context = json!({"faces":[],"face_aliases":{},"ocr":[],"coordinate_space":"normalized-oriented-top-left","animal_scene_contract":scene::VERSION,"animal_source_id":d.source_id,"animal_aliases":{"A1":d.id},"animals":[{"id":"A1","box":d.box_normalized,"species_candidates":d.species_candidates,"detector_generation":d.generation}]});
        let mut body = json!({"medium":"photograph","layout":"single_scene","visible":[{"subject":"dog","detail":"A dog stands on the ground.","face_id":null}],"documentary":[],"uncertainties":[],"animal_observations":[{"animal_id":"A1","scene_status":"physical","detail":"The dog stands on the ground.","visible_refs":[0],"mirror_or_uncertain_reflection":false,"interactions":[]}]});

        if let Some(other) = all
            .iter()
            .find(|x| x.id != d.id && x.source_id == d.source_id)
        {
            context["animal_aliases"]["A2"] = json!(other.id);
            context["animals"].as_array_mut().unwrap().push(json!({"id":"A2","box":other.box_normalized,"species_candidates":other.species_candidates,"detector_generation":other.generation}));
            body["visible"].as_array_mut().unwrap().push(
                json!({"subject":"dog","detail":"Another dog stands alongside it.","face_id":null}),
            );
            body["animal_observations"].as_array_mut().unwrap().push(json!({"animal_id":"A2","scene_status":"physical","detail":"Another dog stands alongside it.","visible_refs":[1],"mirror_or_uncertain_reflection":false,"interactions":[]}));
        }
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
        // Reconcile/export step timings (`dossier-*`) record time, not model work.
        "ledger": collect("SELECT json_array(id,phase,started_ms,elapsed_ms,status,detail) FROM runtime_ledger WHERE phase NOT LIKE 'dossier-%' ORDER BY id"),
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
        let refused = if owner {
            scouting::feedback(&live, "owner", json!({"person":null}))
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
            .map(|_| ())
        };
        let error = refused.unwrap_err().to_string();
        assert!(error.starts_with("review_closed:"), "{error}");
        fs::write(release, b"edited").unwrap();
    })
}

/// Edits during analysis are refused, so a dispatch already running is not
/// interrupted and every named crop is embedded.
fn edit_during_dispatch_is_refused(startup: bool) {
    let root = tempfile::tempdir().unwrap();
    let (store, people) = fixture(root.path(), 2);
    configure(&store, root.path());
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    named_pair(&store);
    continue_analysis(&store);
    let worker = live_edit_worker(root.path(), startup);
    let edit = clear_live_selection(&store, &worker, startup);
    let status = cli::run_configured_for_dossier(&store, &worker).unwrap();
    edit.join().unwrap();
    assert_eq!(status.state, "experimental", "{}", status.reason);
    assert_eq!(status.appearances, 2);
    assert!(!status.reason.contains("Concurrent saved changes"));
    let calls = fs::read_to_string(worker.with_extension("calls")).unwrap();
    assert_eq!(calls.lines().count(), 2);
    let snapshot = store.snapshot().unwrap();
    let jobs: (i64, i64) = snapshot.query_row("SELECT count(*),sum(attempts) FROM observations WHERE stage='animal_embedding' AND status='done'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(jobs, (2, 2));
}

#[test]
fn pet_name_clear_during_dispatch_is_refused_and_every_crop_is_embedded() {
    edit_during_dispatch_is_refused(false);
}

#[test]
fn owner_clear_during_startup_is_refused_and_every_crop_is_embedded() {
    edit_during_dispatch_is_refused(true);
}

fn run_cli_refused(root: &Path, args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .arg("--work")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("review_closed:"), "{error}");
}

#[test]
fn feedback_and_undo_after_continue_are_refused_and_leave_the_report_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let (store, people) = fixture(root.path(), 1);
    physical_scenes(&store);
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    continue_analysis(&store);
    let initial = publication::export(&store).unwrap();
    let before = work_snapshot(&store);
    let people_before = scouting::people(&store).unwrap();
    let work = store.root.clone();
    drop(store);
    run_cli_refused(
        &work,
        &[
            "feedback",
            "name",
            "--json",
            &json!({"person":people[1],"label":"Sam Morgan"}).to_string(),
        ],
    );
    run_cli_refused(&work, &["undo"]);
    run_cli_refused(
        &work,
        &[
            "animal-feedback",
            "--json",
            &json!({"action":"undo","expected_revision":"fictional"}).to_string(),
        ],
    );
    let store = Store::open(&work).unwrap();
    let people_after = scouting::people(&store).unwrap();
    assert_eq!(
        serde_json::to_value(&people_after).unwrap(),
        serde_json::to_value(&people_before).unwrap()
    );
    assert_eq!(work_snapshot(&store), before);
    assert_eq!(
        store.get("dossier_latest").unwrap().as_deref(),
        initial["publication_id"].as_str()
    );
    // A repeated export makes the same report: nothing changed.
    assert_eq!(publication::export(&store).unwrap(), initial);
}

fn review_with_model(
    root: &Path,
    assignments: &[Option<usize>],
    cross_day: bool,
) -> (Store, Vec<String>, Vec<String>) {
    model_fixture(root, assignments, cross_day, false)
}

fn model_fixture(
    root: &Path,
    assignments: &[Option<usize>],
    cross_day: bool,
    pair: bool,
) -> (Store, Vec<String>, Vec<String>) {
    let (store, people) = scene_fixture(root, assignments.len() - usize::from(pair), pair, true);
    scouting::feedback(&store, "owner", json!({"person":people[0]})).unwrap();
    feedback::prepare(&store, Path::new("/unavailable-fixture-worker"), 0).unwrap();
    let (_, policy) = configure(&store, root);
    let cross_cluster = (policy.uncertain_cosine + policy.merge_cosine) / 2.;
    let mut detections = animals::detections(&store).unwrap();
    if pair {
        let shared = detections
            .iter()
            .find(|a| {
                detections
                    .iter()
                    .any(|b| b.id != a.id && b.source_id == a.source_id)
            })
            .unwrap()
            .source_id
            .clone();
        detections.sort_by_key(|d| d.source_id != shared);
    }
    let ids: Vec<_> = detections.iter().map(|d| d.id.clone()).collect();
    let review = feedback::review(&store).unwrap();
    let groups = ids
        .iter()
        .map(|id| {
            review
                .groups
                .iter()
                .find(|g| g.members.contains(id))
                .unwrap()
                .id
                .clone()
        })
        .collect();
    physical_scenes(&store);
    let mut index = index::build(&store).unwrap();
    let scenes = scene::augment(&store, &mut index).unwrap().inputs;
    let rows: Vec<_> = detections
        .iter()
        .enumerate()
        .filter_map(|(n, d)| {
            let cluster = assignments[n]?;
            Some(Appearance {
                observation_id: d.id.clone(),
                source_id: d.source_id.clone(),
                species: animals::Species::Dog,
                day: cross_day
                    .then(|| format!("2024-01-{:02}", n + 1 - usize::from(pair && n > 0))),
                generation: policy.generation.clone(),
                box_normalized: d.box_normalized,
                detection_confidence: d.detection_confidence,
                scene: scenes
                    .iter()
                    .find(|s| s.observation_id == d.id)
                    .unwrap()
                    .scene
                    .clone(),
                vector: if cluster == 0 {
                    vec![1., 0.]
                } else {
                    vec![cross_cluster, (1. - cross_cluster * cross_cluster).sqrt()]
                },
            })
        })
        .collect();
    let model = identity::group(&rows, &policy, None).unwrap();
    store
        .set(
            "animal_appearances_current",
            &serde_json::to_string(&rows).unwrap(),
        )
        .unwrap();
    store
        .set(
            "animal_identity_model_current",
            &serde_json::to_string(&model).unwrap(),
        )
        .unwrap();
    identity::persist(&store, &model).unwrap();
    (store, groups, ids)
}

#[test]
fn report_respects_dismissals_and_keeps_merged_detection_only_sightings_on_one_card() {
    use feedback::Feedback;
    for (model, first) in [
        (vec![Some(0), None, Some(0)], 1),
        (vec![Some(0), Some(1), Some(0), Some(1), None], 2),
    ] {
        for (left, right) in [(0, 1), (1, 0)] {
            let root = tempfile::tempdir().unwrap();
            let (store, groups, ids) = review_with_model(root.path(), &model, true);
            let review = feedback::review(&store).unwrap();
            let dismissed = feedback::apply(
                &store,
                &Feedback::Review {
                    keep: groups[left].clone(),
                    merging: vec![],
                    label: Some(String::new()),
                    dismissed: BTreeSet::from([groups[right].clone()]),
                    expected_revision: review.revision,
                },
            )
            .unwrap();
            let merged = feedback::apply(
                &store,
                &Feedback::Edit {
                    keep: groups[first].clone(),
                    merging: groups[first + 1..].to_vec(),
                    label: Some("Milo".into()),
                    expected_revision: dismissed.revision,
                },
            )
            .unwrap();
            let report = publication::derive(&store).unwrap().1;
            assert_eq!(
                report.animals.len(),
                1,
                "model {model:?}, rejected {left} -> {right}"
            );
            let pet = &report.animals[0];
            assert_eq!(pet.display_label, "Milo");
            assert_eq!(
                pet.occurrences
                    .iter()
                    .map(|o| o.observation_id.clone())
                    .collect::<BTreeSet<_>>(),
                ids[first..].iter().cloned().collect(),
                "model {model:?}, rejected {left} -> {right}"
            );
            assert_eq!(
                pet.occurrences
                    .iter()
                    .filter(|o| o.participant_link)
                    .count(),
                1
            );
            feedback::apply(
                &store,
                &Feedback::Undo {
                    expected_revision: merged.revision,
                },
            )
            .unwrap();
            assert!(publication::derive(&store).unwrap().1.animals.is_empty());
        }
    }
}

#[test]
fn report_suppresses_dismissed_uncertain_links_and_restores_them_on_undo() {
    check_dismissed_links(&[Some(0), Some(0)], false);
    // Both pets acquire additional sightings the user never saw in the editor.
    check_dismissed_links(&[Some(0), Some(1), Some(0), Some(1)], true);
}

fn check_dismissed_links(model: &[Option<usize>], cross_day: bool) {
    use feedback::Feedback;
    let root = tempfile::tempdir().unwrap();
    let (store, groups, _) = review_with_model(root.path(), model, cross_day);
    let mut review = feedback::review(&store).unwrap();
    for (i, label) in ["Milo", "Otis"].iter().enumerate() {
        review = feedback::apply(
            &store,
            &Feedback::Edit {
                keep: groups[i].clone(),
                merging: vec![],
                label: Some((*label).into()),
                expected_revision: review.revision,
            },
        )
        .unwrap();
    }
    let links = || {
        let pets = publication::derive(&store).unwrap().1.animals;
        assert_eq!(pets.len(), 2);
        pets.iter()
            .map(|p| p.uncertain_associations.len())
            .sum::<usize>()
    };
    let before = links();
    assert!(before >= 2);
    let saved = feedback::apply(
        &store,
        &Feedback::Review {
            keep: groups[0].clone(),
            merging: vec![],
            label: Some("Milo".into()),
            dismissed: BTreeSet::from([groups[1].clone()]),
            expected_revision: review.revision,
        },
    )
    .unwrap();
    assert_eq!(links(), 0);
    feedback::apply(
        &store,
        &Feedback::Undo {
            expected_revision: saved.revision,
        },
    )
    .unwrap();
    assert_eq!(links(), before);
}

#[test]
fn a_same_frame_conflict_between_unselected_dogs_cannot_break_a_reviewed_merge() {
    use feedback::Feedback;
    // The cached model groups AC and BDF. A and B share a photo, E is detection-only.
    for (left, right) in [(0, 5), (5, 0)] {
        let temp = tempfile::tempdir().unwrap();
        let (store, groups, ids) = model_fixture(
            temp.path(),
            &[Some(0), Some(1), Some(0), Some(1), None, Some(1)],
            true,
            true,
        );
        let original = identity::current(&store).unwrap().unwrap();
        assert_eq!(original.cannot_links.len(), 1);
        let current = feedback::review(&store).unwrap();
        let dismissed = feedback::apply(
            &store,
            &Feedback::Review {
                keep: groups[left].clone(),
                merging: vec![],
                label: Some(String::new()),
                dismissed: BTreeSet::from([groups[right].clone()]),
                expected_revision: current.revision,
            },
        )
        .unwrap();
        let saved = feedback::apply(
            &store,
            &Feedback::Edit {
                keep: groups[2].clone(),
                merging: groups[3..5].to_vec(),
                label: Some("Milo".into()),
                expected_revision: dismissed.revision,
            },
        )
        .unwrap();
        let expected: BTreeSet<_> = ids[2..5].iter().cloned().collect();
        drop(store);
        let store = Store::open(&temp.path().join("run")).unwrap();
        let (index, report) = publication::derive(&store).unwrap();
        assert_eq!(report.animals.len(), 1);
        assert_eq!(report.animals[0].display_label, "Milo");
        assert_eq!(
            report.animals[0]
                .occurrences
                .iter()
                .map(|o| o.observation_id.clone())
                .collect::<BTreeSet<_>>(),
            expected
        );
        assert_eq!(
            library_atlas::prediction::scope::named_animal_observation_ids(&store, &index).unwrap(),
            expected
        );
        feedback::apply(
            &store,
            &Feedback::Undo {
                expected_revision: saved.revision,
            },
        )
        .unwrap();
        assert!(publication::derive(&store).unwrap().1.animals.is_empty());
        assert_eq!(identity::current(&store).unwrap().unwrap(), original);
    }
}

#[test]
fn ownerless_review_has_no_eligible_pet_cards() {
    let temp = tempfile::tempdir().unwrap();
    let (store, _) = scene_fixture(temp.path(), 1, false, false);
    name_detection(&store, &animals::detections(&store).unwrap()[0].id);
    assert!(feedback::review(&store).unwrap().groups[0].label.is_some());
    continue_analysis(&store);
    let (index, report) = publication::derive(&store).unwrap();
    assert!(report.animals.is_empty());
    assert!(
        library_atlas::prediction::scope::named_animal_observation_ids(&store, &index)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn review_sequence_preserves_dismissals_and_names_across_model_generations() {
    use feedback::Feedback;
    for (left, right) in [(0, 1), (1, 0)] {
        let root = tempfile::tempdir().unwrap();
        let (store, groups, ids) = model_fixture(root.path(), &[Some(0); 3], true, false);
        let mut frozen: Value =
            serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap();
        frozen["generation"] = json!("earlier-generation");
        store
            .set("animal-review-state-1", &frozen.to_string())
            .unwrap();
        let before = feedback::review(&store).unwrap();
        let first = feedback::apply(
            &store,
            &Feedback::Review {
                keep: groups[left].clone(),
                label: Some("Milo".into()),
                merging: vec![],
                dismissed: BTreeSet::from([groups[right].clone()]),
                expected_revision: before.revision,
            },
        )
        .unwrap();
        let second = feedback::apply(
            &store,
            &Feedback::Edit {
                keep: groups[right].clone(),
                label: Some("Otis".into()),
                merging: vec![],
                expected_revision: first.revision,
            },
        )
        .unwrap();
        let pets = publication::derive(&store).unwrap().1.animals;
        assert_eq!(pets.len(), 2);
        for (name, i) in [("Milo", left), ("Otis", right)] {
            let card = pets.iter().find(|p| p.display_label == name).unwrap();
            assert_eq!(card.occurrences.len(), 1);
            assert_eq!(card.occurrences[0].observation_id, ids[i]);
        }
        feedback::apply(
            &store,
            &Feedback::Undo {
                expected_revision: second.revision,
            },
        )
        .unwrap();
        let pets = publication::derive(&store).unwrap().1.animals;
        assert_eq!(pets.len(), 1);
        assert_eq!(pets[0].occurrences.len(), 1);
    }
}

#[test]
fn review_sequence_does_not_create_physical_links_between_bystanders() {
    use feedback::Feedback;
    for (left, right) in [(0, 1), (1, 0)] {
        let root = tempfile::tempdir().unwrap();
        let (store, groups, ids) = model_fixture(
            root.path(),
            &[Some(0), Some(1), Some(0), Some(1), Some(0), Some(1)],
            true,
            false,
        );
        let model = identity::current(&store).unwrap().unwrap();
        let original = feedback::review(&store).unwrap();
        let rejected = feedback::apply(
            &store,
            &Feedback::Review {
                keep: groups[left].clone(),
                label: None,
                merging: vec![],
                dismissed: BTreeSet::from([groups[right].clone()]),
                expected_revision: original.revision,
            },
        )
        .unwrap();
        let merged = feedback::apply(
            &store,
            &Feedback::Edit {
                keep: groups[2].clone(),
                merging: vec![groups[3].clone()],
                label: Some("Milo".into()),
                expected_revision: rejected.revision,
            },
        )
        .unwrap();
        let reviewed = feedback::bridge(&store, &model).unwrap();
        let together = |a: usize, b: usize| {
            reviewed
                .groups
                .iter()
                .any(|g| g.members.contains(&ids[a]) && g.members.contains(&ids[b]))
        };
        assert!(together(2, 3));
        assert!(!together(0, 1));
        assert!(!together(4, 5));
        let report = publication::derive(&store).unwrap().1;
        assert_eq!(report.animals.len(), 1);
        assert_eq!(report.animals[0].occurrences.len(), 2);
        feedback::apply(
            &store,
            &Feedback::Undo {
                expected_revision: merged.revision,
            },
        )
        .unwrap();
        assert_eq!(
            feedback::bridge(&store, &model)
                .unwrap()
                .groups
                .iter()
                .map(|g| &g.members)
                .collect::<BTreeSet<_>>(),
            model.groups.iter().map(|g| &g.members).collect()
        );
    }
}

#[test]
fn report_preserves_each_named_sighting_once_across_model_changes_and_undo() {
    use feedback::Feedback;
    for variant in [
        "unchanged",
        "generation",
        "current_veto",
        "both_veto",
        "regrouped_veto",
    ] {
        for keep in [0, 1] {
            let root = tempfile::tempdir().unwrap();
            let (store, groups, ids) =
                model_fixture(root.path(), &[Some(0), Some(1), None], true, false);
            if variant == "generation" {
                let mut saved: Value =
                    serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap())
                        .unwrap();
                saved["generation"] = json!("older");
                store
                    .set("animal-review-state-1", &saved.to_string())
                    .unwrap();
            }
            let before = feedback::review(&store).unwrap();
            let first = feedback::apply(
                &store,
                &Feedback::Edit {
                    keep: groups[2].clone(),
                    merging: vec![],
                    label: Some("Otis".into()),
                    expected_revision: before.revision,
                },
            )
            .unwrap();
            let merged = feedback::apply(
                &store,
                &Feedback::Edit {
                    keep: groups[keep].clone(),
                    merging: vec![groups[1 - keep].clone()],
                    label: Some("Milo".into()),
                    expected_revision: first.revision,
                },
            )
            .unwrap();
            drop(store);
            let store = Store::open(&root.path().join("run")).unwrap();
            let check = |with_milo: bool, separate: bool| {
                let report = publication::derive(&store).unwrap().1;
                let mut observations: Vec<_> = report
                    .animals
                    .iter()
                    .flat_map(|card| {
                        card.occurrences
                            .iter()
                            .map(|o| (o.observation_id.clone(), card.display_label.clone()))
                    })
                    .collect();
                observations.sort();
                let mut expected = vec![(ids[2].clone(), "Otis".to_owned())];
                if with_milo {
                    expected.extend(ids[..2].iter().map(|id| (id.clone(), "Milo".to_owned())));
                }
                expected.sort();
                assert_eq!(observations, expected, "{variant} keep {keep}");
                let cards = report
                    .animals
                    .iter()
                    .filter(|c| c.display_label == "Milo")
                    .count();
                assert_eq!(
                    cards,
                    if !with_milo {
                        0
                    } else if separate {
                        2
                    } else {
                        1
                    },
                    "{variant}"
                );
            };
            assert_eq!(feedback::review(&store).unwrap().revision, merged.revision);
            check(true, variant == "generation");
            if variant.ends_with("_veto") {
                let mut model = identity::current(&store).unwrap().unwrap();
                model.cannot_links.insert((ids[0].clone(), ids[1].clone()));
                identity::persist(&store, &model).unwrap();
                if variant == "both_veto" {
                    store
                        .set(
                            "animal_identity_model_current",
                            &serde_json::to_string(&model).unwrap(),
                        )
                        .unwrap();
                }
                if variant == "regrouped_veto" {
                    // The original model itself can group two sightings now known to conflict.
                    let mut rows: Vec<Appearance> = serde_json::from_str(
                        &store.get("animal_appearances_current").unwrap().unwrap(),
                    )
                    .unwrap();
                    rows[1].vector = rows[0].vector.clone();
                    let regrouped = identity::group(&rows, &model.policy, None).unwrap();
                    assert_eq!(regrouped.groups.len(), 1);
                    store
                        .set(
                            "animal_identity_model_current",
                            &serde_json::to_string(&regrouped).unwrap(),
                        )
                        .unwrap();
                }
            }
            let updated = feedback::review(&store).unwrap();
            assert_eq!(
                updated.groups.iter().any(|g| g.has_conflicting_sightings),
                variant.ends_with("_veto")
            );
            let original = store.get("animal_identity_model_current").unwrap();
            check(true, variant != "unchanged");
            let undone = feedback::apply(
                &store,
                &Feedback::Undo {
                    expected_revision: updated.revision,
                },
            )
            .unwrap();
            check(false, false);
            assert_eq!(
                undone
                    .groups
                    .iter()
                    .filter_map(|g| g.label.as_deref())
                    .collect::<Vec<_>>(),
                ["Otis"]
            );
            assert_eq!(
                store.get("animal_identity_model_current").unwrap(),
                original
            );
        }
    }
}

#[path = "support/feedback_invariants.rs"]
mod feedback_invariants;

#[test]
fn conflict_with_implicitly_added_member() {
    use feedback::Feedback;
    let root = tempfile::tempdir().unwrap();
    let (store, groups, ids) = model_fixture(root.path(), &[Some(0), Some(1), Some(0)], true, true);
    let mut rows: Vec<Appearance> =
        serde_json::from_str(&store.get("animal_appearances_current").unwrap().unwrap()).unwrap();
    let full_model = identity::current(&store).unwrap().unwrap();
    assert_eq!(full_model.cannot_links.len(), 1);
    assert_eq!(rows[0].source_id, rows[1].source_id);
    rows.remove(1);
    let partial = identity::group(&rows, &full_model.policy, None).unwrap();
    assert_eq!(partial.groups.len(), 1);
    store
        .set(
            "animal_identity_model_current",
            &serde_json::to_string(&partial).unwrap(),
        )
        .unwrap();
    let before = feedback::review(&store).unwrap();
    assert!(
        before
            .groups
            .iter()
            .find(|g| g.id == groups[1])
            .unwrap()
            .incompatible_groups
            .contains(&groups[0])
    );
    let merged = feedback::apply(
        &store,
        &Feedback::Edit {
            keep: groups[1].clone(),
            merging: vec![groups[2].clone()],
            label: Some("Milo".into()),
            expected_revision: before.revision,
        },
    )
    .unwrap();
    assert!(
        merged
            .groups
            .iter()
            .find(|g| g.id == groups[1])
            .unwrap()
            .incompatible_groups
            .contains(&groups[0])
    );
    let report = publication::derive(&store).unwrap().1;
    let cards: Vec<_> = report
        .animals
        .iter()
        .map(|g| {
            (
                g.display_label.as_str(),
                g.occurrences
                    .iter()
                    .map(|o| {
                        (
                            ids.iter().position(|id| *id == o.observation_id).unwrap(),
                            o.source_id.clone(),
                            o.participant_link,
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect();

    assert!(cards.iter().all(|(_, v)| v.iter().all(|(n, _, _)| *n != 0)));
}

#[test]
fn same_frame_agreeing_caches() {
    use feedback::Feedback;
    let root = tempfile::tempdir().unwrap();
    let (store, groups, ids) = model_fixture(root.path(), &[Some(0), None, Some(0)], true, true);
    let model = identity::current(&store).unwrap().unwrap();
    assert_eq!(model.cannot_links.len(), 0);
    assert_eq!(model.groups.len(), 1);
    let before = feedback::review(&store).unwrap();
    assert!(
        before
            .groups
            .iter()
            .find(|g| g.id == groups[1])
            .unwrap()
            .incompatible_groups
            .contains(&groups[0])
    );
    let merged = feedback::apply(
        &store,
        &Feedback::Edit {
            keep: groups[1].clone(),
            merging: vec![groups[2].clone()],
            label: Some("Milo".into()),
            expected_revision: before.revision,
        },
    )
    .unwrap();
    assert!(
        merged
            .groups
            .iter()
            .find(|g| g.id == groups[1])
            .unwrap()
            .incompatible_groups
            .contains(&groups[0])
    );
    let report = publication::derive(&store).unwrap().1;
    let cards: Vec<_> = report
        .animals
        .iter()
        .map(|g| {
            (
                g.display_label.as_str(),
                g.occurrences
                    .iter()
                    .map(|o| {
                        (
                            ids.iter().position(|id| *id == o.observation_id).unwrap(),
                            o.source_id.clone(),
                            o.participant_link,
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect();

    assert!(cards.iter().all(|(_, v)| v.iter().all(|(n, _, _)| *n != 0)));
}

#[test]
fn dismissed_agreeing_caches() {
    use feedback::Feedback;
    for (left, right) in [(0, 1), (1, 0)] {
        let root = tempfile::tempdir().unwrap();
        let (store, groups, ids) =
            model_fixture(root.path(), &[Some(0), None, Some(0)], true, false);
        let model = identity::current(&store).unwrap().unwrap();
        assert_eq!(model.cannot_links.len(), 0);
        assert_eq!(model.groups.len(), 1);
        let before = feedback::review(&store).unwrap();
        let dismissed = feedback::apply(
            &store,
            &Feedback::Review {
                keep: groups[left].clone(),
                merging: vec![],
                label: None,
                dismissed: BTreeSet::from([groups[right].clone()]),
                expected_revision: before.revision,
            },
        )
        .unwrap();
        let merged = feedback::apply(
            &store,
            &Feedback::Edit {
                keep: groups[1].clone(),
                merging: vec![groups[2].clone()],
                label: Some("Milo".into()),
                expected_revision: dismissed.revision,
            },
        )
        .unwrap();
        assert!(
            merged
                .groups
                .iter()
                .find(|g| g.id == groups[1])
                .unwrap()
                .incompatible_groups
                .contains(&groups[0])
        );
        let report = publication::derive(&store).unwrap().1;
        let cards: Vec<_> = report
            .animals
            .iter()
            .map(|g| {
                (
                    g.display_label.as_str(),
                    g.occurrences
                        .iter()
                        .map(|o| {
                            (
                                ids.iter().position(|id| *id == o.observation_id).unwrap(),
                                o.source_id.clone(),
                                o.participant_link,
                            )
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();

        assert!(cards.iter().all(|(_, v)| v.iter().all(|(n, _, _)| *n != 0)));
    }
}

#[test]
fn alias_cleared() {
    use feedback::Feedback;
    let root = tempfile::tempdir().unwrap();
    let (store, _groups, _ids) = model_fixture(root.path(), &[Some(0)], true, false);
    let model = identity::current(&store).unwrap().unwrap();
    let mut saved: Value =
        serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap();
    saved["groups"] = json!([]);
    saved["observations"] = json!([]);
    store
        .set("animal-review-state-1", &saved.to_string())
        .unwrap();
    identity::set_name(&store, &model.groups[0].id, "Imported").unwrap();
    let before = feedback::review(&store).unwrap();
    assert_eq!(before.groups[0].label.as_deref(), Some("Imported"));
    let edited = feedback::apply(
        &store,
        &Feedback::Edit {
            keep: before.groups[0].id.clone(),
            merging: vec![],
            label: Some(String::new()),
            expected_revision: before.revision,
        },
    )
    .unwrap();
    assert_eq!(edited.groups[0].label, None);
    let after = feedback::apply(
        &store,
        &Feedback::Visibility {
            groups: vec![edited.groups[0].id.clone()],
            hidden: true,
            expected_revision: edited.revision,
        },
    )
    .unwrap();
    assert_eq!(after.hidden.len(), 1);
    let report = publication::derive(&store).unwrap().1;
    assert!(
        report.animals.is_empty(),
        "{:?}",
        report
            .animals
            .iter()
            .map(|g| g.display_label.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn hide_disconnected_automatic_collapse() {
    use feedback::Feedback;
    let root = tempfile::tempdir().unwrap();
    let (store, _groups, ids) =
        model_fixture(root.path(), &[Some(0), Some(0), Some(0)], true, false);
    let model = identity::current(&store).unwrap().unwrap();
    assert_eq!(model.groups.len(), 1);
    let mut saved: Value =
        serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap();
    saved["groups"] = json!([]);
    saved["observations"] = json!([]);
    store
        .set("animal-review-state-1", &saved.to_string())
        .unwrap();
    let mut rows: Vec<Appearance> =
        serde_json::from_str(&store.get("animal_appearances_current").unwrap().unwrap()).unwrap();
    rows[0].vector = vec![0., 1.];
    let mut revised = identity::group(&rows, &model.policy, None).unwrap();
    revised
        .cannot_links
        .insert((ids[0].clone(), ids[1].clone()));
    identity::persist(&store, &revised).unwrap();
    let before = feedback::review(&store).unwrap();
    assert_eq!(before.groups.len(), 3);
    let a = before
        .groups
        .iter()
        .find(|g| g.members.contains(&ids[0]))
        .unwrap()
        .id
        .clone();
    let after = feedback::apply(
        &store,
        &Feedback::Visibility {
            groups: vec![a.clone()],
            hidden: true,
            expected_revision: before.revision,
        },
    )
    .unwrap();
    assert_eq!(after.hidden, vec![a]);
    assert_eq!(after.groups.len(), 3);
}

#[test]
fn duplicate_hides_are_undone() {
    use feedback::Feedback;
    let root = tempfile::tempdir().unwrap();
    let (store, groups, _ids) = model_fixture(root.path(), &[None, None], true, false);
    let a = groups[0].clone();
    let b = groups[1].clone();
    let apply = |action| feedback::apply(&store, &action).unwrap();
    let before = feedback::review(&store).unwrap();
    let named = apply(Feedback::Edit {
        keep: a.clone(),
        merging: vec![],
        label: Some("Milo".to_owned()),
        expected_revision: before.revision,
    });
    let cleared = apply(Feedback::Edit {
        keep: a.clone(),
        merging: vec![],
        label: Some(String::new()),
        expected_revision: named.revision,
    });
    let hidden = apply(Feedback::Visibility {
        groups: vec![a.clone()],
        hidden: true,
        expected_revision: cleared.revision,
    });
    let undone = apply(Feedback::Undo {
        expected_revision: hidden.revision,
    });
    assert!(undone.hidden.is_empty());
    let merged = apply(Feedback::Edit {
        keep: a.clone(),
        merging: vec![b.clone()],
        label: Some(String::new()),
        expected_revision: undone.revision,
    });
    let hidden = apply(Feedback::Visibility {
        groups: vec![a.clone()],
        hidden: true,
        expected_revision: merged.revision,
    });
    let undone_1 = apply(Feedback::Undo {
        expected_revision: hidden.revision,
    });
    let undone_2 = apply(Feedback::Undo {
        expected_revision: undone_1.revision,
    });

    let restored = apply(Feedback::Visibility {
        groups: vec![a.clone()],
        hidden: false,
        expected_revision: undone_2.revision,
    });
    assert_eq!(restored.hidden, vec![b]);
}

#[test]
fn model_cannot_inherit_a_name_when_its_only_named_anchor_lacks_physical_support() {
    for gap in ["missing", "generation", "scene"] {
        let root = tempfile::tempdir().unwrap();
        let (store, groups, ids) = model_fixture(root.path(), &[Some(0), Some(0)], true, false);
        let ready = feedback::review(&store).unwrap();
        feedback::apply(
            &store,
            &feedback::Feedback::Edit {
                keep: groups[0].clone(),
                merging: vec![],
                label: Some("Milo".into()),
                expected_revision: ready.revision,
            },
        )
        .unwrap();
        let mut rows: Vec<Appearance> =
            serde_json::from_str(&store.get("animal_appearances_current").unwrap().unwrap())
                .unwrap();
        match gap {
            "missing" => {
                rows.remove(0);
            }
            "generation" => rows[0].generation = "different".into(),
            _ => {
                let source = rows[0].source_id.clone();
                store
                    .seed("DELETE FROM visual_jobs WHERE asset=?", [source])
                    .unwrap();
                rows[0].scene.status = animals::SceneStatus::Unknown;
            }
        }
        store
            .set(
                "animal_appearances_current",
                &serde_json::to_string(&rows).unwrap(),
            )
            .unwrap();
        drop(store);
        let s = Store::open(&root.path().join("run")).unwrap();
        let mut index = index::build(&s).unwrap();
        library_atlas::prediction::scope::configure(&s, &mut index, &[]).unwrap();
        assert_eq!(
            library_atlas::prediction::scope::named_animal_observation_ids(&s, &index).unwrap(),
            BTreeSet::from([ids[0].clone()]),
            "{gap}"
        );
        let report = publication::derive(&s).unwrap().1;
        let named: Vec<_> = report
            .animals
            .iter()
            .flat_map(|card| {
                card.occurrences
                    .iter()
                    .map(|o| (&o.observation_id, card.display_label.as_str()))
            })
            .collect();
        assert_eq!(named, vec![(&ids[0], "Milo")], "{gap}");
    }
}

fn review_change(
    store: &Store,
    keep: &str,
    label: Option<&str>,
    merge: Option<&str>,
    dismiss: Option<&str>,
) -> feedback::Review {
    feedback::apply(
        store,
        &feedback::Feedback::Review {
            keep: keep.to_owned(),
            label: label.map(str::to_owned),
            merging: merge.into_iter().map(str::to_owned).collect(),
            dismissed: dismiss.into_iter().map(str::to_owned).collect(),
            expected_revision: feedback::review(store).unwrap().revision,
        },
    )
    .unwrap()
}

#[test]
fn hidden_merged_pet_does_not_create_an_empty_report_group() {
    for model in [
        [Some(0), Some(0), Some(1)],
        [Some(0), None, Some(1)],
        [Some(0), Some(1), None],
        [Some(0), Some(0), Some(0)],
    ] {
        let root = tempfile::tempdir().unwrap();
        let (store, groups, ids) = review_with_model(root.path(), &model, true);
        review_change(&store, &groups[2], Some("Milo"), None, None);
        let merged = review_change(&store, &groups[0], None, Some(&groups[1]), None);
        feedback::apply(
            &store,
            &feedback::Feedback::Visibility {
                groups: vec![groups[0].clone()],
                hidden: true,
                expected_revision: merged.revision,
            },
        )
        .unwrap();
        drop(store);
        let s = Store::open(&root.path().join("run")).unwrap();
        let pets = publication::derive(&s).unwrap().1.animals;
        assert_eq!(pets.len(), 1);
        assert_eq!(pets[0].display_label, "Milo");
        assert_eq!(pets[0].occurrences.len(), 1);
        assert_eq!(pets[0].occurrences[0].observation_id, ids[2]);
    }
}

#[test]
fn different_dogs_in_one_photo_can_be_dismissed_and_selected_respectively() {
    let root = tempfile::tempdir().unwrap();
    let (store, groups, ids) = model_fixture(root.path(), &[None, None, None], true, true);
    let before = feedback::review(&store).unwrap();
    let get = |idx: usize| before.groups.iter().find(|g| g.id == groups[idx]).unwrap();
    assert!(get(2).incompatible_groups.is_empty());
    assert!(get(0).incompatible_groups.contains(&groups[1]));
    review_change(
        &store,
        &groups[2],
        Some("Milo"),
        Some(&groups[1]),
        Some(&groups[0]),
    );
    drop(store);
    let s = Store::open(&root.path().join("run")).unwrap();
    let saved = feedback::review(&s).unwrap();
    let milo = saved
        .groups
        .iter()
        .find(|g| g.label.as_deref() == Some("Milo"))
        .unwrap();
    assert_eq!(
        milo.members,
        BTreeSet::from([ids[1].clone(), ids[2].clone()])
    );
    assert!(milo.dismissed.contains(&ids[0]));
}

#[test]
fn undo_preserves_dormant_visibility_across_temporary_identity_edits() {
    for action in ["rename", "dismiss", "merge", "clear and merge"] {
        let root = tempfile::tempdir().unwrap();
        let (s, groups, _) = review_with_model(root.path(), &[None, None, None], true);
        let a = &groups[0];
        let undo = |s: &Store| {
            feedback::apply(
                s,
                &feedback::Feedback::Undo {
                    expected_revision: feedback::review(s).unwrap().revision,
                },
            )
            .unwrap()
        };
        review_change(&s, a, Some("Milo"), None, None);
        let cleared = review_change(&s, a, Some(""), None, None);
        feedback::apply(
            &s,
            &feedback::Feedback::Visibility {
                groups: vec![a.clone()],
                hidden: true,
                expected_revision: cleared.revision,
            },
        )
        .unwrap();
        assert!(undo(&s).hidden.is_empty());
        let (label, merge, dismiss) = match action {
            "rename" => (Some("Otis"), None, None),
            "dismiss" => (None, None, Some(groups[2].as_str())),
            "merge" => (None, Some(groups[1].as_str()), None),
            _ => (Some(""), Some(groups[1].as_str()), None),
        };
        review_change(&s, a, label, merge, dismiss);
        drop(s);
        let s = Store::open(&root.path().join("run")).unwrap();
        assert!(undo(&s).hidden.is_empty());
        assert_eq!(undo(&s).hidden, vec![a.clone()], "{action}");
    }
}

#[test]
fn late_model_alias_invalidates_editor_and_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _) = review_with_model(root.path(), &[Some(0), Some(0)], true);
    let model = identity::current(&store).unwrap().unwrap();
    let mut saved: Value =
        serde_json::from_str(&store.get("animal-review-state-1").unwrap().unwrap()).unwrap();
    saved["groups"] = json!([]);
    saved["observations"] = json!([]);
    store
        .set("animal-review-state-1", &saved.to_string())
        .unwrap();
    let read = || library_atlas::review::snapshot(&store).unwrap();
    let before = read();
    identity::set_name(&store, &model.groups[0].id, "Imported").unwrap();
    let after = read();
    assert_eq!(after["animals"]["groups"][0]["label"], "Imported");
    assert_ne!(before["animals"]["revision"], after["animals"]["revision"]);
    assert_ne!(before["token"], after["token"]);
}

#[test]
fn report_drops_uncertainty_inside_merged_pets_and_across_dismissed_families() {
    for merge in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let model = if merge {
            vec![Some(0), Some(1)]
        } else {
            vec![Some(0), Some(1), Some(1)]
        };
        let (store, groups, _) = review_with_model(root.path(), &model, true);
        let original = identity::current(&store).unwrap().unwrap();
        assert!(!original.uncertain.is_empty());
        let other = groups[1].as_str();
        review_change(
            &store,
            &groups[0],
            Some("Milo"),
            merge.then_some(other),
            (!merge).then_some(other),
        );
        drop(store);
        let store = Store::open(&root.path().join("run")).unwrap();
        let pets = publication::derive(&store).unwrap().1.animals;
        assert_eq!(pets.len(), 1);
        assert_eq!(pets[0].occurrences.len(), if merge { 2 } else { 1 });
        assert!(pets[0].uncertain_associations.is_empty(), "merge={merge}");
    }
}

#[test]
fn legacy_alias_is_reviewed_before_publication_even_without_physical_coverage() {
    for frozen in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let (s, _, ids) = review_with_model(root.path(), &[Some(0)], true);
        if !frozen {
            let mut saved: Value =
                serde_json::from_str(&s.get("animal-review-state-1").unwrap().unwrap()).unwrap();
            saved["groups"] = json!([]);
            saved["observations"] = json!([]);
            s.set("animal-review-state-1", &saved.to_string()).unwrap();
        }
        let before = library_atlas::review::snapshot(&s).unwrap();
        let model = identity::current(&s).unwrap().unwrap();
        identity::set_name(&s, &model.groups[0].id, "Imported").unwrap();
        let after = library_atlas::review::snapshot(&s).unwrap();
        assert_eq!(after["animals"]["groups"][0]["label"], "Imported");
        assert_ne!(before["token"], after["token"]);
        s.set("animal_appearances_current", "[]").unwrap();
        let pets = publication::derive(&s).unwrap().1.animals;
        assert_eq!(pets.len(), 1);
        assert_eq!(pets[0].display_label, "Imported");
        assert_eq!(pets[0].occurrences[0].observation_id, ids[0]);
        let group = after["animals"]["groups"][0]["id"].as_str().unwrap();
        let cleared = review_change(&s, group, Some(""), None, None);
        assert_eq!(cleared.groups[0].label, None);
        assert!(publication::derive(&s).unwrap().1.animals.is_empty());
        let hidden = feedback::apply(
            &s,
            &feedback::Feedback::Visibility {
                groups: vec![group.to_owned()],
                hidden: true,
                expected_revision: cleared.revision,
            },
        )
        .unwrap();
        assert_eq!(hidden.hidden.len(), 1);
        let restored = feedback::apply(
            &s,
            &feedback::Feedback::Undo {
                expected_revision: hidden.revision,
            },
        )
        .unwrap();
        assert!(restored.hidden.is_empty());
        assert_eq!(restored.groups[0].label.as_deref(), Some("Imported"));
    }
}

#[test]
fn valid_model_does_not_require_a_second_readable_identity_cache() {
    let root = tempfile::tempdir().unwrap();
    let (s, groups, _) = review_with_model(root.path(), &[Some(0)], true);
    review_change(&s, &groups[0], Some("Milo"), None, None);
    s.set("animal_identity_current", "{").unwrap();
    let pets = publication::derive(&s).unwrap().1.animals;
    assert_eq!(pets.len(), 1);
    assert_eq!(pets[0].display_label, "Milo");
    let worker = root.path().join("worker.py");
    executable(&worker, WORKER);
    cli::run_configured_for_dossier(&s, &worker).unwrap();
    assert!(identity::current(&s).unwrap().is_some());
}
