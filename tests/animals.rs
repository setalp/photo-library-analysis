#![cfg(unix)]
mod support;
use library_atlas::{
    animals, inventory, model::digest, profile, sampling, scouting, store::Store, worker::Worker,
};
use serde_json::{Value, json};
use std::{fs, io::Write};
use support::FixtureStore;

const MOCK: &str = r#"#!/usr/bin/python3
import json, sys
from pathlib import Path
log = Path(__file__).with_suffix('.calls')
seen = {}
print(json.dumps({'ready':'atlas-native-v4'}),flush=True)
for line in sys.stdin:
    r=json.loads(line)
    assert r['operation']=='scout-multistage'
    with log.open('a') as f: f.write(json.dumps({'source':r['source_hash'],'stages':r['stages']})+'\n')
    out={}
    for stage in r['stages']:
        if stage=='animals':
            n=seen.get(r['source_hash'],0); seen[r['source_hash']]=n+1
            row={'box':[0.8 if n==0 else 0.1,0.2,0.4,0.5],'species_candidates':[{'species':'dog','score':0.9}], 'detection_confidence':0.9,'scene_status':'unknown','individual_identity':'unavailable','thumbnail':''}
            payload={'animals':[row], 'detector_version':'fixture-animal-r2'}
            schema='animal-detections-1'
        else:
            payload={stage:[]}; schema='faces-1' if stage=='faces' else 'ocr-1'
        out[stage]={'status':'complete','schema_version':schema,'payload':payload}
    print(json.dumps({'protocol':r['protocol'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','coordinate_space':'normalized-oriented-top-left','width':2000,'height':1500,'stages':out}),flush=True)
"#;

fn fixture(root: &std::path::Path, automatic: bool) -> Store {
    let archive = root.join("fixture.zip");
    let mut writer = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for index in 0..12 {
        writer
            .start_file(
                format!("animal-{index}.jpg"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer
            .write_all(format!("fictional animal image {index}").as_bytes())
            .unwrap();
    }
    writer.finish().unwrap();
    let mut store = Store::open(&root.join("run")).unwrap();
    let inv = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    if automatic {
        store.set("fresh_pipeline",&json!({"version":library_atlas::workflow::pipeline::RUN_VERSION,"archives":[],"percent":50.0,"native_digest":"","inference_digest":"","model_digest":"","requested_max_seconds":null,"visual_max_seconds":null,"forecast":{},"stage":"freeze","state":"running","started_ms":0,"updated_ms":0,"completed":["face_review"],"outcomes":{},"error":null,"recoveries":[]}).to_string()).unwrap();
    }
    let plan = sampling::candidates_for_store(&store, &inv, 50.0, "animals-fixture", 2, 2).unwrap();
    let body = serde_json::to_string(&plan).unwrap();
    let id = digest(body.as_bytes());
    store
        .seed(
            "INSERT INTO samples VALUES(?,?,?)",
            rusqlite::params![id, inv.snapshot, body],
        )
        .unwrap();
    store.set("candidates", &id).unwrap();
    store
}

#[test]
fn independent_stage_recovery_and_sixth_bucket_find_animals_without_people() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path(), true);
    let path = root.path().join("native.py");
    support::executable(&path, MOCK);
    let mut worker = Worker::start(&path, &[]).unwrap();
    let initial = scouting::plan(&store).unwrap();
    assert_eq!(initial.animals.len(), initial.faces.len());
    assert!(
        initial
            .reserve
            .iter()
            .all(|id| initial.animals.contains(id))
    );
    let first = scouting::run(&store, &mut worker, |_| {}).unwrap();
    assert_eq!(first["failed"], initial.animals.len());
    assert!(sampling::complete_bootstrap(&store).is_err());
    // Simulate an interrupted second envelope. Attempts and the reserved
    // occupancy survive; unrelated successful face/OCR stages are not repeated.
    store
        .seed(
            "UPDATE observations SET status='running' WHERE stage='animals' AND asset=?",
            [&initial.animals[0]],
        )
        .unwrap();
    store.seed("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('native-scout',0,90000,'running','native-envelope-v1:interrupted-fixture')",[]).unwrap();
    let next = scouting::run(&store, &mut worker, |_| {}).unwrap();
    assert_eq!(next["failed"], 0);
    assert_eq!(next["reused"], initial.faces.len() + initial.ocr.len());
    let recovered:(i64,String) = store.snapshot().unwrap().query_row("SELECT elapsed_ms,status FROM runtime_ledger WHERE detail='native-envelope-v1:interrupted-fixture'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(recovered, (90000, "interrupted_upper_bound".into()));
    sampling::complete_bootstrap(&store).unwrap();
    let expanded = scouting::plan(&store).unwrap();
    assert_eq!(expanded.animals.len(), expanded.faces.len());
    assert!(expanded.animals.len() <= 12);
    scouting::run(&store, &mut worker, |_| {}).unwrap();
    scouting::run(&store, &mut worker, |_| {}).unwrap();
    let unchanged = scouting::run(&store, &mut worker, |_| {}).unwrap();
    assert_eq!(
        unchanged["reused"],
        expanded.faces.len() + expanded.ocr.len() + expanded.animals.len()
    );
    assert!(scouting::people(&store).unwrap().is_empty());
    let detected = animals::detections(&store).unwrap();
    assert_eq!(detected.len(), expanded.animals.len());
    assert!(detected.iter().all(|d| d.id.starts_with("AN")
        && d.scene_status == animals::SceneStatus::Unknown
        && d.individual_identity == animals::IndividualIdentity::Unavailable));
    let selected = profile::freeze(&store).unwrap();
    assert_eq!(selected.quota.len(), 6);
    assert_eq!(selected.selection_basis["version"], animals::SELECTION);
    assert!(
        selected
            .selected
            .iter()
            .any(|s| s.coverage_tags.contains(&"animals".into()))
    );
    assert_eq!(
        serde_json::to_value(&selected).unwrap(),
        serde_json::to_value(profile::freeze(&store).unwrap()).unwrap()
    );
    let coverage = animals::coverage(&store).unwrap();
    assert_eq!(coverage["successful"], expanded.animals.len());
    assert_eq!(coverage["successful_zero"], 0);
    let calls: Vec<Value> = fs::read_to_string(path.with_extension("calls"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    for source in &expanded.animals {
        let calls: Vec<_> = calls
            .iter()
            .filter(|r| r["source"] == source.trim_start_matches('A'))
            .collect();
        let animal_calls: Vec<_> = calls
            .iter()
            .filter(|r| r["stages"].as_array().unwrap().contains(&json!("animals")))
            .collect();
        assert_eq!(animal_calls.len(), 2);
        assert_eq!(animal_calls[1]["stages"], json!(["animals"]));
        for stage in ["faces", "ocr"] {
            assert_eq!(
                calls
                    .iter()
                    .filter(|r| r["stages"].as_array().unwrap().contains(&json!(stage)))
                    .count(),
                1
            );
        }
    }
}

#[test]
fn legacy_workers_report_unavailable_animals_without_fabricating_zero_detections() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path(), true);
    let path = root.path().join("native.py");
    support::executable(
        &path,
        r#"#!/usr/bin/python3
import json,sys
print(json.dumps({'ready':'atlas-native-v3'}),flush=True)
for line in sys.stdin:
    r=json.loads(line); assert r['operation']=='scout'
    print(json.dumps({'faces':[],'ocr':[]}),flush=True)
"#,
    );
    let mut worker = Worker::start(&path, &[]).unwrap();
    scouting::run(&store, &mut worker, |_| {}).unwrap();
    let c = animals::coverage(&store).unwrap();
    assert_eq!(
        c["unavailable"],
        scouting::plan(&store).unwrap().animals.len()
    );
    assert_eq!(c["successful_zero"], 0);
    assert!(animals::detections(&store).unwrap().is_empty());
    sampling::complete_bootstrap(&store).unwrap();
    scouting::run(&store, &mut worker, |_| {}).unwrap();
    assert_eq!(profile::freeze(&store).unwrap().quota.len(), 6);
}

#[test]
fn legacy_candidate_and_selection_contracts_remain_five_bucket() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path(), false);
    let initial = scouting::plan(&store).unwrap();
    assert!(initial.animals.is_empty());
    assert!(
        serde_json::to_value(&initial)
            .unwrap()
            .get("animals")
            .is_none()
    );
    let path = root.path().join("native.py");
    support::executable(
        &path,
        r#"#!/usr/bin/python3
import json,sys
print(json.dumps({'ready':'atlas-native-v4'}),flush=True)
for line in sys.stdin:
    r=json.loads(line); assert r['operation']=='scout'
    print(json.dumps({'faces':[],'ocr':[]}),flush=True)
"#,
    );
    let mut worker = Worker::start(&path, &[]).unwrap();
    scouting::run(&store, &mut worker, |_| {}).unwrap();
    sampling::complete_bootstrap(&store).unwrap();
    scouting::run(&store, &mut worker, |_| {}).unwrap();
    let sample = profile::freeze(&store).unwrap();
    assert_eq!(sample.quota.len(), 5);
    assert_eq!(sample.selection_basis["version"], "atlas-selection-basis-1");
}

#[test]
fn boxes_validate_full_extents_and_nonfinite_values() {
    assert!(animals::valid_box(&[0.1, 0.2, 0.3, 0.4]));
    for box_ in [
        [0.8, 0.1, 0.3, 0.1],
        [0.1, 0.9, 0.1, 0.2],
        [0.1, 0.2, 0.0, 0.2],
        [f64::NAN, 0.1, 0.2, 0.3],
    ] {
        assert!(!animals::valid_box(&box_));
    }
}

#[test]
fn animal_embedding_generation_pins_and_successful_vectors_survive_retry() {
    use library_atlas::animals::{SceneStatus, identity::SceneEvidence, provider};
    use std::collections::BTreeSet;
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path(), true);
    let path = root.path().join("embedding.py");
    support::executable(
        &path,
        r#"#!/usr/bin/python3
import json,sys
from pathlib import Path
seen={}
log=Path(__file__).with_suffix('.calls')
print(json.dumps({'ready':'atlas-native-v4'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if r['operation']=='scout-multistage':
  out={}
  for s in r['stages']:
   row={'box':[0.1,0.2,0.4,0.5],'species_candidates':[{'species':'dog','score':0.9}],'detection_confidence':0.9,'scene_status':'unknown','individual_identity':'unavailable','thumbnail':''}
   out[s]={'status':'complete','schema_version':'animal-detections-1' if s=='animals' else s+'-1','payload':{s:[row] if s=='animals' else [],'detector_version':'fixture-r2'}}
  print(json.dumps({'protocol':r['protocol'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','coordinate_space':'normalized-oriented-top-left','width':100,'height':100,'stages':out}),flush=True)
 else:
  region=r['regions'][0]; id=region['id']; seen[id]=seen.get(id,0)+1
  with log.open('a') as f:f.write(id+'\n')
  vector=[1,1] if seen[id]==1 else [1,0]
  print(json.dumps({'status':'complete','schema_version':'animal-embedding-coreml-1','generation':r['animal_generation'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','embeddings':[dict(region,vector=vector)]}),flush=True)
"#,
    );
    let mut worker = Worker::start(&path, &[]).unwrap();
    scouting::run(&store, &mut worker, |_| {}).unwrap();
    let model = root.path().join("animal.mlpackage");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("fixture.bin"), b"fictional model").unwrap();
    let manifest = provider::Manifest {
        version: provider::VERSION.into(),
        model_id: "fictional".into(),
        revision: "a".repeat(40),
        source_weight_sha256: "b".repeat(64),
        license: "fixture-only".into(),
        crop: provider::Crop::Body,
        preprocessing: "rgb-224-scale-fill-imagenet-model-normalization-1".into(),
        dimensions: 2,
        input_name: "image".into(),
        output_name: "embedding".into(),
        package: "animal.mlpackage".into(),
        files: vec![provider::ModelFile {
            path: "animal.mlpackage/fixture.bin".into(),
            sha256: digest(b"fictional model"),
            bytes: 15,
        }],
    };
    let manifest_path = root.path().join("manifest.json");
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let prepared = provider::prepare(&manifest_path).unwrap();
    assert!(animals::cli::prepare(&store, &manifest_path, None, false).is_err());
    let config = animals::cli::prepare(&store, &manifest_path, None, true).unwrap();
    assert!(config.experimental);
    assert_eq!(
        animals::cli::run_configured(&store, &root.path().join("missing-native"))
            .unwrap()
            .state,
        "deferred"
    );
    let detected = animals::detections(&store).unwrap();
    let inputs: Vec<_> = detected
        .iter()
        .take(2)
        .map(|d| provider::CropInput {
            observation_id: d.id.clone(),
            box_normalized: d.box_normalized,
            crop: provider::Crop::Body,
            crop_evidence_ids: BTreeSet::new(),
            scene: SceneEvidence {
                status: SceneStatus::Physical,
                evidence_ids: BTreeSet::from(["fictional-region".into()]),
                root_source_ids: BTreeSet::from([d.source_id.clone()]),
                mirror_or_uncertain_reflection: false,
            },
        })
        .collect();
    assert!(
        provider::run(&store, &mut worker, &prepared, &inputs, 300)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        provider::run(&store, &mut worker, &prepared, &inputs, 300)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        provider::run(&store, &mut worker, &prepared, &inputs, 300)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        fs::read_to_string(path.with_extension("calls"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    // A fully cached run does not even start a native worker, including with a
    // completely spent allowance. Cached results later in the list survive.
    assert_eq!(
        provider::run_prepared(
            &store,
            &root.path().join("missing-native"),
            &prepared,
            &inputs,
            0
        )
        .unwrap()
        .len(),
        2
    );
    let mut scene_context = library_atlas::grounding::context(&[], &json!({"ocr":[]}));
    let mut pipeline: Value =
        serde_json::from_str(&store.get("fresh_pipeline").unwrap().unwrap()).unwrap();
    pipeline["native_digest"] = json!("0".repeat(64));
    store.set("fresh_pipeline", &pipeline.to_string()).unwrap();
    let mut uncached = inputs[0].clone();
    uncached.observation_id = detected[2].id.clone();
    uncached.box_normalized = detected[2].box_normalized;
    uncached.scene.root_source_ids = BTreeSet::from([detected[2].source_id.clone()]);
    assert!(
        provider::run_prepared(&store, &path, &prepared, &[uncached], 300)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        fs::read_to_string(path.with_extension("calls"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    // A changed executable cannot produce new embeddings, but cached vectors
    // do not need a process or a matching currently available executable.
    assert_eq!(
        provider::run_prepared(&store, &path, &prepared, &inputs, 0)
            .unwrap()
            .len(),
        2
    );
    pipeline["version"] = json!(library_atlas::workflow::pipeline::RUN_VERSION);
    store.set("fresh_pipeline", &pipeline.to_string()).unwrap();
    animals::scene::context(&store, &detected[0].source_id, &mut scene_context).unwrap();
    assert!(animals::scene::active(&scene_context));
    assert_eq!(scene_context["animal_source_id"], detected[0].source_id);
    assert_eq!(
        scene_context["animal_aliases"].as_object().unwrap().len(),
        1
    );
    let raw = json!({"medium":"photograph","layout":"single_scene","visible":[{"subject":"dog","detail":"A dog stands on the ground.","face_id":null}],"documentary":[],"uncertainties":[],"animal_observations":[{"animal_id":"A1","scene_status":"physical","detail":"The dog stands on the ground.","visible_refs":[0],"mirror_or_uncertain_reflection":false,"interactions":[]}]});
    let mut grounded = library_atlas::grounding::validate(
        &animals::scene::strip_body(&raw, &scene_context).unwrap(),
        &scene_context,
    )
    .unwrap();
    animals::scene::validate_into(&raw, &scene_context, &mut grounded).unwrap();
    store.seed("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES('scene-fixture',?,'observe','fictional','done',1,?,?)",rusqlite::params![detected[0].source_id,scene_context.to_string(),serde_json::to_string(&grounded).unwrap()]).unwrap();
    store.set("animal_appearances_current", "[]").unwrap();
    let mut index = library_atlas::prediction::index::build(&store).unwrap();
    let cards = library_atlas::prediction::animal_domain::augment(&store, &mut index).unwrap();
    let card = cards
        .cards
        .iter()
        .find(|c| {
            c.occurrences
                .iter()
                .any(|o| o.observation_id == detected[0].id)
        })
        .unwrap();
    assert_eq!(
        card.identity_state,
        library_atlas::prediction::animal_domain::IdentityState::DetectionOnly
    );
    assert_eq!(card.occurrences[0].scene_status, SceneStatus::Physical);
    assert!(!card.occurrences[0].scene_evidence_ids.is_empty());
    fs::write(model.join("fixture.bin"), b"different model").unwrap();
    assert!(provider::prepare(&manifest_path).is_err());
}

#[test]
fn successful_empty_animal_stage_is_distinct_from_missing_or_unsupported() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path(), true);
    let count = scouting::plan(&store).unwrap().animals.len();
    assert_eq!(animals::coverage(&store).unwrap()["unprocessed"], count);
    let path = root.path().join("native.py");
    support::executable(&path, &MOCK.replace("'animals':[row]", "'animals':[]"));
    let mut worker = Worker::start(&path, &[]).unwrap();
    let result = scouting::run(&store, &mut worker, |_| {}).unwrap();
    assert_eq!(result["failed"], 0);
    let coverage = animals::coverage(&store).unwrap();
    assert_eq!(coverage["successful_zero"], count);
    assert_eq!(coverage["unprocessed"], 0);
    assert_eq!(coverage["unavailable"], 0);
    assert!(animals::detections(&store).unwrap().is_empty());
}
