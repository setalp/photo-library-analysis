#![cfg(unix)]
mod support;
use support::{FixtureStore, executable};

use library_atlas::{
    evidence, inventory, model::digest, profile, reconcile, sampling, scouting, store::Store,
    worker::Worker,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    native: PathBuf,
    model: PathBuf,
    worker: PathBuf,
    ids: Vec<String>,
}
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("input.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for i in 0..2 {
        zip.start_file(format!("{i}.png"), zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(format!("fixture-{i}").as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let root = dir.path().join("run");
    let mut s = Store::open(&root).unwrap();
    let inv = inventory::import(&mut s, &[archive], None, None, |_| {}).unwrap();
    let plan = sampling::candidates(&inv, 100., "concurrency", 2, 2).unwrap();
    let body = serde_json::to_string(&plan).unwrap();
    let id = digest(body.as_bytes());
    s.seed(
        "INSERT INTO samples VALUES(?,?,?)",
        rusqlite::params![id, inv.snapshot, body],
    )
    .unwrap();
    s.set("candidates", &id).unwrap();
    let native = dir.path().join("native.py");
    executable(
        &native,
        r#"#!/usr/bin/python3
import sys,json
print(json.dumps({'ready':'native-test'}),flush=True)
for line in sys.stdin:
 print(json.dumps({'faces':[],'ocr':[{'text':'Fixture event','confidence':1.0,'box':[0.1,0.1,0.5,0.1]}]}),flush=True)
"#,
    );
    scouting::run(&s, &mut Worker::start(&native, &[]).unwrap(), |_| {}).unwrap();
    for (i, a) in inv.assets.iter().enumerate() {
        let b = json!({"faces":[{"box":[0.1,0.2,0.3,0.4],"detection_confidence":1.0,"embedding":if i==0 {vec![1.,0.]} else {vec![0.,1.]},"thumbnail":""}]});
        s.seed(
            "UPDATE observations SET body=? WHERE asset=? AND stage='faces'",
            rusqlite::params![b.to_string(), a.id],
        )
        .unwrap();
    }
    profile::freeze(&s).unwrap();
    let model = dir.path().join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), "{}").unwrap();
    let worker = dir.path().join("inference.py");
    executable(
        &worker,
        r#"#!/usr/bin/python3
import sys,json,time,os
from pathlib import Path
root=Path(__file__).parent
print(json.dumps({'ready':'atlas-guided-v3'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'measure' in r:
  print(json.dumps({'measurements':[{'id':x['id'],'input_tokens':100} for x in r['measure']]}),flush=True);continue
 phase='observe' if 'batch' in r else 'reconcile'
 with (root/'calls.jsonl').open('a') as f:f.write(json.dumps({'phase':phase,'request':r})+'\n')
 (root/(phase+'.entered')).write_text(str(os.getpid()))
 deadline=time.monotonic()+15
 while (root/(phase+'.hold')).exists():
  if time.monotonic()>deadline:raise RuntimeError('fixture barrier timed out')
  time.sleep(.01)
 if phase=='observe':
  body={'medium':'document','layout':'text_dominant','visible':[],'documentary':[{'subject':'unspecified','role':'unlabeled text','value':'Fixture event','quote':'Fixture event','ocr_ids':['T1']}],'uncertainties':[],'scene_context':{'settings':[]}}
  result={'results':[{'id':x['id'],'body':body} for x in r['batch']]}
 else:
  allowed=json.loads(r['schema'])['properties']['findings']['items']['properties']['source_ids']['items']['enum']
  result={'id':r['id'],'body':{'findings':[{'description':'A fictional source statement.','status':'source_description','source_ids':allowed,'conflicting_source_ids':[],'alternatives':[]}],'limitations':[]}}
 print(json.dumps(result),flush=True)
"#,
    );
    Fixture {
        root,
        native,
        worker,
        model,
        ids: inv.assets.iter().map(|a| a.id.clone()).collect(),
        dir,
    }
}
fn cli(f: &Fixture, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_library-atlas"));
    c.arg("--work").arg(&f.root).args(args);
    c
}
fn call(f: &Fixture, args: &[&str]) -> Value {
    let o = cli(f, args).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap()
}
struct Running(Option<Child>);
impl Running {
    fn finish(mut self) -> Value {
        let o = self.0.take().unwrap().wait_with_output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice(&o.stdout).unwrap()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(c) = self.0.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
fn start(f: &Fixture, phase: &str, hold: bool) -> Running {
    if hold {
        fs::write(f.dir.path().join(format!("{phase}.hold")), "wait").unwrap();
    }
    let command = if phase == "observe" {
        "enrich"
    } else {
        "reconcile"
    };
    let mut c = cli(
        f,
        &[
            command,
            "--inference-worker",
            f.worker.to_str().unwrap(),
            "--model",
            f.model.to_str().unwrap(),
            "--development",
        ],
    );
    if phase == "observe" {
        c.args([
            "--native-worker",
            f.native.to_str().unwrap(),
            "--max-seconds",
            "600",
        ]);
    } else {
        c.arg("--refresh");
    }
    let child = Running(Some(
        c.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    if hold {
        let start = Instant::now();
        while !f.dir.path().join(format!("{phase}.entered")).exists() {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
    }
    child
}
fn release(f: &Fixture, phase: &str) {
    fs::remove_file(f.dir.path().join(format!("{phase}.hold"))).unwrap();
}

#[test]
fn review_and_snapshot_reads_work_during_observation_without_repeating_pixels() {
    let f = fixture();
    let frozen = fs::read(f.root.join("visual-sample.json")).unwrap();
    let run = start(&f, "observe", true);
    assert!(Store::open(&f.root).is_err());
    let groups = call(&f, &["people"]);
    assert_eq!(groups.as_array().unwrap().len(), 2);
    let left = groups[0]["id"].as_str().unwrap();
    let right = groups[1]["id"].as_str().unwrap();
    call(
        &f,
        &[
            "feedback",
            "name",
            "--json",
            &json!({"person":left,"label":"Display only"}).to_string(),
        ],
    );
    call(
        &f,
        &[
            "feedback",
            "merge",
            "--json",
            &json!({"keep":left,"remove":right}).to_string(),
        ],
    );
    let merged = call(&f, &["people"]);
    assert_eq!(merged.as_array().unwrap().len(), 1);
    let face = merged[0]["faces"][0]["id"].as_str().unwrap();
    call(
        &f,
        &[
            "feedback",
            "split",
            "--json",
            &json!({"face":face}).to_string(),
        ],
    );
    assert_eq!(call(&f, &["people"]).as_array().unwrap().len(), 2);
    call(&f, &["undo"]);
    assert_eq!(call(&f, &["people"]).as_array().unwrap().len(), 1);
    call(&f, &["exclude", &f.ids[0]]);
    assert_eq!(call(&f, &["visual-status"])["excluded"], 1);
    release(&f, "observe");
    assert_eq!(run.finish()["successful"], 1);
    let s = Store::open_live(&f.root).unwrap();
    let raw: String = s
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT group_concat(context) FROM visual_jobs WHERE phase='observe'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!raw.contains("Display only"));
    assert_eq!(
        s.snapshot()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM visual_jobs WHERE phase='observe' AND status='done'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    let before = fs::read(f.dir.path().join("calls.jsonl")).unwrap();
    call(&f, &["exclude", &f.ids[0], "--restore"]);
    assert_eq!(start(&f, "observe", false).finish()["successful"], 2);
    assert_eq!(before, fs::read(f.dir.path().join("calls.jsonl")).unwrap());
    assert_eq!(frozen, fs::read(f.root.join("visual-sample.json")).unwrap());
}

#[test]
fn identity_edit_during_reconciliation_keeps_history_but_never_publishes_old_links() {
    let f = fixture();
    start(&f, "observe", false).finish();
    let s = Store::open_live(&f.root).unwrap();
    let original = reconcile::input_revision(&s).unwrap();
    let observations = library_atlas::visual::records(&s).unwrap();
    let run = start(&f, "reconcile", true);
    let groups = call(&f, &["people"]);
    call(
        &f,
        &[
            "feedback",
            "name",
            "--json",
            &json!({"person":groups[0]["id"],"label":"Nickname"}).to_string(),
        ],
    );
    assert_eq!(original, reconcile::input_revision(&s).unwrap());
    call(
        &f,
        &[
            "feedback",
            "merge",
            "--json",
            &json!({"keep":groups[0]["id"],"remove":groups[1]["id"]}).to_string(),
        ],
    );
    release(&f, "reconcile");
    let result = run.finish();
    assert_eq!(result["stale"], true);
    assert_eq!(result["successful_packets"], 0);
    assert!(reconcile::records(&s).unwrap().is_empty());
    assert_eq!(observations, library_atlas::visual::records(&s).unwrap());
    assert_eq!(s.snapshot().unwrap().query_row("SELECT count(*) FROM inference_attempts a JOIN visual_jobs j ON a.job_id=j.id WHERE j.phase='reconcile' AND a.body IS NOT NULL",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(
        start(&f, "reconcile", false).finish()["successful_packets"],
        1
    );
    call(&f, &["undo"]);
    let before = fs::read(f.dir.path().join("calls.jsonl")).unwrap();
    let exhausted = start(&f, "reconcile", false).finish();
    assert_eq!(exhausted["attempts_used"], 2);
    // Explicit refresh can revalidate the identical original packet after undo.
    assert_eq!(exhausted["successful_packets"], 1);
    assert_eq!(before, fs::read(f.dir.path().join("calls.jsonl")).unwrap());
    call(&f, &["exclude", &f.ids[0]]);
    let changed = start(&f, "reconcile", false).finish();
    assert_eq!(changed["successful_packets"], 0);
    assert_eq!(changed["attempts_used"], 2);
    assert_eq!(before, fs::read(f.dir.path().join("calls.jsonl")).unwrap());
}

#[test]
fn snapshot_readers_do_not_block_edits_or_mix_revisions() {
    let f = fixture();
    let s = Store::open_live(&f.root).unwrap();
    let edit = Store::open_live(&f.root).unwrap();
    let snapshot = s.snapshot().unwrap();
    let before = profile::revision(&s).unwrap();
    evidence::exclude(&edit, &f.ids[0], true, "parallel reader").unwrap();
    assert_eq!(profile::revision(&s).unwrap(), before);
    assert!(evidence::excluded(&s).unwrap().is_empty());
    drop(snapshot);
    assert_ne!(profile::revision(&s).unwrap(), before);
    assert!(evidence::excluded(&s).unwrap().contains(&f.ids[0]));
    let invalid = f.dir.path().join("uninitialized");
    assert!(Store::open_live(&invalid).is_err());
    assert!(!invalid.exists());
}

#[test]
fn stopping_the_cli_retires_its_worker_and_resume_keeps_bounded_history() {
    let f = fixture();
    let mut run = start(&f, "observe", true);
    let worker_pid: i32 = fs::read_to_string(f.dir.path().join("observe.entered"))
        .unwrap()
        .parse()
        .unwrap();
    let engine_pid = run.0.as_ref().unwrap().id() as i32;
    assert_eq!(unsafe { libc::kill(engine_pid, libc::SIGTERM) }, 0);
    let output = run.0.take().unwrap().wait_with_output().unwrap();
    assert!(!output.status.success());
    let deadline = Instant::now() + Duration::from_secs(5);
    while unsafe { libc::kill(worker_pid, 0) } == 0 {
        assert!(
            Instant::now() < deadline,
            "worker remained alive after Stop"
        );
        thread::sleep(Duration::from_millis(10));
    }
    release(&f, "observe");
    let resumed = start(&f, "observe", false).finish();
    assert_eq!(resumed["successful"], 1); // One repair allowed for this two-image fixture.
    let s = Store::open_live(&f.root).unwrap();
    assert_eq!(
        s.snapshot()
            .unwrap()
            .query_row(
                "SELECT sum(attempts) FROM visual_jobs WHERE phase='observe'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        3
    );
    assert_eq!(s.snapshot().unwrap().query_row("SELECT count(*) FROM runtime_ledger WHERE status='interrupted_upper_bound' AND elapsed_ms=240000",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    let history = fs::read(f.dir.path().join("calls.jsonl")).unwrap();
    start(&f, "observe", false).finish();
    assert_eq!(history, fs::read(f.dir.path().join("calls.jsonl")).unwrap());
}
