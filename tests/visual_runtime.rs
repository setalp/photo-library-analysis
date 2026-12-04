#![cfg(unix)]
mod support;
use support::{FixtureStore, executable};

use library_atlas::{
    completion, evidence, inventory, model::digest, profile, reconcile, sampling, scouting,
    store::Store, visual, worker::Worker,
};
use std::{fs, io::Write};
#[test]
fn visual_requests_are_bounded_resumable_and_pinned_to_model_bytes() {
    exercise_visual_runtime(None, false);
}

#[test]
fn lower_execution_width_preserves_sample_model_and_request_budgets() {
    exercise_visual_runtime(Some(1), false);
}

#[test]
fn completion_allowance_resumes_bounded_work_without_resetting_history() {
    exercise_visual_runtime(Some(1), true);
}

fn exercise_visual_runtime(width: Option<usize>, continuing: bool) {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("input.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for i in 0..2 {
        zip.start_file(
            format!("image-{i}.jpg"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(format!("fixture-{i}").as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let inv = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    let plan = sampling::candidates(&inv, 100.0, "visual-test", 2, 2).unwrap();
    let body = serde_json::to_string(&plan).unwrap();
    let id = digest(body.as_bytes());
    store
        .seed(
            "INSERT INTO samples VALUES(?,?,?)",
            rusqlite::params![id, inv.snapshot, body],
        )
        .unwrap();
    store.set("candidates", &id).unwrap();
    let native = root.path().join("native.py");
    executable(
        &native,
        "#!/usr/bin/python3\nimport sys,json\nprint(json.dumps({'ready':'native-test'}),flush=True)\nfor line in sys.stdin:\n print(json.dumps({'faces':[],'ocr':[{'text':'Fixture event','box':[0.1,0.1,0.5,0.1]}]}),flush=True)\n",
    );
    scouting::run(&store, &mut Worker::start(&native, &[]).unwrap(), |_| {}).unwrap();
    profile::freeze(&store).unwrap();
    let inference = root.path().join("inference.py");
    executable(
        &inference,
        r#"#!/usr/bin/python3
import sys,json
from pathlib import Path
counter=Path(__file__).with_suffix('.count')
print(json.dumps({'ready':'atlas-guided-v3'}),flush=True)
for line in sys.stdin:
 request=json.loads(line)
 if 'measure' in request:
  print(json.dumps({'measurements':[{'id':r['id'],'input_tokens':9000 if counter.with_suffix('.oversize').exists() and 'findings' in r.get('schema','') else 100} for r in request['measure']]}),flush=True);continue
 if 'batch' not in request:
  counter.write_text(str(int(counter.read_text())+1))
  allowed=json.loads(request['schema'])['properties']['findings']['items']['properties']['source_ids']['items']['enum']
  body={'findings':[{'description':'These sources describe a fixture event; attendance is unresolved.','status':'source_description','source_ids':allowed,'conflicting_source_ids':[],'alternatives':[]}],'limitations':['Supplied sources do not establish attendance.']}
  print(json.dumps({'id':request['id'],'body':body}),flush=True);continue
 with counter.with_suffix('.widths').open('a') as log:log.write(str(len(request['batch']))+'\n')
 results=[]
 for r in request['batch']:
  with counter.with_suffix('.prompts').open('a') as log:log.write(json.dumps(r['prompt'])+'\n')
  count=int(counter.read_text()) if counter.exists() else 0;counter.write_text(str(count+1))
  body={'medium':'document','layout':'text_dominant','visible':[],'documentary':[{'subject':'unspecified','role':'unlabeled text','value':'Fixture event','quote':'Fixture event','ocr_ids':['T1']}],'uncertainties':[]}
  if 'scene_context' in r['schema']: body['scene_context']={'settings':[]}
  results.append({'id':'wrong-source' if count==0 else r['id'],'body':body})
 print(json.dumps({'results':results}),flush=True)
"#,
    );
    let model = root.path().join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), "{}").unwrap();
    fs::write(model.join("weights.safetensors"), "fictional weights").unwrap();
    let frozen_sample = store.get("visual_sample").unwrap();
    if let Some(width) = width {
        assert!(visual::set_batch_width_limit(&store, 0).is_err());
        assert!(visual::set_batch_width_limit(&store, 5).is_err());
        visual::set_batch_width_limit(&store, width).unwrap();
        visual::set_batch_width_limit(&store, width).unwrap();
    }
    assert!(visual::enrich(&store, &native, &inference, &model, 600, false, |_| {}).is_err());
    assert!(completion::grant(&store, "Missing original run", true).is_err());
    let mut charged = false;
    let mut result = visual::enrich(&store, &native, &inference, &model, 600, true, |progress| {
        if continuing && progress.stage == "visual" && progress.completed == 2 && !charged {
            // Consume the original time allowance after one saved success and one
            // failed request, before its repair. Only a fixture ledger is edited.
            store.seed("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-observation',0,500000,'complete','fixture runtime')", []).unwrap();
            charged = true;
        }
    }).unwrap();
    if continuing {
        assert_eq!(result["successful"], 1);
        assert!(completion::grant_findings(&store, "Before observations finish", true).is_err());
        let original = store.get("visual_config").unwrap().unwrap();
        let before = store
            .snapshot()
            .unwrap()
            .query_row(
                "SELECT body FROM visual_jobs WHERE phase='observe' AND status='done'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap();
        let retry = visual::enrich(&store, &native, &inference, &model, 600, true, |_| {}).unwrap();
        assert_eq!(retry["successful"], 1);
        assert_eq!(
            fs::read_to_string(inference.with_extension("count")).unwrap(),
            "2"
        );
        assert!(completion::grant(&store, "Reason", false).is_err());
        assert!(completion::grant(&store, " ", true).is_err());
        assert!(store.get("completion_extension").unwrap().is_none());
        let extension =
            completion::grant(&store, "Finish the frozen fixture sample", true).unwrap();
        assert_eq!(extension.original_visual_seconds, 600);
        assert_eq!(extension.visual_seconds, 7800);
        assert_eq!(extension.baseline["completed_observations"], 1);
        assert_eq!(extension.baseline["observation_attempts"], 2);
        let audit = store.get("completion_extension").unwrap();
        completion::grant(&store, "Repeated request", true).unwrap();
        assert_eq!(store.get("completion_extension").unwrap(), audit);
        assert_eq!(store.get("visual_config").unwrap().unwrap(), original);
        assert_eq!(store.get("visual_sample").unwrap(), frozen_sample);
        assert!(visual::elapsed_seconds(&store).unwrap() >= 500.0);
        result = visual::enrich(&store, &native, &inference, &model, 600, true, |_| {}).unwrap();
        assert_eq!(result["effective_max_seconds"], 7800);
        let preserved:i64=store.snapshot().unwrap().query_row("SELECT count(*) FROM visual_jobs WHERE phase='observe' AND status='done' AND body=? AND attempts=1", [&before], |r|r.get(0)).unwrap();
        assert_eq!(preserved, 1);
    }
    assert_eq!(result["successful"], 2);
    for line in fs::read_to_string(inference.with_extension("prompts"))
        .unwrap()
        .lines()
    {
        let prompt: String = serde_json::from_str(line).unwrap();
        assert!(prompt.contains("scene_context"));
    }
    assert_eq!(
        result["configuration"]["contract"],
        library_atlas::workflow::observation_contract(&store).unwrap()
    );
    if continuing {
        let original = store.get("completion_extension").unwrap();
        assert!(completion::grant_findings(&store, "Reason", false).is_err());
        let extension =
            completion::grant_findings(&store, "Complete findings after bounded timeouts", true)
                .unwrap();
        assert_eq!(extension.maximum_seconds, 5400);
        assert_eq!(completion::RECONCILIATION_DEADLINE, 360);
        let audit = store.get("findings_completion_extension").unwrap();
        completion::grant_findings(&store, "Repeated continuation", true).unwrap();
        assert_eq!(store.get("findings_completion_extension").unwrap(), audit);
        assert_eq!(store.get("completion_extension").unwrap(), original);
        assert_eq!(completion::visual_limit(&store, 600).unwrap(), 7800);
    }

    assert_eq!(store.get("visual_sample").unwrap(), frozen_sample);
    if let Some(width) = width {
        assert_eq!(result["execution_batch_width_limit"], width);
        assert_eq!(result["configuration"]["max_batch_width"], 4);
        assert_eq!(result["execution_history"].as_array().unwrap().len(), 1);
        assert!(
            fs::read_to_string(inference.with_extension("widths"))
                .unwrap()
                .lines()
                .all(|line| line.parse::<usize>().unwrap() <= width)
        );
    }
    assert_eq!(
        fs::read_to_string(inference.with_extension("count")).unwrap(),
        "3"
    );
    if continuing {
        fs::write(inference.with_extension("oversize"), "fixture").unwrap();
        assert!(reconcile::run(&store, &inference, &model, true, |_| {}).is_err());
        assert_eq!(
            store
                .snapshot()
                .unwrap()
                .query_row(
                    "SELECT sum(attempts) FROM visual_jobs WHERE phase='reconcile'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert_eq!(
            fs::read_to_string(inference.with_extension("count")).unwrap(),
            "3"
        );
        fs::remove_file(inference.with_extension("oversize")).unwrap();
    }
    let result = reconcile::run(&store, &inference, &model, true, |_| {}).unwrap();
    assert_eq!(result["successful_packets"], 1);
    assert_eq!(
        fs::read_to_string(inference.with_extension("count")).unwrap(),
        "4"
    );
    let packets = reconcile::records(&store).unwrap();
    assert!(
        serde_json::to_string(&packets)
            .unwrap()
            .contains("These sources describe a fixture event")
    );
    if continuing {
        store.seed("INSERT INTO runtime_ledger(phase,started_ms,status,detail) VALUES('reconciliation-request',0,'running','fixture interruption')",[]).unwrap();
    }
    reconcile::run(&store, &inference, &model, true, |_| {}).unwrap();
    if continuing {
        let charge:(i64,String)=store.snapshot().unwrap().query_row("SELECT elapsed_ms,status FROM runtime_ledger WHERE detail LIKE 'fixture interruption%'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(charge, (360000, "interrupted_upper_bound".into()));
    }
    assert_eq!(
        fs::read_to_string(inference.with_extension("count")).unwrap(),
        "4"
    );
    evidence::exclude(&store, &inv.assets[0].id, true, "test source removal").unwrap();
    assert!(reconcile::records(&store).unwrap().is_empty());
    assert!(reconcile::run(&store, &inference, &model, true, |_| {}).is_err());
    reconcile::refresh_plan(&store).unwrap();
    assert_eq!(
        reconcile::run(&store, &inference, &model, true, |_| {}).unwrap()["successful_packets"],
        1
    );
    assert_eq!(
        fs::read_to_string(inference.with_extension("count")).unwrap(),
        "5"
    );
    evidence::exclude(&store, &inv.assets[0].id, false, "test restore").unwrap();
    reconcile::refresh_plan(&store).unwrap();
    // Only the explicit extension permits one additional packet; a changed
    // snapshot alone cannot reset the run-wide reconciliation request cap.
    let reconciled = reconcile::run(&store, &inference, &model, true, |_| {}).unwrap();
    assert_eq!(
        reconciled["maximum_attempts"],
        if continuing { 3 } else { 2 }
    );
    assert_eq!(reconciled["maximum_seconds"], 5400);
    let expected = if continuing { "6" } else { "5" };
    assert_eq!(
        fs::read_to_string(inference.with_extension("count")).unwrap(),
        expected
    );
    let again = visual::enrich(&store, &native, &inference, &model, 600, true, |_| {}).unwrap();
    assert_eq!(again["successful"], 2);
    assert_eq!(
        fs::read_to_string(inference.with_extension("count")).unwrap(),
        expected
    );
    let manifest = fs::read(store.root.join("model-manifest.json")).unwrap();
    fs::write(model.join("weights.safetensors"), "changed model bytes").unwrap();
    assert!(visual::enrich(&store, &native, &inference, &model, 600, true, |_| {}).is_err());
    assert_eq!(
        manifest,
        fs::read(store.root.join("model-manifest.json")).unwrap()
    );
    let attempts: i64 = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT sum(attempts) FROM visual_jobs WHERE phase='observe'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(attempts, 3);
    let saved:i64=store.snapshot().unwrap().query_row("SELECT count(*) FROM inference_attempts a JOIN visual_jobs j ON a.job_id=j.id WHERE j.phase='observe'",[],|r|r.get(0)).unwrap();
    assert_eq!(saved, 3);
    let errors: i64 = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM inference_attempts WHERE error IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(errors, 1);
}
