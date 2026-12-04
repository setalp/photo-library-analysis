#![cfg(unix)]
use library_atlas::worker::Worker;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn startup_failure_preserves_the_workers_actionable_message() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("worker.py");
    fs::write(&path, "#!/usr/bin/python3\nimport json\nprint(json.dumps({'error':'Library Atlas requires at least 16 GB of unified memory.'}),flush=True)\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let error = Worker::start(&path, &[]).err().unwrap();
    assert!(error.to_string().contains("requires at least 16 GB"));
}

#[test]
fn protocol_failures_retire_the_worker_but_structured_errors_remain_inspectable() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("worker.py");
    fs::write(&path,r#"#!/usr/bin/python3
import json,sys
print(json.dumps({'ready':'fake'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if r['id']=='malformed':print('not JSON',flush=True)
 elif r['id']=='error':print(json.dumps({'id':'error','error':'Output token budget exhausted','output_tokens':900}),flush=True)
 else:print(json.dumps({'id':r['id'],'ok':True}),flush=True)
"#).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut worker = Worker::start(&path, &[]).unwrap();
    let error = worker.request_raw(&json!({"id":"error"}), 2).unwrap();
    assert_eq!(error["output_tokens"], 900);
    assert!(worker.is_alive().unwrap());
    assert_eq!(
        worker.request(&json!({"id":"good"}), 2).unwrap()["ok"],
        true
    );
    assert!(worker.request(&json!({"id":"malformed"}), 2).is_err());
    assert!(!worker.is_alive().unwrap());
}

#[test]
fn ocr_reader_failure_retries_the_same_request_in_a_fresh_process() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("worker.py");
    fs::write(
        &path,
        r#"#!/usr/bin/python3
import json, sys
from pathlib import Path

started = Path(__file__).with_suffix('.started')
first_process = not started.exists()
started.touch()
print(json.dumps({'ready': 'fake'}), flush=True)
for line in sys.stdin:
    request = json.loads(line)
    if first_process or request.get('broken'):
        response = {'error': 'Cannot read text', 'error_domain': 'TextRecognition.CRImageReaderError'}
    else:
        response = {'id': request['id'], 'ocr': []}
    print(json.dumps(response), flush=True)
"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut worker = Worker::start(&path, &[]).unwrap();
    let face = json!({"operation": "scout", "faces": true});
    assert!(worker.request(&face, 5).is_err());
    assert!(worker.is_alive().unwrap());

    let scout = json!({"id": "source", "operation": "scout", "ocr": true});
    let recovered = worker.request(&scout, 5).unwrap();
    assert_eq!(recovered["id"], "source");
    assert_eq!(recovered["ocr_worker_restarted"], true);
    assert!(
        worker
            .request(&scout, 5)
            .unwrap()
            .get("ocr_worker_restarted")
            .is_none()
    );

    let verify = json!({"operation": "verify-ocr", "broken": true});
    let err = worker.request(&verify, 5).unwrap_err();
    assert!(err.is::<library_atlas::worker::OcrUnavailable>());
    assert!(!worker.is_alive().unwrap());
}

#[test]
fn bundled_ocr_continues_after_vision_crashes_and_periodically_retries_vision() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("worker.py");
    fs::write(
        &path,
        r#"#!/usr/bin/python3
import json, sys
from pathlib import Path
crashed = Path(__file__).with_suffix('.started')
print(json.dumps({'ready':'atlas-native-v3','ocr_fallback':'tesseract'}),flush=True)
for line in sys.stdin:
    req=json.loads(line)
    if req.get('ocr_backend')=='tesseract':
        body={'ocr':[],'ocr_method':'tesseract-5.5.1-hin-eng'}
    elif req.get('operation')=='scout' and req.get('ocr') is True:
        if not crashed.exists():
            crashed.touch()
            sys.exit(1)
        body={'ocr':[],'ocr_method':'apple-vision-accurate'}
    else:
        body={'faces':[]}
    print(json.dumps(body),flush=True)
"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut worker = Worker::start(&path, &[]).unwrap();
    let scout = json!({"operation":"scout","faces":false,"ocr":true});
    let recovered = worker.request(&scout, 5).unwrap();
    assert_eq!(recovered["ocr_method"], "tesseract-5.5.1-hin-eng");
    assert_eq!(
        recovered["ocr_fallback_reason"],
        "apple_vision_timeout_or_exit"
    );
    assert!(
        worker
            .request(&json!({"operation":"scout","faces":true}), 5)
            .unwrap()["faces"]
            .is_array()
    );
    for _ in 0..16 {
        assert_eq!(
            worker.request(&scout, 5).unwrap()["ocr_fallback_reason"],
            "apple_vision_recent_outage"
        );
    }
    assert_eq!(
        worker.request(&scout, 5).unwrap()["ocr_method"],
        "apple-vision-accurate"
    );
}

#[test]
fn request_deadline_includes_backpressured_stdin_and_reaps_the_child() {
    use std::time::{Duration, Instant};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("blocked.py");
    fs::write(
        &path,
        r#"#!/usr/bin/python3
import json, os, time
from pathlib import Path
Path(__file__).with_suffix('.pid').write_text(str(os.getpid()))
print(json.dumps({'ready':'blocked-input'}), flush=True)
time.sleep(4)
"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut worker = Worker::start(&path, &[]).unwrap();
    let pid: i32 = fs::read_to_string(path.with_extension("pid"))
        .unwrap()
        .parse()
        .unwrap();
    let start = Instant::now();
    let error = worker
        .request_raw(&json!({"payload":"x".repeat(1024*1024)}), 1)
        .unwrap_err();
    assert!(error.is::<library_atlas::worker::TransportFailure>());
    assert!(
        start.elapsed() < Duration::from_millis(2500),
        "stdin write escaped the request deadline"
    );
    assert!(!worker.is_alive().unwrap());
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "retired child still exists"
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[test]
fn writing_and_reading_share_one_request_deadline() {
    use std::time::{Duration, Instant};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("slow.py");
    fs::write(
        &path,
        r#"#!/usr/bin/python3
import json, sys, time
print(json.dumps({'ready':'slow-input-and-output'}), flush=True)
time.sleep(0.7)
request=json.loads(sys.stdin.readline())
time.sleep(0.7)
print(json.dumps({'id':request['id'],'ok':True}), flush=True)
"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut worker = Worker::start(&path, &[]).unwrap();
    let start = Instant::now();
    let error = worker
        .request_raw(
            &json!({"id":"shared-deadline", "payload":"x".repeat(1024*1024)}),
            1,
        )
        .unwrap_err();
    assert!(error.is::<library_atlas::worker::TransportFailure>());
    assert!(start.elapsed() < Duration::from_millis(2500));
    assert!(!worker.is_alive().unwrap());
}
