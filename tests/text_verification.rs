mod support;
use support::FixtureStore;

use library_atlas::{scouting, store::Store, verification};
use serde_json::json;
use std::collections::BTreeMap;

fn job() -> verification::Job {
    verification::Job {
        asset: "source-a".into(),
        regions: vec![verification::Region {
            id: "T1".into(),
            source_box: json!([0.1, 0.2, 0.5, 0.1]),
            original_text: "तारीख: १ मई २०२४".into(),
            original_confidence: 0.5,
        }],
    }
}
fn response() -> serde_json::Value {
    json!({"method":"atlas-native-text-crop-1","regions":[{"id":"T1","source_box":[0.1,0.2,0.5,0.1],"variants":[{"language_correction":false,"rows":[{"text":"तारीख: १४ मई २०२४","confidence":0.5}]},{"language_correction":true,"rows":[{"text":"तारीख: १४ मई २०२४","confidence":1.0}]}]}]})
}
#[test]
fn crop_agreement_preserves_original_text_and_never_changes_the_native_record() {
    let checked = verification::validate(&response(), &job()).unwrap();
    assert_eq!(checked["regions"][0]["text"], "तारीख: १४ मई २०२४");
    assert_eq!(checked["regions"][0]["status"], "crop_agreement_unverified");
    assert_eq!(checked["regions"][0]["original_text"], "तारीख: १ मई २०२४");
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let original =
        json!({"ocr":[{"text":"तारीख: १ मई २०२४","box":[0.1,0.2,0.5,0.1],"confidence":0.5}]});
    for (id, stage, body) in [
        ("original", "ocr", &original),
        ("checked", "ocr-verify", &checked),
    ] {
        store
            .seed(
                "INSERT INTO observations VALUES(?,'source-a',?,'fixture','done',?,NULL,1)",
                rusqlite::params![id, stage, body.to_string()],
            )
            .unwrap();
    }
    assert_eq!(
        scouting::records(&store, "ocr").unwrap()["source-a"],
        original
    );
    let effective = verification::records(&store).unwrap();
    assert_eq!(effective["source-a"]["ocr"][0]["text"], "तारीख: १४ मई २०२४");
    let context = library_atlas::grounding::context(&[], &effective["source-a"]);
    assert_eq!(
        context["ocr"][0]["recognition"],
        "crop_agreement_unverified"
    );
    assert!(!context.to_string().contains("तारीख: १ मई २०२४"));
}
#[test]
fn crop_disagreement_weak_scores_and_multiple_lines_stay_unresolved() {
    let mut cases = vec![];
    let mut r = response();
    r["regions"][0]["variants"][0]["rows"][0]["text"] = json!("तारीख: १8 मई २०२४");
    cases.push(r);
    let mut r = response();
    r["regions"][0]["variants"][1]["rows"][0]["confidence"] = json!(0.5);
    cases.push(r);
    let mut r = response();
    r["regions"][0]["variants"][0]["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"text":"Other line","confidence":1.0}));
    cases.push(r);
    for r in cases {
        let result = verification::validate(&r, &job()).unwrap();
        assert_eq!(result["regions"][0]["status"], "unresolved");
        assert_eq!(result["regions"][0]["text"], job().regions[0].original_text);
    }
    let mut wrong = response();
    wrong["regions"][0]["id"] = json!("T2");
    assert!(verification::validate(&wrong, &job()).is_err());
    let mut wrong = response();
    wrong["regions"][0]["source_box"] = json!([0.2, 0.2, 0.5, 0.1]);
    assert!(verification::validate(&wrong, &job()).is_err());
    let mut rounded = response();
    rounded["regions"][0]["source_box"][0] = json!(0.1_f64.next_up());
    assert!(verification::validate(&rounded, &job()).is_ok());
}

#[test]
fn crop_uses_exact_saved_plan_bytes_even_after_a_float_round_trip() {
    use library_atlas::model::digest;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let job = job();
    let original = json!({"ocr":[{"text":job.regions[0].original_text,"box":job.regions[0].source_box,"confidence":0.5}]});
    store
        .seed(
            "INSERT INTO observations VALUES('original',?,'ocr','fixture','done',?,NULL,1)",
            rusqlite::params![job.asset, original.to_string()],
        )
        .unwrap();
    let plan = verification::make_plan(
        std::slice::from_ref(&job.asset),
        &BTreeMap::from([(job.asset.clone(), original)]),
        "revision".into(),
    );
    let serialized = serde_json::to_string(&plan).unwrap();
    let saved = serialized.replace("[0.1,", "[0.10000000000000001,");
    assert_ne!(saved, serialized);
    let parsed: verification::Plan = serde_json::from_str(&saved).unwrap();
    let version = digest(saved.as_bytes());
    assert_ne!(version, digest(&serde_json::to_vec(&parsed).unwrap()));
    store.set("text_verification_plan", &saved).unwrap();

    let checked = verification::validate(&response(), &job)
        .unwrap()
        .to_string();
    let id = digest(format!("{}/{version}", job.asset).as_bytes());
    store
        .seed(
            "INSERT INTO observations VALUES(?,?,'ocr-verify',?,'done',?,NULL,1)",
            rusqlite::params![id, job.asset, version, checked],
        )
        .unwrap();
    let effective = verification::records(&store).unwrap();
    assert_eq!(effective[&job.asset]["ocr"][0]["text"], "तारीख: १४ मई २०२४");
    let audit = library_atlas::workflow::coverage::native(&store).unwrap();
    assert_eq!(audit["stages"]["ocr-verify"]["required"], 1);
    assert_eq!(audit["stages"]["ocr-verify"]["done"], 1);
}
#[test]
fn crop_plan_is_bounded_deterministic_and_only_uses_selected_sources() {
    let mut selected: Vec<_> = (0..20).map(|i| format!("A{i:02}")).collect();
    let ocr:BTreeMap<_,_>=(0..21).map(|i|(format!("A{i:02}"),json!({"ocr":[{"text":"Date: 25 April","confidence":0.5,"box":[0.1,0.1,0.5,0.1]},{"text":"Reference: 123","confidence":0.3,"box":[0.1,0.3,0.5,0.1]},{"text":"Third: 345","confidence":0.5,"box":[0.1,0.5,0.5,0.1]}]}))).collect();
    let plan = verification::make_plan(&selected, &ocr, "fixed".into());
    selected.reverse();
    assert_eq!(
        serde_json::to_value(&plan).unwrap(),
        serde_json::to_value(verification::make_plan(&selected, &ocr, "fixed".into())).unwrap()
    );
    assert_eq!(plan.jobs.iter().map(|j| j.regions.len()).sum::<usize>(), 4);
    assert!(
        plan.jobs
            .iter()
            .all(|j| j.regions.len() <= 2 && selected.contains(&j.asset))
    );
    assert!(plan.jobs.iter().all(|j| j.asset != "A20"));
}

#[test]
#[cfg(unix)]
fn crop_runtime_bounds_repairs_reuses_results_and_keeps_contexts_frozen() {
    use library_atlas::{inventory, model::digest, profile, sampling, visual, worker::Worker};
    use std::{fs, io::Write, os::unix::fs::PermissionsExt};
    for mode in ["retry", "budget", "configured_budget", "interrupted"] {
        let exhausted = mode == "budget" || mode == "configured_budget";
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("input.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file("image.png", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"fictional image").unwrap();
        zip.finish().unwrap();
        let mut store = Store::open(&dir.path().join("run")).unwrap();
        let inv = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
        let plan = sampling::candidates(&inv, 100.0, "crop-test", 2, 2).unwrap();
        let body = serde_json::to_string(&plan).unwrap();
        let id = digest(body.as_bytes());
        store
            .seed(
                "INSERT INTO samples VALUES(?,?,?)",
                rusqlite::params![id, inv.snapshot, body],
            )
            .unwrap();
        store.set("candidates", &id).unwrap();
        let worker = dir.path().join("native.py");
        fs::write(&worker, r#"#!/usr/bin/python3
import json,sys,time
from pathlib import Path
counter=Path(__file__).with_suffix('.count')
print(json.dumps({'ready':'crop-test'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if r['operation']=='scout':
  print(json.dumps({'faces':[],'ocr':[{'text':'Date: uncertain','box':[0.1,0.2,0.5,0.1],'confidence':0.5}]}),flush=True);continue
 n=int(counter.read_text()) if counter.exists() else 0
 counter.write_text(str(n+1));time.sleep(0.01)
 if n==0:
  if '--crash-once' in sys.argv: sys.exit(1)
  print(json.dumps({'error':'temporary fixture failure'}),flush=True);continue
 rows=[{'id':x['id'],'source_box':x['box'],'variants':[{'language_correction':b,'rows':[{'text':'Date: 25 April','confidence':1.0}]} for b in [False,True]]} for x in r['regions']]
 print(json.dumps({'method':'atlas-native-text-crop-1','regions':rows}),flush=True)
"#).unwrap();
        fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
        let mut worker_process = Worker::start(
            &worker,
            &["--crash-once".into()]
                .into_iter()
                .filter(|_| mode == "interrupted")
                .collect::<Vec<_>>(),
        )
        .unwrap();
        scouting::run(&store, &mut worker_process, |_| {}).unwrap();
        profile::freeze(&store).unwrap();
        if exhausted {
            store.seed("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-observation',0,45000,'complete','fixture')",[]).unwrap();
        }
        if mode == "configured_budget" {
            let config = visual::Config {
                version: "test".into(),
                contract: "test".into(),
                model_digest: "test".into(),
                worker_digest: "test".into(),
                sample: store.get("visual_sample").unwrap().unwrap(),
                max_tokens: 1200,
                max_seconds: 60,
                max_repairs: 1,
                max_batch_width: 4,
                max_alignment_tokens: 32,
                max_input_tokens: 8192,
                mode: "test".into(),
            };
            store
                .set("visual_config", &serde_json::to_string(&config).unwrap())
                .unwrap();
        }
        if mode == "interrupted" {
            assert!(verification::run(&store, &mut worker_process, Some(60), |_| {}).is_err());
            assert!(store.get("text_verification_result").unwrap().is_none());
            drop(worker_process);
            // Simulate losing the controller before it could durably record
            // the failed request's duration: resume must charge 30 seconds.
            store
                .seed(
                    "UPDATE observations SET status='running' WHERE stage='ocr-verify'",
                    [],
                )
                .unwrap();
            store.seed("UPDATE runtime_ledger SET status='running',elapsed_ms=NULL WHERE phase='visual-text-verification'",[]).unwrap();
            worker_process = Worker::start(&worker, &[]).unwrap();
        }
        let result = verification::run(
            &store,
            &mut worker_process,
            if mode == "configured_budget" {
                None
            } else {
                Some(60)
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(result["accepted_readings"], usize::from(!exhausted));
        let frozen = verification::records(&store).unwrap();
        // Even removing the global time limit later cannot reopen a finished
        // crop stage and mutate contexts used by visual jobs.
        assert_eq!(
            result,
            verification::run(&store, &mut worker_process, None, |_| {}).unwrap()
        );
        assert_eq!(frozen, verification::records(&store).unwrap());
        if exhausted {
            assert!(!worker.with_extension("count").exists());
        } else {
            assert_eq!(
                fs::read_to_string(worker.with_extension("count")).unwrap(),
                "2"
            );
            assert!(visual::elapsed_seconds(&store).unwrap() >= 0.02);
            if mode == "interrupted" {
                assert!(visual::elapsed_seconds(&store).unwrap() >= 30.0);
            }
            assert_eq!(
                frozen[&inv.assets[0].id]["ocr"][0]["text"],
                "Date: 25 April"
            );
        }
    }
}
