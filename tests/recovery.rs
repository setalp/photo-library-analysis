#![cfg(unix)]
mod support;
use support::FixtureStore;

use library_atlas::{
    inventory, model::digest, profile, sampling, scouting, store::Store, worker::Worker,
};
use std::{fs, io::Write, os::unix::fs::PermissionsExt, path::Path};

fn fixture(root: &Path) -> (Store, Worker, String) {
    let archive = root.join("input.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    zip.start_file("image.jpg", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"constructed media bytes").unwrap();
    zip.finish().unwrap();
    let mut store = Store::open(&root.join("run")).unwrap();
    let inventory = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    let plan = sampling::candidates(&inventory, 100.0, "recovery", 2, 2).unwrap();
    let body = serde_json::to_string(&plan).unwrap();
    let id = digest(body.as_bytes());
    store
        .seed(
            "INSERT INTO samples VALUES(?,?,?)",
            rusqlite::params![id, inventory.snapshot, body],
        )
        .unwrap();
    store.set("candidates", &id).unwrap();
    let fake = root.join("fake-worker.py");
    fs::write(&fake,"#!/usr/bin/python3\nimport sys,json\nprint(json.dumps({'ready':'recovery-test'}),flush=True)\nfor line in sys.stdin:\n print(json.dumps({'faces':[],'ocr':[]}),flush=True)\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    let worker = Worker::start(&fake, &[]).unwrap();
    (store, worker, plan.faces[0].clone())
}

#[test]
fn interruption_on_last_attempt_is_terminal_and_does_not_strand_freeze() {
    let root = tempfile::tempdir().unwrap();
    let (store, mut worker, asset) = fixture(root.path());
    let request = digest(format!("{asset}/faces/{}", worker.version).as_bytes());
    store.seed("INSERT INTO observations(request_id,asset,stage,version,status,attempts) VALUES(?,?,'faces',?,'running',2)",rusqlite::params![request,asset,worker.version]).unwrap();
    let result = scouting::run(&store, &mut worker, |_| {}).unwrap();
    assert_eq!(result["failed"], 1);
    let status: String = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT status FROM observations WHERE request_id=?",
            [request],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "failed");
    assert_eq!(profile::freeze(&store).unwrap().selected.len(), 1);
}

#[test]
fn unavailable_archive_consumes_bounded_attempts_without_losing_selection() {
    let root = tempfile::tempdir().unwrap();
    let (store, mut worker, asset) = fixture(root.path());
    fs::remove_file(root.path().join("input.zip")).unwrap();
    for _ in 0..2 {
        let result = scouting::run(&store, &mut worker, |_| {}).unwrap();
        assert_eq!(result["failed"], 2);
    }
    let selected = profile::freeze(&store).unwrap();
    assert_eq!(selected.selected[0].asset, asset);
    scouting::run(&store, &mut worker, |_| {}).unwrap();
    let attempts: i64 = store
        .snapshot()
        .unwrap()
        .query_row("SELECT sum(attempts) FROM observations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(attempts, 4);
}

#[test]
fn native_transport_failure_does_not_consume_untouched_discovery_attempts() {
    let root = tempfile::tempdir().unwrap();
    let (store, worker, _) = fixture(root.path());
    drop(worker);
    let fake = root.path().join("fake-worker.py");
    let good = fs::read_to_string(&fake).unwrap();
    fs::write(&fake,"#!/usr/bin/python3\nimport sys,json\nprint(json.dumps({'ready':'recovery-test'}),flush=True)\nsys.stdin.readline()\nsys.exit(0)\n").unwrap();
    let mut crashed = Worker::start(&fake, &[]).unwrap();
    assert!(scouting::run(&store, &mut crashed, |_| {}).is_err());
    let (count, attempts): (i64, i64) = store
        .snapshot()
        .unwrap()
        .query_row("SELECT count(*),sum(attempts) FROM observations", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((count, attempts), (1, 1));
    assert!(scouting::run(&store, &mut crashed, |_| {}).is_err());
    fs::write(&fake, good).unwrap();
    let mut restarted = Worker::start(&fake, &[]).unwrap();
    let result = scouting::run(&store, &mut restarted, |_| {}).unwrap();
    assert_eq!(result["completed"], 2);
    assert_eq!(result["failed"], 0);
    assert_eq!(profile::freeze(&store).unwrap().selected.len(), 1);
}
