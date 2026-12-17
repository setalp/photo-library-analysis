use library_atlas::{
    model::{Asset, FORMAT, Inventory, Metadata, digest},
    prediction::{
        jobs,
        policy::{self, EffortPolicy},
        runtime,
    },
    store::Store,
};
use serde_json::json;
use std::{collections::BTreeSet, fs, os::unix::fs::PermissionsExt};

fn fixture(
    captions: usize,
    eligible: BTreeSet<String>,
) -> (
    tempfile::TempDir,
    Store,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("work")).unwrap();
    let worker = directory.path().join("worker.py");
    let code = r#"#!/usr/bin/python3
import json,sys
print(json.dumps({'ready':'fictional-runtime'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'measure' in r:
  print(json.dumps({'measurements':[{'id':x['id'],'input_tokens':100} for x in r['measure']]}),flush=True)
 else:
  with open(__file__+'.calls','a') as log: log.write(r['id']+'\n')
  print(json.dumps({'id':r['id'],'output_tokens':10,'body':{'mentions':[],'statements':[],'dates':[],'normalizations':[]}}),flush=True)
"#;
    fs::write(&worker, code).unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o755)).unwrap();
    let model = directory.path().join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), b"{}").unwrap();
    let model_pin = digest(
        &serde_json::to_vec(&library_atlas::visual::fingerprint_model(&model).unwrap()).unwrap(),
    );
    let assets = (0..captions)
        .map(|n| {
            let mut metadata = Metadata::default();
            metadata.add(
                "authored-fixture",
                "caption",
                format!("Fictional source caption {n}."),
            );
            Asset {
                id: format!("A{}", digest(format!("source{n}").as_bytes())),
                kind: "still".into(),
                copies: vec![],
                metadata,
                capture_day: None,
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "camera".into(),
            }
        })
        .collect();
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "fictional".into(),
        complete: true,
        coverage: Default::default(),
        assets,
        issues: vec![],
    };
    store.write(|tx| {
        tx.execute("INSERT INTO snapshots(id,body) VALUES(?,?)",rusqlite::params![inventory.snapshot,serde_json::to_string(&inventory)?])?;
        tx.set("inventory",&inventory.snapshot)?;
        tx.set("scout_version", "fictional-runtime")?;
        for asset in &inventory.assets {
            let faces = json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.0,0.0],"thumbnail":""}]});
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces','fictional-runtime','done',?,1)",rusqlite::params![format!("faces-{}",asset.id),asset.id,faces.to_string()])?;
        }
        Ok(())
    }).unwrap();
    // All captions are owner-relevant inputs. Mark the fictional person
    // before installing the fresh pipeline's identity-review gate.
    library_atlas::scouting::freeze_identity_base(&store).unwrap();
    let people = library_atlas::scouting::people(&store).unwrap();
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].faces.len(), captions);
    library_atlas::scouting::feedback(&store, "owner", json!({"person":people[0].id})).unwrap();
    store.write(|tx| {
        tx.set("fresh_pipeline",&json!({"version":policy::PIPELINE,"model_digest":model_pin,"inference_digest":digest(code.as_bytes())}).to_string())?;
        jobs::freeze(tx,EffortPolicy::freeze(40,eligible)).map(|_|())
    }).unwrap();
    (directory, store, worker, model)
}

#[test]
fn resumed_enrichment_preserves_unprocessed_followup_slots_then_releases_them() {
    use library_atlas::prediction::enrichment;
    // This source sorts last among the old captions. A newly read label
    // should promote it ahead of the remaining captions after the restart.
    let followup = (0..5)
        .map(|n| format!("A{}", digest(format!("source{n}").as_bytes())))
        .max()
        .unwrap();
    let sources = BTreeSet::from([followup.clone()]);
    let (directory, store, worker, model) = fixture(5, sources.clone());
    let pass = |store: &Store| enrichment::run(store, &worker, &model, |_| {}).unwrap();
    let first = pass(&store);
    assert_eq!((first.completed, first.outside_allowance), (2, 3));
    jobs::checkpoint(&store, "initial-publication", "basis", true, None).unwrap();
    // A stop can occur either side of selecting the follow-up photo.
    assert_eq!(pass(&store).completed, 0);
    jobs::authorize_tranche(
        &store,
        jobs::Tranche {
            id: "pending".into(),
            sources: sources.clone(),
            broad_sources: sources,
            broad_exhausted: true,
        },
    )
    .unwrap();
    drop(store);
    let store = Store::open(&directory.path().join("work")).unwrap();
    jobs::recover(&store).unwrap();
    let resumed = pass(&store);
    assert_eq!(
        (resumed.reused, resumed.completed, resumed.outside_allowance),
        (2, 0, 3)
    );
    let budget = jobs::ledger(&store).unwrap().unwrap();
    assert!(budget.active_tranche.is_some());
    assert!(budget.visual_sources.is_empty());
    assert_eq!(budget.enrichment_jobs.len(), 2);
    // The follow-up contributed new text. The final pass can spend the rest.
    store.write(|tx| {
        let ocr = json!({"ocr":[{"text":"Name: Riley Park","confidence":1.0,"box":[0.1,0.1,0.3,0.1]}]});
        tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES('followup',?,'ocr','fictional-runtime','done',?,1)", rusqlite::params![followup,ocr.to_string()])?;
        Ok(())
    }).unwrap();
    jobs::checkpoint(&store, "pending", "basis", true, Some(false)).unwrap();
    runtime::run(
        &store,
        &directory.path().join("absent-native"),
        &worker,
        &model,
        |_| {},
    )
    .unwrap();
    let plan = runtime::saved(&store).unwrap().unwrap();
    assert_eq!(plan.passes[0]["enrichment"]["completed"], 0);
    assert_eq!(plan.passes.last().unwrap()["enrichment"]["completed"], 2);
    let final_jobs = jobs::ledger(&store).unwrap().unwrap().enrichment_jobs;
    assert_eq!(final_jobs.len(), 4);
    assert!(final_jobs.difference(&budget.enrichment_jobs).any(|id| {
        jobs::load(&store, id)
            .unwrap()
            .unwrap()
            .input
            .source_id
            .as_ref()
            == Some(&followup)
    }));
}

#[test]
fn final_pass_uses_remaining_enrichment_and_reuses_successes() {
    let (directory, store, worker, model) = fixture(3, BTreeSet::new());
    runtime::run(
        &store,
        &directory.path().join("absent-native"),
        &worker,
        &model,
        |_| {},
    )
    .unwrap();
    let plan = runtime::saved(&store).unwrap().unwrap();
    assert_eq!(plan.passes.len(), 2);
    assert_eq!(plan.passes[0]["enrichment"]["completed"], 2);
    assert_eq!(plan.passes[0]["enrichment"]["outside_allowance"], 1);
    assert_eq!(plan.passes[0]["enrichment"]["deferred"], 0);
    assert_eq!(plan.passes[1]["enrichment"]["completed"], 1);
    assert_eq!(plan.passes[1]["enrichment"]["outside_allowance"], 0);
    assert_eq!(plan.passes[1]["enrichment"]["reused"], 2);
    let before = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(before.policy.additional_sources, 0);
    assert_eq!(before.enrichment_jobs.len(), 3);
    assert!(before.initial_complete);
    assert_eq!(
        fs::read_to_string(worker.with_extension("py.calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
    let mut events = vec![];
    runtime::run(
        &store,
        &directory.path().join("absent-native"),
        &worker,
        &model,
        |p| events.push(p),
    )
    .unwrap();
    assert!(events.iter().any(|p| p.stage == "dossier_enrichment"
        && (p.completed, p.total, p.reused, p.failed) == (3, 3, 3, 0)));
    assert_eq!(
        before.text_charged_ms,
        jobs::ledger(&store).unwrap().unwrap().text_charged_ms
    );
    assert_eq!(
        fs::read_to_string(worker.with_extension("py.calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}
