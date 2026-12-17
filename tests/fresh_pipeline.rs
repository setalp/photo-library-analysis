#![cfg(unix)]
mod support;
use support::FixtureStore;
#[path = "support/pipeline.rs"]
mod pipeline_fixture;
use pipeline_fixture::run_confirming_fixture_review;

use library_atlas::{
    store::Store,
    workflow::pipeline::{self, Options},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn fixture(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    pipeline_fixture::fixture(
        root,
        (0..100).map(|i| format!("photo-{i}.jpg")),
        r#"#!/usr/bin/python3
import sys,json,os
from pathlib import Path
log=Path(__file__).with_suffix('.requests')
if '--model' in sys.argv and log.with_suffix('.model-offline').exists(): os._exit(1)
print(json.dumps({'ready':'atlas-guided-v3'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 with log.open('a') as f:f.write(json.dumps(r)+'\n')
 if 'operation' in r:
  if r['operation']=='verify-ocr' and log.with_suffix('.crop-unavailable').exists():
   print(json.dumps({'error':'Cannot check crop','error_domain':'TextRecognition.CRImageReaderError'}),flush=True);continue
  if r.get('ocr') and log.with_suffix('.retry-once').exists():
   log.with_suffix('.retry-once').unlink()
   print(json.dumps({'error':'One failed read'}),flush=True);continue
  if r.get('ocr') and log.with_suffix('.ocr-unavailable').exists():
   print(json.dumps({'error':'Cannot read text','error_domain':'TextRecognition.CRImageReaderError'}),flush=True);continue
  body={'values':[],'warnings':[],'extraction':'fixture'} if r['operation']=='metadata' else {'faces':[],'ocr':[]}
  if log.with_suffix('.people').exists() and r.get('faces'):
   vector=[0.0]*128;vector[int(Path(r['path']).read_text().rsplit(' ',1)[1])%2]=1.0
   body['faces']=[{'box':[0.1,0.1,0.2,0.2],'embedding':vector,'thumbnail':'','detection_confidence':1.0}]
  if log.with_suffix('.reviewed').exists() and r.get('ocr'):
   body['ocr']=[{'box':[0.1,0.1,0.7,0.1],'text':'Event: Birthday party on 2026-06-10','confidence':0.5 if log.with_suffix('.crop-unavailable').exists() else 1.0}]
 elif 'measure' in r:
  fault=log.with_suffix('.measurement-fault')
  if fault.exists() and any(q.get('image') for q in r['measure']):
   fault.unlink();body={'measurements':[{'id':'invalid response id','input_tokens':100}]}
  else:body={'measurements':[{'id':q['id'],'input_tokens':100} for q in r['measure']]}
 elif 'batch' in r:
  if log.with_suffix('.fail').exists():
   print(json.dumps({'results':[{'id':q['id'],'error':'Permanent fictional failure'} for q in r['batch']]}),flush=True);continue
  if log.with_suffix('.die').exists():
   log.with_suffix('.die').unlink();os._exit(1)
  observation={'medium':'photograph','layout':'single_scene','visible':[{'subject':'scene','detail':'A tree outdoors','face_id':None}],'documentary':[],'uncertainties':[],'scene_context':{'settings':[{'kind':'outdoors','support':'clear','visible_refs':[0],'ocr_refs':[]}]}}
  rows=[]
  for q in r['batch']:
   properties=json.loads(q['schema'])['properties']
   fault=log.with_suffix('.bad-section')
   if set(properties)=={'visible'}:
    out={'visible':observation['visible']}
   elif fault.exists() and q.get('image'):
    fault.unlink();out=dict(observation,visible=['bad row'],person_observations=[],scene_context={'settings':[]})
   else:
    out=dict(observation,person_observations=[]) if 'person_observations' in properties else observation
   if 'animal_observations' in properties:out=dict(out,animal_observations=[])
   rows.append({'id':q['id'],'body':out})
  body={'results':rows}
 else:
  schema=json.loads(r['schema'])
  if 'facts' in schema.get('properties',{}):
   out={'facts':[{'kind':'event','label':'Event','value':'Birthday party','quote':'Event: Birthday party on 2026-06-10','regions':['T1'],'subject':'','subject_quote':'','document_date':'2026-06-10','relationship':None}]} if log.with_suffix('.reviewed').exists() else {'facts':[]}
  elif 'mentions' in schema.get('properties',{}):
   out={'mentions':[],'statements':[],'dates':[],'normalizations':[]}
  elif set(schema['properties'])=={'basis'}:
   evidence=json.loads(r['prompt'].rsplit('\n',1)[1])['evidence'][0]
   out={'basis':[evidence['id']]}
  else:
   allowed=schema['properties']['findings']['items']['properties']['source_ids']['items']['enum']
   desc='The birthday event date is explicitly printed.' if log.with_suffix('.reviewed').exists() else 'A tree is visible in the supplied source.'
   alternatives=['S1','It could be a different celebration.'] if log.with_suffix('.reviewed').exists() else []
   out={'findings':[{'description':desc,'status':'source_description','source_ids':allowed[:1],'conflicting_source_ids':[],'alternatives':alternatives}],'limitations':['Fictional integration fixture.']}
  body={'id':r['id'],'body':out,'output_tokens':20}
 print(json.dumps(body),flush=True)
"#,
    )
}

#[test]
fn combined_feedback_waits_before_source_inference_then_publishes_without_names() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("feedback-run")).unwrap();
    let opts = |archives, stop_after| Options {
        archives,
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 1.,
        max_seconds: None,
        stop_after,
    };
    let waiting = pipeline::run(
        &mut store,
        opts(std::slice::from_ref(&archive), None),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(waiting["plan"]["version"], pipeline::RUN_VERSION);
    assert_eq!(waiting["plan"]["state"], "awaiting_face_review");
    assert_eq!(waiting["plan"]["stage"], "face_review");
    assert_eq!(waiting["identity_review_ready"], true);
    assert!(waiting["remaining_estimate_seconds"].is_null());
    assert!(waiting["remaining_estimate_kind"].is_null());
    assert_eq!(
        waiting["plan"]["outcomes"]["initial_animal_grouping"]["ready"],
        true
    );
    assert_eq!(
        waiting["plan"]["completed"],
        serde_json::json!([
            "import",
            "regional_assets",
            "candidates",
            "scout_bootstrap",
            "expand_probes",
            "scout_final"
        ])
    );
    assert!(library_atlas::prediction::publication::load(&store, None).is_err());
    assert!(store.get("image_preview_selection").unwrap().is_none());
    assert!(
        library_atlas::prediction::jobs::ledger(&store)
            .unwrap()
            .is_none()
    );
    let before = fs::read_to_string(worker.with_extension("requests")).unwrap();
    for line in before.lines() {
        let request: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(
            request.get("operation").is_some() || request.get("measure").is_some(),
            "Only native preparation and synthetic tokenizer preflight are allowed: {request}"
        );
    }
    // A plain automatic CLI resume cannot change the saved policy or bypass feedback.
    let repeated = pipeline::run(&mut store, opts(&[], None), false, None, |_| {}).unwrap();
    assert_eq!(repeated["plan"], waiting["plan"]);
    // Opening an existing run with the new desktop launch policy neither
    // inserts map preparation nor touches a newly supplied asset directory.
    let regional_resume = pipeline::run(&mut store, opts(&[], None), false, None, |_| {}).unwrap();
    assert_eq!(regional_resume["plan"], waiting["plan"]);
    assert_eq!(
        fs::read_to_string(worker.with_extension("requests")).unwrap(),
        before
    );
    // Continue needs exactly one person marked "This is me"; names and
    // merges stay optional. A refused Continue changes nothing.
    let refused = pipeline::run(&mut store, opts(&[], Some("freeze")), true, None, |_| {})
        .unwrap_err()
        .to_string();
    assert!(refused.contains("This is me"), "{refused}");
    assert_eq!(pipeline::status(&store).unwrap()["plan"], waiting["plan"]);
    let snapshot = library_atlas::review::snapshot(&store).unwrap();
    pipeline_fixture::mark_owner(&store);
    let stale = pipeline::run_checked(
        &mut store,
        opts(&[], Some("freeze")),
        true,
        snapshot["token"].as_str(),
        None,
        |_| {},
    )
    .unwrap_err();
    assert!(stale.to_string().contains("review_changed"));
    assert_eq!(pipeline::status(&store).unwrap()["plan"], waiting["plan"]);
    let current = library_atlas::review::snapshot(&store).unwrap();
    let continued = pipeline::run_checked(
        &mut store,
        opts(&[], Some("freeze")),
        true,
        current["token"].as_str(),
        None,
        |_| {},
    )
    .unwrap();
    assert_eq!(
        continued["plan"]["outcomes"]["face_review"]["outcome"],
        "user_confirmed"
    );
    assert_eq!(continued["identity_review_ready"], false);
    // After Continue, people and pets can no longer be changed.
    let person = library_atlas::scouting::people(&store).unwrap()[0]
        .id
        .clone();
    for (action, body) in [
        (
            "name",
            serde_json::json!({"person":person,"label":"Sam Morgan"}),
        ),
        ("owner", serde_json::json!({"person":null})),
    ] {
        let error = library_atlas::scouting::feedback(&store, action, body)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("review_closed:"), "{error}");
    }
    let error = library_atlas::scouting::undo_last(&store)
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("review_closed:"), "{error}");
    let animals = library_atlas::animals::feedback::review(&store).unwrap();
    let error = library_atlas::animals::feedback::apply(
        &store,
        &library_atlas::animals::feedback::Feedback::Undo {
            expected_revision: animals.revision,
        },
    )
    .unwrap_err()
    .to_string();
    assert!(error.starts_with("review_closed:"), "{error}");
    let completed = continued["plan"]["completed"].as_array().unwrap();
    let at = |stage: &str| completed.iter().position(|v| v == stage).unwrap();
    assert!(at("face_review") < at("early_documents") && at("face_review") < at("preview"));
    // Follow-up work is sized from the sample size the person chose, not
    // from the smaller focused sample.
    let ledger = library_atlas::prediction::jobs::ledger(&store)
        .unwrap()
        .unwrap();
    let chosen = library_atlas::scouting::plan(&store).unwrap().target;
    assert_eq!(ledger.policy.main_target, chosen);
    // Confirmation is durable: later resumes do not introduce a second checkpoint.
    let finished = pipeline::run(&mut store, opts(&[], None), false, None, |_| {}).unwrap();
    assert_eq!(finished["plan"]["stage"], "finished");
    assert_eq!(finished["plan"]["version"], pipeline::RUN_VERSION);
    assert_eq!(
        finished["plan"]["outcomes"]["context"]["policy"],
        "saved-evidence-only"
    );
    assert_eq!(
        library_atlas::prediction::publication::load(&store, None)
            .unwrap()
            .dossier
            .schema_version,
        library_atlas::prediction::SCHEMA_VERSION
    );
}

#[test]
fn combined_feedback_interruption_must_finish_preparation_before_continue() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let opts = |archives, stop_after| Options {
        archives,
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 1.,
        max_seconds: Some(900),
        stop_after,
    };
    // Before the on-device scan, its photos are part of the estimate.
    let before_scan = pipeline::run(
        &mut store,
        opts(std::slice::from_ref(&archive), Some("candidates")),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(before_scan["remaining_estimate_kind"], "scan_and_images");
    assert!(
        before_scan["estimate_basis"]
            .as_str()
            .unwrap()
            .starts_with("On-device scan estimate")
    );
    let interrupted = pipeline::run(
        &mut store,
        opts(std::slice::from_ref(&archive), Some("scout_final")),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(interrupted["plan"]["state"], "interrupted");
    assert_eq!(interrupted["plan"]["stage"], "face_review");
    assert_eq!(interrupted["remaining_estimate_kind"], "initial_images");
    assert!(interrupted["remaining_estimate_seconds"].as_f64().unwrap() > 0.);
    assert!(!interrupted["identity_review_ready"].as_bool().unwrap());
    assert!(
        pipeline::run(&mut store, opts(&[], None), true, None, |_| {})
            .unwrap_err()
            .to_string()
            .contains("preparation")
    );
    let waiting = pipeline::run(&mut store, opts(&[], None), false, None, |_| {}).unwrap();
    assert_eq!(waiting["plan"]["state"], "awaiting_face_review");
    pipeline_fixture::mark_owner(&store);
    // An app update while the run waits at the review changes the pinned
    // model. The app reads only status at launch: status must close the
    // review with the reason, without a run call and without saving it.
    let weights = model.join("weights.safetensors");
    let original = fs::read(&weights).unwrap();
    let pins = pipeline::Pins {
        native: Some(&worker),
        inference: Some(&worker),
        model: Some(&model),
    };
    let matching = pipeline::status_with_pins(&store, pins).unwrap();
    assert_eq!(matching["pins_changed"], false, "{matching}");
    assert_eq!(matching["identity_review_ready"], true, "{matching}");
    fs::write(&weights, "changed fixture").unwrap();
    let status = pipeline::status_with_pins(&store, pins).unwrap();
    assert_eq!(status["pins_changed"], true, "{status}");
    assert_eq!(status["resumable"], false, "{status}");
    assert_eq!(status["identity_review_ready"], false);
    assert_eq!(status["plan"]["state"], "awaiting_face_review");
    assert_eq!(status["plan"]["error"], pipeline::PINS_CHANGED);
    // Neither reopening nor Continue may save anything for such a run.
    let reopened = pipeline::run(&mut store, opts(&[], None), false, None, |_| {})
        .unwrap_err()
        .to_string();
    assert!(reopened.contains("Start a new run"), "{reopened}");
    let continued = pipeline::run(&mut store, opts(&[], None), true, None, |_| {});
    assert!(
        continued
            .unwrap_err()
            .to_string()
            .contains("started by another version")
    );
    let status = pipeline::status_with_pins(&store, pins).unwrap();
    assert_eq!(status["resumable"], false, "{status}");
    assert!(
        status["plan"]["outcomes"].get("face_review").is_none(),
        "{status}"
    );
    // Going back to the matching version reopens the same review.
    fs::write(&weights, &original).unwrap();
    let restored = pipeline::status_with_pins(&store, pins).unwrap();
    assert_eq!(restored["pins_changed"], false, "{restored}");
    assert_eq!(restored["identity_review_ready"], true, "{restored}");
    assert!(restored["plan"]["error"].is_null(), "{restored}");
    let waiting = pipeline::run(&mut store, opts(&[], None), false, None, |_| {}).unwrap();
    assert_eq!(waiting["plan"]["state"], "awaiting_face_review");
}

#[test]
fn combined_feedback_people_merge_name_and_owner_feed_the_frozen_sample() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    fs::write(worker.with_extension("people"), "fictional groups").unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let options = |archives, stop_after| Options {
        archives,
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 5.,
        max_seconds: None,
        stop_after,
    };
    pipeline::run(
        &mut store,
        options(std::slice::from_ref(&archive), None),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    let groups = library_atlas::scouting::people(&store).unwrap();
    assert_eq!(groups.len(), 2);
    let kept = &groups[0].id;
    let removed = &groups[1].id;
    library_atlas::scouting::feedback(
        &store,
        "review_person",
        serde_json::json!({
            "keep":kept,"remove":[removed],"label":"River","owner":true
        }),
    )
    .unwrap();
    let people = library_atlas::scouting::people(&store).unwrap();
    assert_eq!(people.len(), 1);
    assert!(people[0].owner);
    assert_eq!(people[0].label.as_deref(), Some("River"));
    pipeline::run(&mut store, options(&[], Some("freeze")), true, None, |_| {}).unwrap();
    let people = library_atlas::scouting::people(&store).unwrap();
    assert_eq!(people.len(), 1);
    assert_eq!(&people[0].id, kept);
    assert!(people[0].owner);
    assert_eq!(people[0].label.as_deref(), Some("River"));
    assert!(store.get("visual_sample").unwrap().is_some());
}

#[test]
fn combined_feedback_cli_selector_and_continue_alias_are_routed() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let work = root.path().join("cli-run");
    let invoke = |extra: &[&std::ffi::OsStr]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_library-atlas"))
            .args([
                std::ffi::OsStr::new("--work"),
                work.as_os_str(),
                std::ffi::OsStr::new("run-pilot"),
            ])
            .arg("--native-worker")
            .arg(&worker)
            .arg("--inference-worker")
            .arg(&worker)
            .arg("--model")
            .arg(&model)
            .args(extra)
            .output()
            .unwrap()
    };
    let selected = invoke(&[
        std::ffi::OsStr::new("--analysis-assets"),
        assets.as_os_str(),
        archive.as_os_str(),
    ]);
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stderr)
    );
    let body: serde_json::Value = serde_json::from_slice(&selected.stdout).unwrap();
    assert_eq!(body["plan"]["version"], pipeline::RUN_VERSION);
    assert_eq!(body["plan"]["state"], "awaiting_face_review");
    {
        // A poll can read the pet checkpoint while the analysis process owns
        // the run lease. Feedback uses the separate guarded live-write route.
        let store = Store::open(&work).unwrap();
        let saved = store.get("fresh_pipeline").unwrap();
        let read = std::process::Command::new(env!("CARGO_BIN_EXE_library-atlas"))
            .arg("--work")
            .arg(&work)
            .arg("animal-review")
            .output()
            .unwrap();
        assert!(
            read.status.success(),
            "{}",
            String::from_utf8_lossy(&read.stderr)
        );
        let review: serde_json::Value = serde_json::from_slice(&read.stdout).unwrap();
        assert_eq!(review["ready"], true);
        let undo = std::process::Command::new(env!("CARGO_BIN_EXE_library-atlas"))
            .arg("--work")
            .arg(&work)
            .arg("animal-feedback")
            .arg("--json")
            .arg(
                serde_json::json!({"action":"undo","expected_revision":review["revision"]})
                    .to_string(),
            )
            .output()
            .unwrap();
        assert!(!undo.status.success());
        assert!(
            String::from_utf8_lossy(&undo.stderr).contains("No animal feedback to undo"),
            "{}",
            String::from_utf8_lossy(&undo.stderr)
        );
        assert_eq!(saved, store.get("fresh_pipeline").unwrap());
        assert!(store.get("dossier_latest").unwrap().is_none());
    }
    pipeline_fixture::mark_owner(&Store::open(&work).unwrap());
    let continued = invoke(&[
        std::ffi::OsStr::new("--finish-identity-review"),
        std::ffi::OsStr::new("--stop-after"),
        std::ffi::OsStr::new("freeze"),
    ]);
    assert!(
        continued.status.success(),
        "{}",
        String::from_utf8_lossy(&continued.stderr)
    );
    let body: serde_json::Value = serde_json::from_slice(&continued.stdout).unwrap();
    assert_eq!(
        body["plan"]["outcomes"]["face_review"]["outcome"],
        "user_confirmed"
    );
}

#[test]
fn reviewed_photo_retry_requests_only_the_failed_section() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let options = |archives, stop_after| Options {
        archives,
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 5.,
        max_seconds: None,
        stop_after,
    };
    let review = pipeline::run(
        &mut store,
        options(std::slice::from_ref(&archive), None),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(review["plan"]["state"], "awaiting_face_review");
    pipeline_fixture::mark_owner(&store);
    // Preview runs after confirmation; inject the fault for the main observation.
    pipeline::run(
        &mut store,
        options(&[], Some("preview")),
        true,
        None,
        |_| {},
    )
    .unwrap();
    fs::write(worker.with_extension("bad-section"), "").unwrap();
    let status = pipeline::run(
        &mut store,
        options(&[], Some("observe")),
        false,
        None,
        |_| {},
    )
    .unwrap();
    assert_eq!(status["plan"]["outcomes"]["observe"]["successful"], 5);
    let raw:String=store.snapshot().unwrap().query_row("SELECT a.raw FROM inference_attempts a JOIN visual_jobs v ON a.job_id=v.id WHERE v.phase='observe' AND a.attempt=2",[],|r|r.get(0)).unwrap();
    let response: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(response["body"].as_object().unwrap().len(), 1);
    assert!(response["body"]["visible"].is_array());
    assert!(
        library_atlas::visual::records(&store)
            .unwrap()
            .values()
            .any(|row| row["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s.as_str().unwrap_or_default().contains("targeted retry")))
    );
}

#[test]
fn reviewed_run_finishes_with_unreadable_input_ocr_outage_and_bad_measurement() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let damaged = root.path().join("damaged.zip");
    fs::write(&damaged, "fictional corrupt archive").unwrap();
    fs::write(worker.with_extension("ocr-unavailable"), "").unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let options = |archives| Options {
        archives,
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 10.,
        max_seconds: None,
        stop_after: None,
    };
    let archives = [archive, damaged];
    let review =
        pipeline::run(&mut store, options(&archives), false, Some(&assets), |_| {}).unwrap();
    assert_eq!(review["plan"]["state"], "awaiting_face_review");
    assert_eq!(
        review["plan"]["outcomes"]["import"]["unreadable_archives"],
        1
    );
    let mut through_preview = options(&[]);
    through_preview.stop_after = Some("preview");
    pipeline_fixture::mark_owner(&store);
    pipeline::run(&mut store, through_preview, true, None, |_| {}).unwrap();
    fs::write(worker.with_extension("measurement-fault"), "").unwrap();
    let finished = pipeline::run(&mut store, options(&[]), false, None, |_| {}).unwrap();
    assert_eq!(finished["plan"]["stage"], "finished");
    assert_eq!(finished["plan"]["state"], "complete_with_errors");
    assert_eq!(finished["plan"]["outcomes"]["observe"]["successful"], 9);
    assert!(store.root.join("dossier.md").is_file());
    let requests = fs::read_to_string(worker.with_extension("requests")).unwrap();
    let ocr = requests
        .lines()
        .filter(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["ocr"] == true)
        .count();
    assert!(
        ocr < 40,
        "Persistent OCR outage should not retry every photo: {ocr} requests"
    );
}

#[test]
fn reviewed_import_keeps_readable_parts_when_an_archive_disconnects_mid_import() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let second = root.path().join("second.zip");
    fs::copy(&archive, &second).unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let mut disconnected = false;
    let result = pipeline::run(
        &mut store,
        Options {
            archives: &[archive, second.clone()],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 1.,
            max_seconds: None,
            stop_after: None,
        },
        false,
        Some(&assets),
        |p| {
            if p.stage == "inventory" && p.completed == 1 && !disconnected {
                fs::rename(&second, root.path().join("disconnected")).unwrap();
                disconnected = true;
            }
        },
    )
    .unwrap();
    assert!(disconnected);
    assert_eq!(result["plan"]["state"], "awaiting_face_review");
    assert_eq!(
        result["plan"]["outcomes"]["import"]["unreadable_archives"],
        1
    );
    let inventory = store.inventory().unwrap();
    assert_eq!(inventory.coverage.unique_stills, 100);
    assert_eq!(inventory.coverage.failed_entries, 100);
    assert_eq!(inventory.coverage.queued_entries, 0);
}

#[test]
fn reviewed_run_publishes_available_evidence_when_gemma_stops_after_preflight() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let options = |archives| Options {
        archives,
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 2.,
        max_seconds: None,
        stop_after: None,
    };
    let review = pipeline::run(
        &mut store,
        options(std::slice::from_ref(&archive)),
        false,
        Some(&assets),
        |progress| {
            if progress.stage == "inventory" && progress.completed == 1 {
                fs::write(worker.with_extension("model-offline"), "").unwrap();
            }
        },
    )
    .unwrap();
    assert_eq!(review["plan"]["state"], "awaiting_face_review");
    pipeline_fixture::mark_owner(&store);
    let result = pipeline::run(&mut store, options(&[]), true, None, |_| {}).unwrap();
    assert!(result["plan"]["outcomes"]["automatic_gaps"]["preview"].is_object());
    assert_eq!(result["plan"]["stage"], "finished");
    assert_eq!(result["plan"]["state"], "complete_with_errors");
    assert_eq!(
        result["plan"]["outcomes"]["observe"]["state"],
        "complete_with_gaps"
    );
    assert!(store.root.join("dossier.md").is_file());
}

#[test]
fn fresh_pilot_reaches_photo_analysis_during_a_crop_backend_outage() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    fs::write(worker.with_extension("reviewed"), "").unwrap();
    fs::write(worker.with_extension("crop-unavailable"), "").unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let options = |archives, stop_after| Options {
        archives,
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 20.,
        max_seconds: None,
        stop_after,
    };
    pipeline::run(
        &mut store,
        options(std::slice::from_ref(&archive), None),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    pipeline_fixture::mark_owner(&store);
    let result = pipeline::run(
        &mut store,
        options(&[], Some("observe")),
        true,
        None,
        |_| {},
    )
    .unwrap();
    assert_eq!(result["plan"]["outcomes"]["observe"]["successful"], 20);
    let verification: serde_json::Value =
        serde_json::from_str(&store.get("text_verification_result").unwrap().unwrap()).unwrap();
    assert_eq!(verification["backend_unavailable"], true);
    assert_eq!(verification["unchecked_regions"], 4);
    let audit = library_atlas::workflow::coverage::native(&store).unwrap();
    let crops = &audit["stages"]["ocr-verify"];
    assert_eq!(crops["failed"], 2);
    assert_eq!(crops["unchecked"], 2);
    assert_eq!(crops["pending"], 0);
    assert!(
        library_atlas::verification::records(&store)
            .unwrap()
            .values()
            .all(|body| body["ocr"][0]["text"] == "Event: Birthday party on 2026-06-10")
    );
}

#[test]
fn reviewed_pilot_waits_for_explicit_confirmation_and_publishes_focused_findings() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    fs::write(worker.with_extension("reviewed"), "").unwrap();
    let work = root.path().join("run");
    let opts = |start: bool| Options {
        archives: if start {
            std::slice::from_ref(&archive)
        } else {
            &[]
        },
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 1.,
        max_seconds: None,
        stop_after: None,
    };
    let mut store = Store::open(&work).unwrap();
    fs::write(worker.with_extension("retry-once"), "").unwrap();
    let mut through_scouting = opts(true);
    through_scouting.stop_after = Some("scout_final");
    let mut events = vec![];
    let before_preview = pipeline::run(&mut store, through_scouting, false, Some(&assets), |p| {
        events.push(p)
    })
    .unwrap();
    assert_eq!(before_preview["identity_review_ready"], false);
    assert!(
        events
            .iter()
            .any(|p| p.stage == "Preflight archives" && p.completed == 1 && p.total == 1)
    );
    let scout = &before_preview["plan"]["outcomes"]["scout_bootstrap"];
    assert_eq!(scout["reused"], 0);
    assert_eq!(scout["first_pass_failed"], 1);
    assert_eq!(scout["retry_attempts"], 1);
    assert_eq!(scout["failed"], 0);
    assert_eq!(scout["completed"], scout["total"]);
    assert_eq!(
        scout["attempted"].as_u64().unwrap(),
        scout["completed"].as_u64().unwrap() + 1
    );
    assert!(scout["attempted"].as_u64().unwrap() > 0);
    assert!(
        scout["elapsed_seconds"].as_f64().unwrap() >= scout["first_pass_seconds"].as_f64().unwrap()
    );
    assert!(scout["wall_seconds"].as_f64().unwrap() >= scout["elapsed_seconds"].as_f64().unwrap());
    let denied =
        library_atlas::scouting::feedback(&store, "auto_group", serde_json::json!({})).unwrap_err();
    assert_eq!(
        denied.to_string(),
        "Face review opens after the image preview"
    );
    let first = pipeline::run(&mut store, opts(false), false, Some(&assets), |_| {}).unwrap();
    assert_eq!(first["plan"]["state"], "awaiting_face_review", "{first}");
    assert_eq!(first["identity_review_ready"], true);
    let grouping = &first["plan"]["outcomes"]["initial_face_grouping"];
    assert_eq!(grouping["state"], "complete");
    assert_eq!(grouping["groups_after"], grouping["groups_before"]);
    let feedback_count = || -> i64 {
        store
            .snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM feedback", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(feedback_count(), 0, "A no-op must leave Undo empty");
    assert!(first["plan"]["outcomes"].get("preview").is_none());
    assert!(store.get("visual_sample").unwrap().is_none());
    assert!(library_atlas::profile::freeze(&store).is_err());
    drop(store);
    let mut store = Store::open(&work).unwrap();
    let before = fs::read(worker.with_extension("requests")).unwrap();
    let paused = pipeline::run(&mut store, opts(false), false, Some(&assets), |_| {}).unwrap();
    assert_eq!(paused["plan"]["state"], "awaiting_face_review");
    assert_eq!(
        paused["plan"]["outcomes"]["initial_face_grouping"],
        *grouping
    );
    assert_eq!(fs::read(worker.with_extension("requests")).unwrap(), before);
    pipeline_fixture::mark_owner(&store);
    let final_status = pipeline::run(&mut store, opts(false), true, Some(&assets), |p| {
        events.push(p)
    })
    .unwrap();
    assert!(
        events
            .iter()
            .any(|p| p.stage == "Profile skipped for too few findings" && p.failed == 0)
    );
    assert!(events.iter().any(|p| p.stage == "Dossier follow-up"
        && p.completed == p.total
        && p.elapsed_seconds > 0.));
    assert!(
        events
            .iter()
            .any(|p| p.stage == "visual" && (p.completed, p.total, p.reused) == (1, 1, 1))
    );
    assert!(
        events
            .iter()
            .any(|p| p.stage == "Connected profile documents"
                && p.total > 0
                && p.completed == p.total
                && p.reused == p.total)
    );
    assert_eq!(final_status["plan"]["stage"], "finished", "{final_status}");
    assert_eq!(final_status["plan"]["state"], "complete", "{final_status}");
    assert_eq!(final_status["plan"]["outcomes"]["preview"]["done"], 1);
    let observe = &final_status["plan"]["outcomes"]["observe"];
    assert!(observe["wall_seconds"].as_f64().unwrap() > 0.);
    assert!(observe["charged_seconds"].is_number());
    let checkpoint_seconds = final_status["checkpoint_seconds"].as_f64().unwrap();
    assert!(checkpoint_seconds > observe["wall_seconds"].as_f64().unwrap());
    assert!(
        final_status["plan"]["outcomes"]["completion_audit"]["wall_seconds"]
            .as_f64()
            .unwrap()
            > 0.
    );
    let docs = &final_status["plan"]["outcomes"]["early_documents"];
    assert_eq!(
        docs["successful"].as_u64().unwrap(),
        docs["rule_only"].as_u64().unwrap() + docs["model_completed"].as_u64().unwrap()
    );
    assert!(
        final_status["plan"]["outcomes"]["early_documents"]["successful"]
            .as_u64()
            .unwrap()
            >= 1
    );
    let stages = final_status["plan"]["completed"].as_array().unwrap();
    assert_eq!(
        final_status["plan"]["outcomes"]["completion_audit"]["checks"]["publication_current"],
        true
    );
    let at = |name| stages.iter().position(|stage| stage == name).unwrap();
    assert!(at("observe") < at("main_documents") && at("main_documents") < at("context"));
    let publication = library_atlas::prediction::publication::load(&store, None).unwrap();
    assert_eq!(
        publication.dossier.schema_version,
        library_atlas::prediction::SCHEMA_VERSION
    );
}

#[test]
fn fresh_one_percent_resumes_every_checkpoint_without_repeating_requests() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let work = root.path().join("run");
    for stage in pipeline::STAGES {
        let mut store = Store::open(&work).unwrap();
        let archives = if *stage == library_atlas::workflow::state::PipelineStage::Import {
            vec![archive.clone()]
        } else {
            vec![]
        };
        let result = run_confirming_fixture_review(
            &mut store,
            Options {
                archives: &archives,
                native: &worker,
                inference: &worker,
                model: &model,
                percent: 1.,
                max_seconds: Some(900),
                stop_after: Some(stage.as_str()),
            },
            &assets,
            |_| {},
        )
        .unwrap();
        assert!(
            result["plan"]["completed"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == stage.as_str())
        );
        if *stage != library_atlas::workflow::state::PipelineStage::Export {
            assert_eq!(result["plan"]["state"], "interrupted");
        }
    }
    let mut store = Store::open(&work).unwrap();
    let status = pipeline::status(&store).unwrap();
    assert_eq!(status["plan"]["state"], "complete", "{status}");
    assert_eq!(status["resumable"], false);
    assert_eq!(status["plan"]["outcomes"]["observe"]["selected"], 1);
    assert_eq!(status["plan"]["outcomes"]["observe"]["successful"], 1);
    assert!(work.join("inventory.md").is_file());
    assert!(work.join("dossier.md").is_file());
    let before = fs::read(worker.with_extension("requests")).unwrap();
    let scout_requests: Vec<serde_json::Value> = String::from_utf8_lossy(&before)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|r: &serde_json::Value| r["operation"] == "scout")
        .collect();
    // The shared reserve photo is scouted for both tasks before the queues
    // diverge. Shared probes still reuse the same adjacent cache entry.
    assert_eq!(scout_requests[0]["faces"], true);
    assert_eq!(scout_requests[1]["ocr"], true);
    assert_eq!(scout_requests[0]["path"], scout_requests[1]["path"]);
    run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 1.,
            max_seconds: None,
            stop_after: None,
        },
        &assets,
        |_| {},
    )
    .unwrap();
    assert_eq!(before, fs::read(worker.with_extension("requests")).unwrap());
}

#[test]
fn preflight_failure_keeps_selected_archives_and_pins_resume() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let missing = root.path().join("missing");
    assert!(
        run_confirming_fixture_review(
            &mut store,
            Options {
                archives: std::slice::from_ref(&archive),
                native: &missing,
                inference: &worker,
                model: &model,
                percent: 1.,
                max_seconds: None,
                stop_after: None
            },
            &assets,
            |_| {}
        )
        .is_err()
    );
    assert_eq!(
        pipeline::saved(&store).unwrap().unwrap().archives,
        vec![archive]
    );
    assert_eq!(pipeline::status(&store).unwrap()["resumable"], true);
    run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 1.,
            max_seconds: None,
            stop_after: Some("import"),
        },
        &assets,
        |_| {},
    )
    .unwrap();
    fs::write(model.join("weights.safetensors"), "changed fixture").unwrap();
    assert!(
        run_confirming_fixture_review(
            &mut store,
            Options {
                archives: &[],
                native: &worker,
                inference: &worker,
                model: &model,
                percent: 1.,
                max_seconds: None,
                stop_after: None
            },
            &assets,
            |_| {}
        )
        .unwrap_err()
        .to_string()
        .contains("started by another version")
    );
}

#[test]
fn worker_death_recovers_automatically_without_refreshing_allowances() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let mut injected = false;
    let stopped = run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[archive],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 5.,
            max_seconds: Some(900),
            stop_after: None,
        },
        &assets,
        |progress| {
            if progress.stage == "Preparing observe" && !injected {
                fs::write(worker.with_extension("die"), "die once").unwrap();
                injected = true;
            }
        },
    )
    .unwrap();
    assert_eq!(stopped["plan"]["state"], "complete");
    // The observation loop replaces the dead worker itself; the stage is not
    // re-entered, so no pipeline recovery is recorded.
    assert_eq!(
        stopped["plan"]["recoveries"].as_array().unwrap().len(),
        0,
        "{stopped}"
    );
    let config = store.get("visual_config").unwrap();
    let finished = run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 5.,
            max_seconds: None,
            stop_after: None,
        },
        &assets,
        |_| {},
    )
    .unwrap();
    assert_eq!(finished["plan"]["state"], "complete", "{finished}");
    assert_eq!(config, store.get("visual_config").unwrap());
    let retried: i64 = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM visual_jobs WHERE phase='observe' AND attempts=2",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // The worker died during a four-photo batch: all four are retried and
    // the rest of the run halves its width.
    assert_eq!(retried, 4);
    assert_eq!(
        store.get("visual_batch_width_limit").unwrap().as_deref(),
        Some("2")
    );
    let log = fs::read_to_string(worker.with_extension("requests")).unwrap();
    let batches: Vec<serde_json::Value> = log
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .filter(|r: &serde_json::Value| r.get("batch").is_some())
        .collect();
    // After a restart each photo is asked again with exactly its original
    // request, even though the narrower width regroups the batch.
    let rows = |batch: &serde_json::Value| batch["batch"].as_array().unwrap().clone();
    assert!(
        batches.iter().enumerate().any(|(i, batch)| {
            rows(batch).iter().any(|row| {
                batches[..i]
                    .iter()
                    .any(|earlier| rows(earlier).contains(row))
            })
        }),
        "A transport restart must repeat each photo's original request"
    );
    assert!(batches.iter().all(|b| rows(b).len() <= 4));
}

#[test]
fn exhausted_original_failures_export_terminal_coverage_without_endless_resume() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    fs::write(worker.with_extension("fail"), "always fail").unwrap();
    let work = root.path().join("run");
    let mut store = Store::open(&work).unwrap();
    let stopped = run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[archive],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 1.,
            max_seconds: Some(900),
            stop_after: None,
        },
        &assets,
        |_| {},
    )
    .unwrap();
    assert_eq!(stopped["plan"]["state"], "complete_with_errors");
    assert_eq!(stopped["resumable"], false);
    assert!(work.join("dossier.md").is_file());
    let attempts: i64 = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT sum(attempts) FROM visual_jobs WHERE phase='observe'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(attempts, 2);
}

#[test]
fn recovered_spend_exhaustion_finishes_report_without_regranting_time() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("run")).unwrap();
    run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[archive],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 5.,
            max_seconds: Some(900),
            stop_after: Some("freeze"),
        },
        &assets,
        |_| {},
    )
    .unwrap();
    // Synthetic interrupted-request recovery has consumed the original allowance.
    store.seed("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-observation',0,1000000,'interrupted_upper_bound','fixture')",[]).unwrap();
    let finished = run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 5.,
            max_seconds: None,
            stop_after: None,
        },
        &assets,
        |_| {},
    )
    .unwrap();
    assert_eq!(finished["plan"]["state"], "budget_exhausted", "{finished}");
    assert_eq!(finished["resumable"], false);
    assert_eq!(finished["plan"]["visual_max_seconds"], 900);
    assert!(store.root.join("dossier.md").is_file());
}

#[test]
fn forecast_exhaustion_does_not_abandon_healthy_work_in_new_default_policy() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("run")).unwrap();
    run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[archive],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 1.,
            max_seconds: None,
            stop_after: Some("freeze"),
        },
        &assets,
        |_| {},
    )
    .unwrap();
    store.seed("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-observation',0,99999999,'interrupted_upper_bound','synthetic historic charge')",[]).unwrap();
    let done = run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[],
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 1.,
            max_seconds: None,
            stop_after: None,
        },
        &assets,
        |_| {},
    )
    .unwrap();
    assert_eq!(done["plan"]["state"], "complete");
    assert_eq!(done["plan"]["outcomes"]["observe"]["successful"], 1);
}

/// Rewrites the fixture archive so no photo shows a person: the native
/// prelude finds a face only on images numbered 1 or 3.
fn faceless_archive(archive: &Path) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(fs::File::create(archive).unwrap());
    for i in 0..100 {
        zip.start_file(
            format!("photo-{i}.jpg"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(format!("fictional image {}", i + 4).as_bytes())
            .unwrap();
    }
    zip.finish().unwrap();
}

fn review_options<'a>(archives: &'a [PathBuf], worker: &'a Path, model: &'a Path) -> Options<'a> {
    Options {
        archives,
        native: worker,
        inference: worker,
        model,
        percent: 1.,
        max_seconds: None,
        stop_after: None,
    }
}

#[test]
fn hiding_everyone_found_does_not_allow_continue_without_an_owner() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let archives = [archive];
    let waiting = pipeline::run(
        &mut store,
        review_options(&archives, &worker, &model),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(waiting["plan"]["state"], "awaiting_face_review");
    assert_eq!(waiting["no_faces_found"], false);
    let people: Vec<_> = library_atlas::scouting::people(&store)
        .unwrap()
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert!(!people.is_empty());
    library_atlas::scouting::feedback(&store, "hide", serde_json::json!({"people":people}))
        .unwrap();
    assert!(library_atlas::scouting::people(&store).unwrap().is_empty());
    assert_eq!(pipeline::status(&store).unwrap()["no_faces_found"], false);
    let refused = pipeline::run(
        &mut store,
        review_options(&[], &worker, &model),
        true,
        None,
        |_| {},
    )
    .unwrap_err()
    .to_string();
    assert!(refused.contains("This is me"), "{refused}");
}

#[test]
fn a_run_whose_scan_found_no_face_finishes_without_an_owner() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    faceless_archive(&archive);
    let assets = pipeline_fixture::analysis_assets(root.path());
    let work = root.path().join("run");
    let mut store = Store::open(&work).unwrap();
    let archives = [archive];
    let waiting = pipeline::run(
        &mut store,
        review_options(&archives, &worker, &model),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(
        waiting["plan"]["state"], "awaiting_face_review",
        "{waiting}"
    );
    assert_eq!(waiting["no_faces_found"], true, "{waiting}");
    assert!(library_atlas::scouting::faces(&store).unwrap().is_empty());
    let finished = pipeline::run(
        &mut store,
        review_options(&[], &worker, &model),
        true,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(finished["plan"]["state"], "complete", "{finished}");
    let report = fs::read_to_string(work.join("dossier.md")).unwrap();
    assert!(report.contains("has no owner"), "{report}");
    assert!(report.contains("start a new run"), "{report}");
    assert!(!report.contains("Mark yourself"), "{report}");
}

#[test]
fn a_run_stopped_right_after_continue_resumes_to_the_end() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let work = root.path().join("run");
    let mut store = Store::open(&work).unwrap();
    let archives = [archive];
    let waiting = pipeline::run(
        &mut store,
        review_options(&archives, &worker, &model),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(waiting["plan"]["state"], "awaiting_face_review");
    pipeline_fixture::mark_owner(&store);
    // Continue is saved, then the process stops before the run's next save
    // (a quit, a crash, an app update). Preflight is redone here only so its
    // progress report marks that point; the stop is a panic there.
    store
        .write(|tx| Ok(tx.execute("DELETE FROM state WHERE key='fresh_preflight'", [])?))
        .unwrap();
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        pipeline::run(
            &mut store,
            review_options(&[], &worker, &model),
            true,
            None,
            |progress| {
                if progress.stage.starts_with("Preflight") {
                    panic!("fictional stop right after Continue");
                }
            },
        )
    }));
    assert!(stopped.is_err());
    // The review is closed and the app offers to resume, not a dead end.
    let status = pipeline::status(&store).unwrap();
    assert_eq!(status["resumable"], true, "{status}");
    assert_eq!(status["identity_review_ready"], false, "{status}");
    drop(store);
    // A plain resume (not a second Continue) runs to the end.
    let mut store = Store::open(&work).unwrap();
    let finished = pipeline::run(
        &mut store,
        review_options(&[], &worker, &model),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(finished["plan"]["state"], "complete", "{finished}");
    assert_eq!(
        finished["plan"]["outcomes"]["face_review"]["outcome"],
        "user_confirmed"
    );
    assert!(work.join("dossier.md").is_file());
}

#[test]
fn a_hidden_person_is_absent_from_the_published_report() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    fs::write(worker.with_extension("people"), "").unwrap();
    let assets = pipeline_fixture::analysis_assets(root.path());
    let work = root.path().join("run");
    let mut store = Store::open(&work).unwrap();
    let archives = [archive];
    let waiting = pipeline::run(
        &mut store,
        review_options(&archives, &worker, &model),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(waiting["plan"]["state"], "awaiting_face_review");
    let people = library_atlas::scouting::people(&store).unwrap();
    assert!(people.len() >= 2, "{}", people.len());
    let (owner, hidden) = (people[0].id.clone(), people[1].id.clone());
    for (action, body) in [
        ("owner", serde_json::json!({"person":owner})),
        (
            "name",
            serde_json::json!({"person":owner,"label":"Alex Morgan"}),
        ),
        (
            "name",
            serde_json::json!({"person":hidden,"label":"Jordan Lee"}),
        ),
        ("hide", serde_json::json!({"people":[hidden]})),
    ] {
        library_atlas::scouting::feedback(&store, action, body).unwrap();
    }
    let finished = pipeline::run(
        &mut store,
        review_options(&[], &worker, &model),
        true,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(finished["plan"]["state"], "complete", "{finished}");
    let report = fs::read_to_string(work.join("dossier.md")).unwrap();
    assert!(report.contains("Alex Morgan"), "{report}");
    assert!(!report.contains("Jordan Lee"), "{report}");
    let publication = library_atlas::prediction::publication::load(&store, None).unwrap();
    let dossier = serde_json::to_string(&publication.dossier).unwrap();
    assert!(!dossier.contains("Jordan Lee"));
}
