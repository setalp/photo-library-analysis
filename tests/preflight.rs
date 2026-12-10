#![cfg(unix)]

#[path = "support/pipeline.rs"]
mod pipeline_fixture;

use library_atlas::{
    store::Store,
    workflow::pipeline::{self, Options},
};
use std::{fs, path::PathBuf};

fn fixture(root: &std::path::Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let (archive, native, model) = pipeline_fixture::fixture(
        root,
        ["photo.jpg".into()],
        r#"#!/usr/bin/python3
import json,struct,sys,zlib
from pathlib import Path
root=Path(__file__).parent
if '--model' in sys.argv:
 with (root/'startup-count').open('a') as count:count.write('start\n')
 if (root/'startup-exit').exists():sys.exit(1)
 if (root/'startup-error').exists():
  print(json.dumps({'error':'Metal runtime could not initialize'}),flush=True);sys.exit(1)
print(json.dumps({'ready':'atlas-guided-v3'}),flush=True)
for line in sys.stdin:
 request=json.loads(line)
 if 'measure' in request:
  result={'measurements':[{'id':row['id'],'input_tokens':100} for row in request['measure']]}
 elif 'batch' in request:
  assert len(request['batch'])==1
  row=request['batch'][0]
  assert row['id']=='startup-image-check' and row['max_tokens']==64
  image=Path(row['image']).read_bytes()
  assert image[:8]==b'\x89PNG\r\n\x1a\n'
  width,height=struct.unpack('>II',image[16:24])
  assert (width,height)==(64,64)
  length=struct.unpack('>I',image[33:37])[0]
  assert len(zlib.decompress(image[41:41+length]))==height*(1+width*3)
  with (root/'probe-count').open('a') as count:count.write('probe\n')
  body={'id':row['id'],'input_tokens':100,'output_tokens':5,'body':{'status':'ready'}}
  if (root/'probe-error').exists():body={'id':row['id'],'error':'Synthetic GPU generation failure'}
  result={'results':[body],'seconds':0.01,'peak_mlx_bytes':1234}
  if (root/'probe-envelope-error').exists():result={'error':'Synthetic incompatible model'}
 else:
  assert request['operation']=='metadata'
  result={'values':[],'warnings':[],'extraction':'fixture'}
 print(json.dumps(result),flush=True)
"#,
    );
    let inference = root.join("AtlasInference");
    fs::copy(&native, &inference).unwrap();
    (archive, native, inference, model)
}

#[test]
fn packaged_image_probe_is_saved_once_and_failure_stops_before_import() {
    let root = tempfile::tempdir().unwrap();
    let (archive, native, inference, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let options = |archives, stop_after| Options {
        archives,
        native: &native,
        inference: &inference,
        model: &model,
        percent: 100.,
        max_seconds: None,
        stop_after,
    };
    fs::write(root.path().join("probe-error"), "").unwrap();
    let error = pipeline::run(
        &mut store,
        options(std::slice::from_ref(&archive), None),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Synthetic GPU generation failure")
    );
    assert!(store.get("fresh_preflight").unwrap().is_none());
    assert!(store.get("inventory").unwrap().is_none());
    assert!(
        pipeline::saved(&store)
            .unwrap()
            .unwrap()
            .recoveries
            .is_empty()
    );
    assert_eq!(
        pipeline::status(&store).unwrap()["plan"]["state"],
        "needs_attention"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("probe-count")).unwrap(),
        "probe\n"
    );
    assert_eq!(
        store
            .snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM entries", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(fs::read_dir(&store.root).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("runtime-probe-")
    }));

    fs::remove_file(root.path().join("probe-error")).unwrap();
    pipeline_fixture::run_confirming_fixture_review(
        &mut store,
        options(&[], Some("import")),
        &assets,
        |_| {},
    )
    .unwrap();
    let preflight: serde_json::Value =
        serde_json::from_str(&store.get("fresh_preflight").unwrap().unwrap()).unwrap();
    assert_eq!(preflight["image_runtime_check"]["state"], "passed");
    assert_eq!(preflight["image_runtime_check"]["peak_mlx_bytes"], 1234);
    pipeline::run(
        &mut store,
        options(&[], Some("candidates")),
        false,
        None,
        |_| {},
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("probe-count")).unwrap(),
        "probe\nprobe\n"
    );
}

#[test]
fn model_startup_failure_is_terminal_before_import_even_for_unattended_runs() {
    for (mode, expected) in [
        ("startup-error", "Metal runtime could not initialize"),
        ("startup-exit", "Worker exited before responding"),
        ("probe-envelope-error", "Synthetic incompatible model"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (archive, native, inference, model) = fixture(root.path());
        let assets = pipeline_fixture::analysis_assets(root.path());
        fs::write(root.path().join(mode), "").unwrap();
        let mut store = Store::open(&root.path().join("run")).unwrap();
        let error = pipeline::run(
            &mut store,
            Options {
                archives: &[archive],
                native: &native,
                inference: &inference,
                model: &model,
                percent: 100.,
                max_seconds: None,
                stop_after: None,
            },
            false,
            Some(&assets),
            |_| {},
        )
        .unwrap_err();
        assert!(error.to_string().contains(expected), "{error:#}");
        assert!(store.get("inventory").unwrap().is_none());
        assert!(store.get("fresh_preflight").unwrap().is_none());
        assert!(
            pipeline::saved(&store)
                .unwrap()
                .unwrap()
                .recoveries
                .is_empty()
        );
        assert_eq!(
            fs::read_to_string(root.path().join("startup-count")).unwrap(),
            "start\n"
        );
    }
}
