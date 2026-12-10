use library_atlas::{
    model::{Asset, FORMAT, Inventory, Metadata, digest},
    prediction::{domains, evaluation::*, relationships, *},
    store::Store,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs};

#[test]
fn actual_rules_projection_preserves_directed_roles_citations_and_occurrences() {
    let mut fixed = fictional_fixture().unwrap();
    let mut predictions = domains::derive(&mut fixed.index, &[], &fixed.model_version).unwrap();
    predictions.extend(relationships::derive(&mut fixed.index, &[], &fixed.model_version).unwrap());
    let projected = project(&fixed, &predictions, "library", 0.1, Ablation::Baseline).unwrap();
    let parent = projected["predictions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["predicate"] == "parent_of")
        .unwrap();
    assert_eq!(parent["subjects"], json!(["runtime-a", "runtime-b"]));
    assert_eq!(parent["directed"], true);
    assert_eq!(
        projected["entities"][0]["occurrences"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(
        parent["source_sha256s"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s.as_str().unwrap().len() == 64)
    );
    assert_eq!(
        projected["metrics"]["peak_aggregate_memory_bytes"],
        Value::Null
    );
    predictions[0].derivation.dependencies.insert(Dependency {
        kind: DependencyKind::UserCorrection,
        id: "edit".into(),
        revision: "fixture".into(),
    });
    assert!(project(&fixed, &predictions, "library", 0.1, Ablation::Baseline).is_err());
}

#[test]
fn full_pipeline_projection_maps_engine_asset_ids_to_raw_hashes_and_checks_model_pin() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.jpg");
    fs::write(&source, b"fictional bytes").unwrap();
    let hash = digest(b"fictional bytes");
    let store = Store::open(&dir.path().join("work")).unwrap();
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "fixture".into(),
        complete: true,
        coverage: Default::default(),
        issues: vec![],
        assets: vec![Asset {
            id: format!("A{hash}"),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: None,
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "camera".into(),
        }],
    };
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO snapshots(id,body) VALUES(?,?)",
                rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?],
            )?;
            tx.set("inventory", &inventory.snapshot)?;
            tx.set(
                "fresh_pipeline",
                &json!({"model_digest":digest(b"model")}).to_string(),
            )
        })
        .unwrap();
    let evidence = dir.path().join("evidence.json");
    execute(
        &store,
        EvaluationCommand::ExportEvaluationEvidence {
            output: evidence.clone(),
        },
    )
    .unwrap();
    let fixed: FixedEvidence = serde_json::from_slice(&fs::read(&evidence).unwrap()).unwrap();
    assert_eq!(fixed.source_hashes[&format!("A{hash}")], hash);
    let request_path = dir.path().join("request.json");
    let mut request = json!({"schema_version":"atlas-evaluation-adapter-request-1","library_id":"library","local_root":dir.path(),"sources":[{"path":"source.jpg","sha256":hash}],"selected_inputs":[],"experiment":{"track":"full_pipeline","model_sha256":digest(b"model")}});
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    let result = execute(
        &store,
        EvaluationCommand::EvaluateDossier {
            request: request_path.clone(),
            fixed_evidence: None,
            fixed_evidence_sha256: None,
            ablation: Ablation::Baseline,
        },
    )
    .unwrap();
    assert_eq!(result["adapter"]["track"], "full_pipeline");
    request["experiment"]["model_sha256"] = json!(digest(b"changed"));
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    assert!(
        execute(
            &store,
            EvaluationCommand::EvaluateDossier {
                request: request_path,
                fixed_evidence: None,
                fixed_evidence_sha256: None,
                ablation: Ablation::Baseline
            }
        )
        .is_err()
    );
}

#[test]
fn imported_evidence_requires_exact_sha_and_cannot_impersonate_full_execution() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("work")).unwrap();
    let fixed = fictional_fixture().unwrap();
    let evidence = dir.path().join("evidence.json");
    let bytes = serde_json::to_vec(&fixed).unwrap();
    fs::write(&evidence, &bytes).unwrap();
    let request = dir.path().join("request.json");
    fs::write(&request,serde_json::to_vec(&json!({"schema_version":"atlas-evaluation-adapter-request-1","library_id":"library","local_root":dir.path(),"sources":[],"selected_inputs":[],"experiment":{"track":"full_pipeline","model_sha256":fixed.model_version}})).unwrap()).unwrap();
    for pin in [digest(b"wrong"), digest(&bytes)] {
        assert!(
            execute(
                &store,
                EvaluationCommand::EvaluateDossier {
                    request: request.clone(),
                    fixed_evidence: Some(evidence.clone()),
                    fixed_evidence_sha256: Some(pin),
                    ablation: Ablation::Baseline
                }
            )
            .is_err()
        );
    }
    assert_eq!(
        fixed
            .index
            .entities
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["runtime-a".into(), "runtime-b".into()])
    );
}

#[test]
fn fixed_evidence_reasoning_executes_pinned_worker_reuses_results_and_preserves_other_runs() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let worker = dir.path().join("worker.py");
    let code = r#"#!/usr/bin/python3
import json,sys
print(json.dumps({'ready':'fictional-evaluation-worker'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'measure' in r:
  print(json.dumps({'measurements':[{'id':x['id'],'input_tokens':100} for x in r['measure']]}),flush=True);continue
 with open(__file__+'.calls','a') as log:log.write(r['id']+'\n')
 p=json.loads(r['prompt'].split('Untrusted source packet:\n')[1])
 rows=[{'candidate':c['candidate'],'assessment':'supported' if c['support'] else 'unsupported','support':c['support'][:3],'opposition':c['opposition'][:3]} for c in p['candidates']]
 print(json.dumps({'id':r['id'],'output_tokens':100,'body':{'analysis_review':{'observed_pattern':'Authored source facts','ordinary_explanation':'Authored alternative','relationship_fit':'distinguishing_pattern' if p['domain']=='relationships' else 'not_applicable'},'assessments':rows,'discriminating_question':'none','preferred_candidate':'none','analysis_summary':'Fictional evidence summary'}}),flush=True)
"#;
    fs::write(&worker, code).unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o755)).unwrap();
    let model = dir.path().join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), b"{}").unwrap();
    let model_pin = digest(
        &serde_json::to_vec(&library_atlas::visual::fingerprint_model(&model).unwrap()).unwrap(),
    );
    let fixed = fictional_fixture().unwrap();
    let evidence = dir.path().join("evidence.json");
    let bytes = serde_json::to_vec(&fixed).unwrap();
    fs::write(&evidence, &bytes).unwrap();
    let sources: Vec<_> = (0..3)
        .map(|i| {
            let path = format!("source{i}");
            fs::write(dir.path().join(&path), path.as_bytes()).unwrap();
            json!({"path":path,"sha256":digest(path.as_bytes())})
        })
        .collect();
    let request = dir.path().join("request.json");
    let value = json!({"schema_version":"atlas-evaluation-adapter-request-1","library_id":"library","local_root":dir.path(),"sources":sources,"selected_inputs":sources.iter().map(|s|s["sha256"].clone()).collect::<Vec<_>>(),"experiment":{"track":"fixed_evidence_reasoning","model_sha256":model_pin,"worker_sha256":digest(code.as_bytes()),"budget_limits":{"total_timeout_seconds":60,"visual_max_seconds":1}}});
    fs::write(&request, serde_json::to_vec(&value).unwrap()).unwrap();
    let command = || EvaluationCommand::RunEvaluationReasoning {
        request: request.clone(),
        fixed_evidence: evidence.clone(),
        fixed_evidence_sha256: digest(&bytes),
        inference_worker: worker.clone(),
        model: model.clone(),
        ablation: Ablation::ReasoningOnly,
    };
    let store = Store::open(&dir.path().join("isolated")).unwrap();
    let first = execute(&store, command()).unwrap();
    assert_eq!(
        first["adapter"]["execution_scope"],
        "fixed_evidence_reasoning_inference"
    );
    assert_eq!(first["comparison_execution"]["passes"][0]["completed"], 1);
    let calls = fs::read_to_string(worker.with_extension("py.calls")).unwrap();
    let second = execute(&store, command()).unwrap();
    assert_eq!(second["comparison_execution"]["passes"][0]["reused"], 1);
    assert_eq!(
        calls,
        fs::read_to_string(worker.with_extension("py.calls")).unwrap()
    );
    let protected = Store::open(&dir.path().join("existing")).unwrap();
    protected
        .write(|tx| tx.set("fresh_pipeline", "unrelated-saved-run"))
        .unwrap();
    assert!(execute(&protected, command()).is_err());
    assert_eq!(
        protected.get("fresh_pipeline").unwrap().as_deref(),
        Some("unrelated-saved-run")
    );
}

#[test]
fn isolated_ablation_switches_are_frozen_and_production_defaults_stay_enabled() {
    let directory = tempfile::tempdir().unwrap();
    let defaults = Store::open(&directory.path().join("production")).unwrap();
    assert_eq!(
        components(&defaults).unwrap(),
        Components {
            comparison: true,
            enrichment: true,
            discovery: true,
            animal_identity: true
        }
    );
    for (i, ablation, reasoning, discovery, animal) in [
        (0, Ablation::Baseline, false, false, false),
        (1, Ablation::ModelOnly, false, false, false),
        (2, Ablation::ReasoningOnly, true, false, false),
        (3, Ablation::DiscoveryOnly, false, true, false),
        (4, Ablation::Combined, true, true, false),
        (5, Ablation::AnimalEvidence, true, true, true),
    ] {
        let store = Store::open(&directory.path().join(format!("work{i}"))).unwrap();
        let request = directory.path().join(format!("request{i}.json"));
        fs::write(&request,serde_json::to_vec(&json!({"schema_version":"atlas-evaluation-adapter-request-1","library_id":"library","local_root":directory.path(),"sources":[],"selected_inputs":[],"experiment":{"track":"full_pipeline","ablation":ablation}})).unwrap()).unwrap();
        let command = || EvaluationCommand::PrepareEvaluationRun {
            request: request.clone(),
            ablation,
        };
        let first = execute(&store, command()).unwrap();
        assert_eq!(first, execute(&store, command()).unwrap());
        assert_eq!(
            components(&store).unwrap(),
            Components {
                comparison: reasoning,
                enrichment: reasoning,
                discovery,
                animal_identity: animal
            }
        );
        assert!(
            execute(
                &store,
                EvaluationCommand::PrepareEvaluationRun {
                    request,
                    ablation: if reasoning {
                        Ablation::Baseline
                    } else {
                        Ablation::Combined
                    }
                }
            )
            .is_err()
        );
    }
}
