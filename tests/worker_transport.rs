#![cfg(unix)]
mod support;
use support::FixtureStore;

use library_atlas::{
    inventory, model::digest, profile, sampling, scouting, store::Store, visual, worker::Worker,
};
use std::{fs, io::Write, os::unix::fs::PermissionsExt, path::Path};
fn script(path: &Path, source: &str) {
    fs::write(path, source).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
#[test]
fn a_crashed_model_is_replaced_in_place_and_the_retry_allowance_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("input.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for i in 0..5 {
        zip.start_file(
            format!("source-{i}.jpg"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(format!("fictional-{i}").as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let inv = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    let plan = sampling::candidates(&inv, 100.0, "transport", 2, 2).unwrap();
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
    script(
        &native,
        "#!/usr/bin/python3\nimport sys,json\nprint(json.dumps({'ready':'native-test'}),flush=True)\nfor line in sys.stdin: print(json.dumps({'faces':[],'ocr':[]}),flush=True)\n",
    );
    scouting::run(&store, &mut Worker::start(&native, &[]).unwrap(), |_| {}).unwrap();
    profile::freeze(&store).unwrap();
    let inference = root.path().join("inference.py");
    script(
        &inference,
        r#"#!/usr/bin/python3
import sys,json
from pathlib import Path
flag=Path(__file__).with_suffix('.crashed')
print(json.dumps({'ready':'atlas-guided-v3'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'measure' in r:
  print(json.dumps({'measurements':[{'id':x['id'],'input_tokens':100} for x in r['measure']]}),flush=True);continue
 if not flag.exists():flag.write_text('one injected crash');sys.exit(0)
 body={'medium':'photograph','layout':'single_scene','visible':[],'documentary':[],'uncertainties':['Fictional test image.'],'scene_context':{'settings':[]},'person_observations':[]}
 print(json.dumps({'results':[{'id':x['id'],'body':body} for x in r['batch']]}),flush=True)
"#,
    );
    let model = root.path().join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), "{}").unwrap();
    fs::write(model.join("weights.safetensors"), "fictional").unwrap();
    let first = visual::enrich(&store, &native, &inference, &model, 600, true, |_| {}).unwrap();
    // The crashed batch of four fails; the worker is replaced in place, the
    // fifth photo succeeds and the one allowed repair retries a failed photo.
    assert_eq!(first["successful"], 2);
    let (attempts, queued): (i64, i64) = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT sum(attempts),sum(status='queued') FROM visual_jobs WHERE phase='observe'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((attempts, queued), (6, 0));
    let typed_failures: i64 = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM state WHERE key LIKE 'inference-failure-kind:%' AND value=?",
            ["\"transport\""],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        typed_failures, 4,
        "batch transport failures lost their category"
    );
    let resumed = visual::enrich(&store, &native, &inference, &model, 600, true, |_| {}).unwrap();
    // The repair allowance was spent; resuming does not refresh it.
    assert_eq!(resumed["successful"], 2);
    let attempts: i64 = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT sum(attempts) FROM visual_jobs WHERE phase='observe'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(attempts, 6);
    let durable: i64 = store
        .snapshot()
        .unwrap()
        .query_row("SELECT count(*) FROM inference_attempts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(durable, 6);
}
