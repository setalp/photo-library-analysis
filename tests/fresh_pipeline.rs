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
  if r.get('ocr') and log.with_suffix('.ocr-unavailable').exists():
   print(json.dumps({'error':'Cannot read text','error_domain':'TextRecognition.CRImageReaderError'}),flush=True);continue
  body={'values':[],'warnings':[],'extraction':'fixture'} if r['operation']=='metadata' else {'faces':[],'ocr':[]}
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
   rows.append({'id':q['id'],'body':out})
  body={'results':rows}
 else:
  schema=json.loads(r['schema'])
  if 'facts' in schema.get('properties',{}):
   out={'facts':[{'kind':'event','label':'Event','value':'Birthday party','quote':'Event: Birthday party on 2026-06-10','regions':['T1'],'subject':'','subject_quote':'','document_date':'2026-06-10','relationship':None}]} if log.with_suffix('.reviewed').exists() else {'facts':[]}
  elif set(schema['properties'])=={'basis'}:
   evidence=json.loads(r['prompt'].rsplit('\n',1)[1])['evidence'][0]
   out={'basis':[evidence['id']]}
  else:
   allowed=schema['properties']['findings']['items']['properties']['source_ids']['items']['enum']
   desc='The birthday event date is explicitly printed.' if log.with_suffix('.reviewed').exists() else 'A tree is visible in the supplied source.'
   alternatives=['S1','It could be a different celebration.'] if log.with_suffix('.reviewed').exists() else []
   out={'findings':[{'description':desc,'status':'source_description','source_ids':allowed[:1],'conflicting_source_ids':[],'alternatives':alternatives}],'limitations':['Fictional integration fixture.']}
  body={'id':r['id'],'body':out}
 print(json.dumps(body),flush=True)
"#,
    )
}

#[test]
fn reviewed_photo_retry_requests_only_the_failed_section() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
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
        |_| {},
    )
    .unwrap();
    assert_eq!(review["plan"]["state"], "awaiting_face_review");
    fs::write(worker.with_extension("bad-section"), "").unwrap();
    let status = pipeline::run(&mut store, options(&[], Some("observe")), true, |_| {}).unwrap();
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
    let review = pipeline::run(&mut store, options(&archives), false, |_| {}).unwrap();
    assert_eq!(review["plan"]["state"], "awaiting_face_review");
    assert_eq!(
        review["plan"]["outcomes"]["import"]["unreadable_archives"],
        1
    );
    fs::write(worker.with_extension("measurement-fault"), "").unwrap();
    let finished = pipeline::run(&mut store, options(&[]), true, |_| {}).unwrap();
    assert_eq!(finished["plan"]["stage"], "finished");
    assert_eq!(finished["plan"]["state"], "complete_with_errors");
    assert_eq!(finished["plan"]["outcomes"]["observe"]["successful"], 9);
    let report = fs::read_to_string(store.root.join("connected-profile.md")).unwrap();
    assert!(report.contains("1 selected ZIP parts could not be read"));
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
        |progress| {
            if progress.stage == "inventory" && progress.completed == 1 {
                fs::write(worker.with_extension("model-offline"), "").unwrap();
            }
        },
    )
    .unwrap();
    assert_eq!(review["plan"]["state"], "awaiting_face_review");
    assert!(review["plan"]["outcomes"]["automatic_gaps"]["preview"].is_object());
    let result = pipeline::run(&mut store, options(&[]), true, |_| {}).unwrap();
    assert_eq!(result["plan"]["stage"], "finished");
    assert_eq!(result["plan"]["state"], "complete_with_errors");
    assert_eq!(
        result["plan"]["outcomes"]["observe"]["state"],
        "complete_with_gaps"
    );
    let report = fs::read_to_string(store.root.join("connected-profile.md")).unwrap();
    assert!(report.contains("phases could not finish after automatic recovery"));
}

#[test]
fn fresh_pilot_reaches_photo_analysis_during_a_crop_backend_outage() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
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
        |_| {},
    )
    .unwrap();
    let result = pipeline::run(&mut store, options(&[], Some("observe")), true, |_| {}).unwrap();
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
    let mut through_scouting = opts(true);
    through_scouting.stop_after = Some("scout_final");
    let before_preview = pipeline::run(&mut store, through_scouting, false, |_| {}).unwrap();
    assert_eq!(before_preview["identity_review_ready"], false);
    let denied =
        library_atlas::scouting::feedback(&store, "auto_group", serde_json::json!({})).unwrap_err();
    assert_eq!(
        denied.to_string(),
        "Face review opens after the image preview"
    );
    let first = pipeline::run(&mut store, opts(false), false, |_| {}).unwrap();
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
    assert_eq!(first["plan"]["outcomes"]["preview"]["done"], 1);
    assert!(
        first["plan"]["outcomes"]["early_documents"]["successful"]
            .as_u64()
            .unwrap()
            >= 1
    );
    assert!(store.get("visual_sample").unwrap().is_none());
    assert!(library_atlas::profile::freeze(&store).is_err());
    drop(store);
    let mut store = Store::open(&work).unwrap();
    let before = fs::read(worker.with_extension("requests")).unwrap();
    let paused = pipeline::run(&mut store, opts(false), false, |_| {}).unwrap();
    assert_eq!(paused["plan"]["state"], "awaiting_face_review");
    assert_eq!(
        paused["plan"]["outcomes"]["initial_face_grouping"],
        *grouping
    );
    assert_eq!(fs::read(worker.with_extension("requests")).unwrap(), before);
    let final_status = pipeline::run(&mut store, opts(false), true, |_| {}).unwrap();
    assert_eq!(final_status["plan"]["stage"], "finished", "{final_status}");
    assert_eq!(final_status["plan"]["state"], "complete", "{final_status}");
    let stages = final_status["plan"]["completed"].as_array().unwrap();
    assert_eq!(
        final_status["plan"]["outcomes"]["completion_audit"]["checks"]["image_preview"],
        true
    );
    let at = |name| stages.iter().position(|stage| stage == name).unwrap();
    assert!(at("observe") < at("main_documents") && at("main_documents") < at("context"));
    let report = fs::read_to_string(work.join("connected-profile.md")).unwrap();
    assert!(report.contains("## important dates"));
    assert!(report.contains("2026-06-10"));
    assert!(report.contains("The birthday event date is explicitly printed."));
    assert!(report.contains("[Model source 1]"));
    let presentation = library_atlas::connected::presentation::published(&store).unwrap();
    assert_eq!(
        presentation["revision"],
        final_status["plan"]["outcomes"]["export"]["revision"]
    );
    assert!(presentation["people"].is_array());
    let raw: String = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT body FROM visual_jobs WHERE phase='reconcile' AND status='done' LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let result: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        result["findings"][0]["alternatives"],
        serde_json::json!(["It could be a different celebration."])
    );
    let citation = result["findings"][0]["source_ids"][0].as_str().unwrap();
    let unrelated = store
        .inventory()
        .unwrap()
        .assets
        .into_iter()
        .find(|asset| {
            asset.id != citation
                && !library_atlas::scouting::plan(&store)
                    .unwrap()
                    .ocr
                    .contains(&asset.id)
                && !library_atlas::visual::records(&store)
                    .unwrap()
                    .contains_key(&asset.id)
        })
        .unwrap();
    library_atlas::evidence::exclude(&store, &unrelated.id, true, "fixture unrelated exclusion")
        .unwrap();
    let revised = library_atlas::connected::build(&store).unwrap();
    assert_eq!(revised.coverage["published_synthesis_findings"], 1);
    library_atlas::evidence::exclude(&store, citation, true, "fixture cited exclusion").unwrap();
    let revised = library_atlas::connected::build(&store).unwrap();
    assert_eq!(revised.coverage["published_synthesis_findings"], 0);
}

#[test]
fn fresh_one_percent_resumes_every_checkpoint_without_repeating_requests() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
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
    assert!(work.join("connected-profile.md").is_file());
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
        |_| {},
    )
    .unwrap();
    assert_eq!(before, fs::read(worker.with_extension("requests")).unwrap());
}

#[test]
fn preflight_failure_keeps_selected_archives_and_pins_resume() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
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
            |_| {}
        )
        .unwrap_err()
        .to_string()
        .contains("Pinned workers/model changed")
    );
}

#[test]
fn worker_death_recovers_automatically_without_refreshing_allowances() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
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
        |progress| {
            if progress.stage == "Preparing observe" && !injected {
                fs::write(worker.with_extension("die"), "die once").unwrap();
                injected = true;
            }
        },
    )
    .unwrap();
    assert_eq!(stopped["plan"]["state"], "complete");
    assert_eq!(stopped["plan"]["recoveries"].as_array().unwrap().len(), 1);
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
    assert_eq!(retried, 1);
    let log = fs::read_to_string(worker.with_extension("requests")).unwrap();
    let batches: Vec<serde_json::Value> = log
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .filter(|r: &serde_json::Value| r.get("batch").is_some())
        .collect();
    assert!(
        batches
            .iter()
            .enumerate()
            .any(|(i, batch)| batches[..i].contains(batch)),
        "A transport restart must repeat the exact original request"
    );
}

#[test]
fn feedback_before_export_reopens_reconciliation_with_original_budget() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    fs::write(
        worker.with_extension("reviewed"),
        "fixture document evidence",
    )
    .unwrap();
    let work = root.path().join("run");
    let mut store = Store::open(&work).unwrap();
    let mut initial_limit = None;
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
        |progress| {
            if progress.stage == "Preparing export" && initial_limit.is_none() {
                let review = Store::open_live(&work).unwrap();
                let checkpoint = pipeline::saved(&review).unwrap().unwrap();
                initial_limit = checkpoint.outcomes["reconcile"]["maximum_attempts"].as_i64();
                let sample: serde_json::Value = serde_json::from_str(
                    &fs::read_to_string(work.join("visual-sample.json")).unwrap(),
                )
                .unwrap();
                let selected = sample["selected"].as_array().unwrap();
                let id = review
                    .inventory()
                    .unwrap()
                    .assets
                    .into_iter()
                    .find(|a| {
                        !selected.iter().any(|v| v["asset"] == a.id)
                            && !library_atlas::scouting::plan(&review)
                                .unwrap()
                                .ocr
                                .contains(&a.id)
                    })
                    .unwrap()
                    .id;
                library_atlas::evidence::exclude(&review, &id, true, "fictional live review")
                    .unwrap();
            }
        },
    )
    .unwrap();
    let initial_limit = initial_limit.expect("reconciliation was planned before export");
    assert!(initial_limit > 0);
    assert!(
        matches!(
            stopped["plan"]["state"].as_str(),
            Some("complete" | "budget_exhausted")
        ),
        "{}",
        stopped["plan"]["outcomes"]["reconcile"]
    );
    assert!(work.join("connected-profile.md").is_file());
    let finished = run_confirming_fixture_review(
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
        |_| {},
    )
    .unwrap();
    assert_eq!(finished["plan"]["state"], stopped["plan"]["state"]);
    let outcome = &finished["plan"]["outcomes"]["reconcile"];
    assert_eq!(outcome["maximum_attempts"], initial_limit);
    let requests: i64 = store.snapshot().unwrap().query_row(
        "SELECT count(*) FROM inference_attempts WHERE job_id IN (SELECT id FROM visual_jobs WHERE phase='reconcile')", [],
        |r| r.get(0),
    ).unwrap();
    assert!((1..=initial_limit).contains(&requests));
    assert_eq!(
        library_atlas::connected::build(&store).unwrap().revision,
        finished["plan"]["outcomes"]["export"]["revision"]
            .as_str()
            .unwrap()
    );
}

#[test]
fn exhausted_original_failures_export_terminal_coverage_without_endless_resume() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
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
        |_| {},
    )
    .unwrap();
    assert_eq!(stopped["plan"]["state"], "complete_with_errors");
    assert_eq!(stopped["resumable"], false);
    assert_eq!(
        stopped["plan"]["outcomes"]["reconcile"]["skipped"],
        "no_usable_original_observations"
    );
    assert!(work.join("connected-profile.md").is_file());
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
        |_| {},
    )
    .unwrap();
    assert_eq!(finished["plan"]["state"], "budget_exhausted", "{finished}");
    assert_eq!(finished["resumable"], false);
    assert_eq!(finished["plan"]["visual_max_seconds"], 900);
    assert!(store.root.join("connected-profile.md").is_file());
}

#[test]
fn forecast_exhaustion_does_not_abandon_healthy_work_in_new_default_policy() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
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
        |_| {},
    )
    .unwrap();
    assert_eq!(done["plan"]["state"], "complete");
    assert_eq!(done["plan"]["outcomes"]["observe"]["successful"], 1);
}
