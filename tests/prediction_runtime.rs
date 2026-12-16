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

#[test]
fn no_visual_followup_keeps_second_enrichment_half_and_reuses_successes() {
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
    let assets = (0..3)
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
    // All three captions are owner-relevant inputs. Mark the fictional person
    // before installing the fresh pipeline's identity-review gate.
    library_atlas::scouting::freeze_identity_base(&store).unwrap();
    let people = library_atlas::scouting::people(&store).unwrap();
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].faces.len(), 3);
    library_atlas::scouting::feedback(&store, "owner", json!({"person":people[0].id})).unwrap();
    store.write(|tx| {
        tx.set("fresh_pipeline",&json!({"version":policy::PIPELINE,"model_digest":model_pin,"inference_digest":digest(code.as_bytes())}).to_string())?;
        jobs::freeze(tx,EffortPolicy::freeze(40,BTreeSet::new())).map(|_|())
    }).unwrap();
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
    // No follow-up photo was added, so the second half of the text
    // allowance is not spent.
    assert_eq!(plan.passes[1]["enrichment"]["completed"], 0);
    assert_eq!(plan.passes[1]["enrichment"]["reused"], 2);
    let before = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(before.policy.additional_sources, 0);
    assert_eq!(before.enrichment_jobs.len(), 2);
    assert!(before.initial_complete);
    assert_eq!(
        fs::read_to_string(worker.with_extension("py.calls"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    runtime::run(
        &store,
        &directory.path().join("absent-native"),
        &worker,
        &model,
        |_| {},
    )
    .unwrap();
    assert_eq!(
        before.text_charged_ms,
        jobs::ledger(&store).unwrap().unwrap().text_charged_ms
    );
    assert_eq!(
        fs::read_to_string(worker.with_extension("py.calls"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}
