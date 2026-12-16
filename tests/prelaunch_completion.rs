#![cfg(unix)]
#[path = "support/pipeline.rs"]
mod pipeline_fixture;
mod support;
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
        (0..1000).map(|i| {
            format!(
                "{}-{i}.jpg",
                if i % 2 == 0 { "Screenshot" } else { "photo" }
            )
        }),
        r#"#!/usr/bin/python3
import sys,json,os
from pathlib import Path
from datetime import datetime,timedelta
SCENARIO=Path(__file__).with_suffix('.scenario').exists()
def index(r):return int(Path(r.get('path',r.get('image'))).read_text().split()[-1])
def observation(r):
 i=index(r) if SCENARIO else 0
 kind=['office_workspace','classroom','residential_interior','outdoors'][i%4] if SCENARIO else 'outdoors'
 detail={'office_workspace':'Desks and computers in an office workspace','classroom':'A classroom with desks and a teaching board','residential_interior':'A living room with a sofa and household furniture','outdoors':'A tree outdoors'}[kind]
 return {'medium':'photograph','layout':'single_scene','visible':[{'subject':'scene','detail':detail,'face_id':None}],'documentary':[],'uncertainties':[],'scene_context':{'settings':[{'kind':kind,'support':'clear','visible_refs':[0],'ocr_refs':[]}]}}
log=Path(__file__).with_suffix('.requests')
print(json.dumps({'ready':'atlas-guided-v3'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 with log.open('a') as f:f.write(json.dumps(r)+'\n')
 if 'operation' in r:
  body={'values':[],'warnings':[],'extraction':'fixture'} if r['operation']=='metadata' else {'faces':[],'ocr':[{'box':[0.1,0.1,0.7,0.1],'text':'Qualification awarded: Bachelor of Science. Student name: Jamie Example','confidence':1.0}]}
  if SCENARIO:
   i=index(r)
   if r['operation']=='metadata':
    group=i%4 if i<960 else 4
    day=(datetime(2020,1,1)+timedelta(days=(i//4)%90)).strftime('%Y-%m-%dT12:00:00')
    body={'values':[{'source':'fixture','field':'capture_local','value':day},{'source':'fixture','field':'gps','value':[19.+group,73.]},{'source':'fixture','field':'camera_model','value':'Fictional camera'}],'warnings':[],'extraction':'fixture'}
   elif r.get('faces'):
    body={'faces':[{'box':[0.1+j*0.3,0.1,0.2,0.3],'detection_confidence':1.0,'embedding':[float(k==j) for k in range(128)],'thumbnail':''} for j in range(2)]}
   else:body={'ocr':[]}
  if r.get('faces') and Path(__file__).with_suffix('.facefail').exists(): body={'error':'Controlled native face failure'}
  if r.get('faces') and Path(__file__).with_suffix('.facefail-some').exists():
   body={'error':'Controlled native face failure'} if index(r)%4==1 else {'faces':[{'box':[0.4,0.1,0.2,0.3],'detection_confidence':1.0,'embedding':[1.0]+[0.0]*127,'thumbnail':''}],'ocr':[]}
  if r.get('faces') and Path(__file__).with_suffix('.facefail-faceless').exists():
   body={'error':'Controlled native face failure'} if index(r)%4==1 else {'faces':[],'ocr':[]}
 elif 'measure' in r:body={'measurements':[{'id':q['id'],'input_tokens':100} for q in r['measure']]}
 elif 'batch' in r:
  if log.with_suffix('.fail').exists():
   print(json.dumps({'results':[{'id':q['id'],'error':'Permanent fictional failure'} for q in r['batch']]}),flush=True);continue
  if log.with_suffix('.die').exists():
   log.with_suffix('.die').unlink();os._exit(1)
  body={'results':[{'id':q['id'],'body':dict(observation(q),person_observations=[],**({'animal_observations':[]} if 'animal_observations' in json.loads(q['schema'])['properties'] else {}))} for q in r['batch']]}
 else:
  schema=json.loads(r['schema'])
  if 'facts' in schema.get('properties',{}): out={'facts':[]}
  elif 'mentions' in schema.get('properties',{}):
   out={'mentions':[],'statements':[],'dates':[],'normalizations':[]}
  elif set(schema['properties'])=={'basis'}:
   evidence=json.loads(r['prompt'].rsplit('\n',1)[1])['evidence'][0]
   out={'basis':[evidence['id']]}
  else:
   allowed=schema['properties']['findings']['items']['properties']['source_ids']['items']['enum']
   description=schema['properties']['findings']['items']['properties']['description'].get('enum',['A tree is visible in the supplied source.'])[0]
   out={'findings':[{'description':description,'status':'source_description','source_ids':allowed[:1],'conflicting_source_ids':[],'alternatives':[]}],'limitations':['Fictional integration fixture.']}
  body={'id':r['id'],'body':out,'output_tokens':20}
 print(json.dumps(body),flush=True)
"#,
    )
}

#[test]
fn selected_native_failures_cannot_pass_completion_and_exclusions_are_explicit() {
    for excluded in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (archive, worker, model) = fixture(root.path());
        let assets = pipeline_fixture::analysis_assets(root.path());
        let mut store = Store::open(&root.path().join("run")).unwrap();
        let opts = |stop| Options {
            archives: std::slice::from_ref(&archive),
            native: &worker,
            inference: &worker,
            model: &model,
            percent: 1.,
            max_seconds: Some(900),
            stop_after: stop,
        };
        run_confirming_fixture_review(&mut store, opts(Some("freeze")), &assets, |_| {}).unwrap();
        let pool = library_atlas::scouting::plan(&store).unwrap();
        let sample = library_atlas::profile::freeze(&store).unwrap();
        let late: Vec<_> = sample
            .selected
            .iter()
            .filter(|row| !pool.faces.contains(&row.asset))
            .collect();
        assert!(
            !late.is_empty(),
            "fixture must select sources requiring native preparation"
        );
        if excluded {
            for row in late {
                support::exclude(&store, &row.asset, true);
            }
        }
        fs::write(worker.with_extension("facefail"), "controlled failure").unwrap();
        let outcome =
            run_confirming_fixture_review(&mut store, opts(None), &assets, |_| {}).unwrap();
        assert_eq!(
            outcome["plan"]["state"],
            if excluded {
                "complete"
            } else {
                "complete_with_errors"
            }
        );
        let audit = &outcome["plan"]["outcomes"]["completion_audit"];
        assert_eq!(audit["complete"], excluded);
        let cases = &audit["native"]["stages"]["faces"];
        if excluded {
            assert_eq!(cases["failed"], 0);
        } else {
            assert!(cases["failed"].as_u64().unwrap() > 0);
        }
        let saved = pipeline::saved(&store).unwrap().unwrap();
        let again = run_confirming_fixture_review(&mut store, opts(None), &assets, |_| {}).unwrap();
        assert_eq!(again["plan"]["outcomes"], outcome["plan"]["outcomes"]);
        fs::write(
            store
                .root
                .join(saved.outcomes["export"]["reader_file"].as_str().unwrap()),
            "fixture altered on disk",
        )
        .unwrap();
        assert_eq!(
            library_atlas::workflow::coverage::final_audit(&store, &saved.outcomes).unwrap()["checks"]
                ["reader_hash"],
            false
        );
    }
}

#[test]
fn excluding_failed_initial_sources_settles_active_coverage_without_retrying_them() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    // Some face scans fail, so the review still finds someone to mark as
    // "This is me": a scan that failed everywhere cannot continue without one.
    fs::write(worker.with_extension("facefail-some"), "controlled failure").unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let opts = |stop| Options {
        archives: std::slice::from_ref(&archive),
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 1.,
        max_seconds: None,
        stop_after: stop,
    };
    let frozen =
        run_confirming_fixture_review(&mut store, opts(Some("freeze")), &assets, |_| {}).unwrap();
    assert!(
        frozen["plan"]["outcomes"]["scout_final"]["failed"]
            .as_u64()
            .unwrap()
            > 0
    );
    for source in library_atlas::scouting::plan(&store).unwrap().faces {
        support::exclude(&store, &source, true);
    }
    fs::remove_file(worker.with_extension("facefail-some")).unwrap();
    let done = run_confirming_fixture_review(&mut store, opts(None), &assets, |_| {}).unwrap();
    assert_eq!(done["plan"]["state"], "complete", "{done}");
    assert_eq!(
        done["plan"]["outcomes"]["completion_audit"]["complete"],
        true
    );
}

#[test]
fn a_faceless_library_with_unreadable_photos_continues_without_an_owner() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    let assets = pipeline_fixture::analysis_assets(root.path());
    // No photo shows a face and some photos cannot be scanned at all.
    fs::write(
        worker.with_extension("facefail-faceless"),
        "controlled failure",
    )
    .unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let opts = |archives| Options {
        archives,
        native: &worker,
        inference: &worker,
        model: &model,
        percent: 1.,
        max_seconds: None,
        stop_after: None,
    };
    let waiting = pipeline::run(
        &mut store,
        opts(std::slice::from_ref(&archive)),
        false,
        Some(&assets),
        |_| {},
    )
    .unwrap();
    assert_eq!(
        waiting["plan"]["state"], "awaiting_face_review",
        "{waiting}"
    );
    assert!(
        waiting["plan"]["outcomes"]["scout_final"]["failed"]
            .as_u64()
            .unwrap()
            > 0,
        "{waiting}"
    );
    assert!(library_atlas::scouting::people(&store).unwrap().is_empty());
    assert_eq!(waiting["no_faces_found"], true, "{waiting}");
    let finished = pipeline::run(&mut store, opts(&[]), true, Some(&assets), |_| {}).unwrap();
    assert_ne!(
        finished["plan"]["state"], "awaiting_face_review",
        "{finished}"
    );
    assert_eq!(
        finished["plan"]["outcomes"]["face_review"]["outcome"], "user_confirmed",
        "{finished}"
    );
}
