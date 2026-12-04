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
 elif 'measure' in r:body={'measurements':[{'id':q['id'],'input_tokens':100} for q in r['measure']]}
 elif 'batch' in r:
  if log.with_suffix('.fail').exists():
   print(json.dumps({'results':[{'id':q['id'],'error':'Permanent fictional failure'} for q in r['batch']]}),flush=True);continue
  if log.with_suffix('.die').exists():
   log.with_suffix('.die').unlink();os._exit(1)
  body={'results':[{'id':q['id'],'body':dict(observation(q),person_observations=[])} for q in r['batch']]}
 else:
  schema=json.loads(r['schema'])
  if 'facts' in schema.get('properties',{}): out={'facts':[]}
  elif set(schema['properties'])=={'basis'}:
   evidence=json.loads(r['prompt'].rsplit('\n',1)[1])['evidence'][0]
   out={'basis':[evidence['id']]}
  else:
   allowed=schema['properties']['findings']['items']['properties']['source_ids']['items']['enum']
   description=schema['properties']['findings']['items']['properties']['description'].get('enum',['A tree is visible in the supplied source.'])[0]
   out={'findings':[{'description':description,'status':'source_description','source_ids':allowed[:1],'conflicting_source_ids':[],'alternatives':[]}],'limitations':['Fictional integration fixture.']}
  body={'id':r['id'],'body':out}
 print(json.dumps(body),flush=True)
"#,
    )
}

#[test]
fn selected_native_failures_cannot_pass_completion_and_exclusions_are_explicit() {
    for excluded in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (archive, worker, model) = fixture(root.path());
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
        run_confirming_fixture_review(&mut store, opts(Some("freeze")), |_| {}).unwrap();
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
                library_atlas::evidence::exclude(&store, &row.asset, true, "Excluded fixture")
                    .unwrap();
            }
        }
        fs::write(worker.with_extension("facefail"), "controlled failure").unwrap();
        let outcome = run_confirming_fixture_review(&mut store, opts(None), |_| {}).unwrap();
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
        let again = run_confirming_fixture_review(&mut store, opts(None), |_| {}).unwrap();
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
fn eta_charges_retries_and_uses_the_focused_packet_limit() {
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
    store.seed("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-observation',0,1000,'complete','timing fixture'),('visual-observation',0,1000,'complete','timing fixture')",[]).unwrap();
    let before = pipeline::status(&store).unwrap()["remaining_estimate_seconds"]
        .as_f64()
        .unwrap();
    store.seed("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-observation',0,8000,'failed','timing retry fixture')",[]).unwrap();
    let after = pipeline::status(&store).unwrap()["remaining_estimate_seconds"]
        .as_f64()
        .unwrap();
    assert!(after > before + 30.);
    assert_eq!(
        library_atlas::reconcile::forecast_packets(&store, 10).unwrap(),
        4
    );
    assert_eq!(
        library_atlas::reconcile::forecast_packets(&store, 330).unwrap(),
        14
    );
}

#[test]
fn sparse_workflow_adds_location_context_without_unnamed_relationships() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    fs::write(
        worker.with_extension("scenario"),
        "diverse dated metadata and unnamed faces",
    )
    .unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let result = run_confirming_fixture_review(
        &mut store,
        Options {
            archives: &[archive],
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
    assert_eq!(result["plan"]["state"], "complete", "{result}");
    let context = &result["plan"]["outcomes"]["context"];
    assert!(context["native_total"].as_u64().unwrap() > 0);
    assert!(context["image_done"].as_u64().unwrap() > 0);
    assert_eq!(context["image_done"].as_u64().unwrap(), 1);
    let profile = library_atlas::connected::build(&store).unwrap();
    assert_eq!(profile.coverage["named_people"], 0);
    assert!(profile.claims.iter().any(|c| c.predicate == "venue_period"));
    assert!(!profile.claims.iter().any(|c| c.domain == "relationships"));
    assert_eq!(
        result["plan"]["outcomes"]["completion_audit"]["complete"],
        true
    );
}

#[test]
fn excluding_failed_initial_sources_settles_active_coverage_without_retrying_them() {
    let root = tempfile::tempdir().unwrap();
    let (archive, worker, model) = fixture(root.path());
    fs::write(worker.with_extension("facefail"), "controlled failure").unwrap();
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
    let frozen = run_confirming_fixture_review(&mut store, opts(Some("freeze")), |_| {}).unwrap();
    assert!(
        frozen["plan"]["outcomes"]["scout_final"]["failed"]
            .as_u64()
            .unwrap()
            > 0
    );
    for source in library_atlas::scouting::plan(&store).unwrap().faces {
        library_atlas::evidence::exclude(&store, &source, true, "Excluded failed fixture").unwrap();
    }
    fs::remove_file(worker.with_extension("facefail")).unwrap();
    let done = run_confirming_fixture_review(&mut store, opts(None), |_| {}).unwrap();
    assert_eq!(done["plan"]["state"], "complete", "{done}");
    assert_eq!(
        done["plan"]["outcomes"]["completion_audit"]["complete"],
        true
    );
}
