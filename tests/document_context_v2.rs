mod support;
use support::FixtureStore;

use library_atlas::connected::extraction;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn packet(quote: &str) -> extraction::Packet {
    extraction::Packet {
        part: None,
        source: "source".into(),
        fingerprint: "fixture".into(),
        rows: json!([{"id":"T1","text":quote,"confidence":0.98}]),
    }
}
fn relation(quote: &str, subject: &str, object: &str, role: &str) -> Value {
    json!({"facts":[{"kind":"relationship","label":"Printed relationship","value":quote,"quote":quote,"regions":["T1"],"subject":"","subject_quote":"","document_date":"","relationship":{"subject":subject,"object":object,"role":role,"direction":"subject_to_object"}}]})
}

#[test]
fn explicit_awarded_qualification_survives_without_inventing_ownership() {
    let mut p = packet("Qualification awarded: Bachelor of Science");
    p.rows
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"T2","text":"Student name: Jamie Example","confidence":1.0}));
    let fact = json!({"facts":[{"kind":"education","label":"Qualification awarded","value":"Bachelor of Science","quote":"Qualification awarded: Bachelor of Science","regions":["T1"],"subject":"Jamie Example","subject_quote":"Student name: Jamie Example","document_date":"","relationship":null}]});
    let parsed = extraction::validate(&fact, &p).unwrap();
    assert_eq!(parsed["facts"][0]["value"], "Bachelor of Science");
    assert_eq!(parsed["facts"][0]["subject"], "Jamie Example");
    assert!(parsed["rejected"].as_array().unwrap().is_empty());
    let mut invented = fact.clone();
    invented["facts"][0]["value"] = json!("Master of Science");
    assert!(
        extraction::validate(&invented, &p).unwrap()["facts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let mut institution = fact;
    institution["facts"][0]["quote"] = json!("Example University");
    institution["facts"][0]["value"] = json!("Example University");
    institution["facts"][0]["subject"] = json!("");
    institution["facts"][0]["subject_quote"] = json!("");
    assert!(
        extraction::validate(&institution, &packet("Example University")).unwrap()["facts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn family_only_documents_route_and_direction_cannot_reverse_the_quote() {
    assert!(extraction::candidate("Father: Alex"));
    assert!(extraction::candidate("पिता: अर्जुन"));
    let quote = "Alex is the mother of Jamie";
    let good = extraction::validate(
        &relation(quote, "Alex", "Jamie", "parent_of"),
        &packet(quote),
    )
    .unwrap();
    assert_eq!(good["facts"][0]["relationship"]["subject"], "Alex");
    assert!(good["rejected"].as_array().unwrap().is_empty());
    let reversed = extraction::validate(
        &relation(quote, "Jamie", "Alex", "parent_of"),
        &packet(quote),
    )
    .unwrap();
    assert_eq!(reversed["facts"].as_array().unwrap().len(), 1);
    assert!(reversed["facts"][0].get("relationship").is_none());
    assert_eq!(reversed["rejected"][0]["field"], "relationship");
}

#[test]
fn labeled_document_subject_can_support_parent_direction_without_face_ownership() {
    let quote = "Name: Jamie\nFather: Alex";
    let parsed = extraction::validate(
        &relation(quote, "Alex", "Jamie", "parent_of"),
        &packet(quote),
    )
    .unwrap();
    assert_eq!(parsed["facts"][0]["relationship"]["role"], "parent_of");
    assert_eq!(parsed["facts"][0]["subject"], "");
    let negated = "Alex is not the mother of Jamie";
    let parsed = extraction::validate(
        &relation(negated, "Alex", "Jamie", "parent_of"),
        &packet(negated),
    )
    .unwrap();
    assert!(parsed["facts"][0].get("relationship").is_none());
}

#[test]
fn over_sixty_documents_get_bounded_diverse_selection_and_explicit_deferred_coverage() {
    let mut sources = BTreeMap::new();
    for i in 0..70 {
        sources.insert(format!("health-{i:03}"),json!({"ocr":[{"text":"Patient name: Alex; diagnosis: printed condition","confidence":0.9}]}));
    }
    for (id, text) in [
        ("family", "Father: Alex"),
        ("education", "Student name: Jamie; degree: mathematics"),
        ("identity", "Passport number: X12345"),
        ("event", "Wedding invitation: Alex and Jamie"),
    ] {
        sources.insert(id.into(), json!({"ocr":[{"text":text,"confidence":0.9}]}));
    }
    let (selected, deferred) = extraction::packets_v2(&sources);
    assert_eq!(selected.len(), 60);
    assert_eq!(deferred.len(), 14);
    for id in ["family", "education", "identity", "event"] {
        assert!(selected.iter().any(|p| p.source == id), "{id}");
    }
    assert!(selected.iter().all(|p| !deferred.contains(&p.source)));
    let (again, later) = extraction::packets_v2(&sources);
    assert_eq!(
        selected.iter().map(|p| &p.source).collect::<Vec<_>>(),
        again.iter().map(|p| &p.source).collect::<Vec<_>>()
    );
    assert_eq!(deferred, later);
}

fn extraction_fixture(
    count: usize,
    oversized: bool,
) -> (
    tempfile::TempDir,
    library_atlas::store::Store,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    extraction_fixture_policy(count, oversized, false)
}

fn extraction_fixture_policy(
    count: usize,
    oversized: bool,
    completion: bool,
) -> (
    tempfile::TempDir,
    library_atlas::store::Store,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    use library_atlas::{
        model::{Asset, Coverage, FORMAT, Inventory, Metadata, digest},
        store::Store,
        visual,
    };
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(dir.path()).unwrap();
    if completion {
        library_atlas::execution::initialize(&s, None).unwrap();
    }

    let ids: Vec<_> = (0..count)
        .map(|i| digest(format!("doc-{i}").as_bytes()))
        .collect();
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: s.run_id.clone(),
        snapshot: "fixture".into(),
        complete: true,
        coverage: Coverage::default(),
        issues: vec![],
        assets: ids
            .iter()
            .map(|id| Asset {
                id: id.clone(),
                kind: "still".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some("2020-01-01".into()),
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "unknown".into(),
            })
            .collect(),
    };
    s.seed(
        "INSERT INTO snapshots VALUES('fixture',?)",
        [serde_json::to_string(&inv).unwrap()],
    )
    .unwrap();
    s.set("inventory", "fixture").unwrap();
    for source in &ids {
        s.seed(
            "INSERT INTO observations VALUES(?,?,'ocr','fixture','done',?,NULL,1)",
            rusqlite::params![
                format!("ocr-{source}"),
                source,
                json!({"ocr":[{"text":"Father: Alex","confidence":0.99,"box":[0.1,0.1,0.4,0.1]}]})
                    .to_string()
            ],
        )
        .unwrap();
    }
    let worker = dir.path().join("worker.py");
    let model = dir.path().join("model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(model.join("config.json"), "{}").unwrap();
    let script=r#"#!/usr/bin/python3
import sys,json
print(json.dumps({'ready':'fixture'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'measure' in r: out={'measurements':[{'id':x['id'],'input_tokens':MEASURE} for x in r['measure']]}
 else: out={'id':r['id'],'body':{'facts':[]}}
 print(json.dumps(out),flush=True)
"#.replace("MEASURE",if oversized{"90000"}else{"150"});
    std::fs::write(&worker, script).unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = visual::Config {
        version: "fixture".into(),
        contract: "fixture".into(),
        model_digest: digest(
            &serde_json::to_vec(&visual::fingerprint_model(&model).unwrap()).unwrap(),
        ),
        worker_digest: digest(&std::fs::read(&worker).unwrap()),
        sample: "fixture".into(),
        max_tokens: 1200,
        max_seconds: 100,
        max_repairs: 1,
        max_batch_width: 1,
        max_alignment_tokens: 32,
        max_input_tokens: 8192,
        mode: "fixture".into(),
    };
    s.set("visual_config", &serde_json::to_string(&config).unwrap())
        .unwrap();
    (dir, s, worker, model)
}

#[test]
fn document_holdout_uses_current_plan_and_ocr_through_the_production_engine() {
    let (_dir, s, worker, model) = extraction_fixture(1, false);
    let mut inventory = s.inventory().unwrap();
    inventory.assets[0]
        .copies
        .push(library_atlas::model::Occurrence {
            archive: "fixture".into(),
            member: "qualification.png".into(),
            index: 0,
            bytes: 0,
        });
    s.seed(
        "UPDATE snapshots SET body=? WHERE id='fixture'",
        [serde_json::to_string(&inventory).unwrap()],
    )
    .unwrap();
    s.seed(
        "UPDATE observations SET body=? WHERE stage='ocr'",
        [
            json!({"ocr":[{"text":"Qualification awarded: Master of Arts", "confidence":0.99}]})
                .to_string(),
        ],
    )
    .unwrap();
    let result = extraction::run(&s, &worker, &model, |_| {}).unwrap();
    assert_eq!(result["successful"], 1);
    s.set(
        "fresh_pipeline",
        &json!({
            "version":library_atlas::workflow::pipeline::REVIEWED_VERSION,
            "archives":[], "percent":1, "native_digest":"fixture", "inference_digest":"fixture",
            "model_digest":"fixture", "forecast":{}, "stage":"finished", "state":"complete",
            "started_ms":0, "updated_ms":0, "completed":[], "outcomes":{}
        })
        .to_string(),
    )
    .unwrap();
    let expectations = s.root.join("expectations.json");
    std::fs::write(&expectations, json!({"scope":"Synthetic current-evidence regression", "cases":[{
        "image":"qualification.png", "expected":[{"kind":"education", "value":"Master of Arts", "subject":""}],
        "expected_no_facts":false, "forbid_fact_kinds":[]
    }]}).to_string()).unwrap();
    let audit = |passed: bool| {
        let output = std::process::Command::new("python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/native/check_document_holdout.py"
            ))
            .arg(&s.root)
            .arg("--expectations")
            .arg(&expectations)
            .arg("--engine")
            .arg(env!("CARGO_BIN_EXE_library-atlas"))
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(if passed { 0 } else { 1 }),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["passed"], passed);
        assert_eq!(report["checks"][0]["passed"], passed);
    };
    audit(true);

    // A successful historical job must not satisfy the active plan's expectation.
    s.seed(
        "UPDATE visual_jobs SET version='obsolete' WHERE phase='profile-extract'",
        [],
    )
    .unwrap();
    audit(false);
    s.seed(
        "UPDATE visual_jobs SET version=? WHERE phase='profile-extract'",
        [result["version"].as_str().unwrap()],
    )
    .unwrap();
    // Even a current-version result is unusable after its OCR fingerprint changes.
    s.seed(
        "UPDATE observations SET body=? WHERE stage='ocr'",
        [
            json!({"ocr":[{"text":"Qualification awarded: Master of Arts", "confidence":0.5}]})
                .to_string(),
        ],
    )
    .unwrap();
    audit(false);
}

#[test]
fn bounded_document_pass_finishes_with_honest_gaps_and_resume_adds_no_attempts() {
    let (_dir, s, worker, model) = extraction_fixture(65, false);
    let result = extraction::run(&s, &worker, &model, |_| {}).unwrap();
    assert_eq!(result["state"], "complete_with_gaps");
    assert_eq!(result["successful"], 60);
    assert_eq!(result["candidate_total"], 65);
    assert_eq!(result["deferred"], 5);
    assert_eq!(result["pending"], 0);
    let again = extraction::run(&s, &worker, &model, |_| {}).unwrap();
    assert_eq!(again["attempts"], 60);
    assert_eq!(again["state"], "complete_with_gaps");
    let plan: Value =
        serde_json::from_str(&s.get("connected_extraction_plan").unwrap().unwrap()).unwrap();
    for source in [
        plan["packets"][0]["source"].as_str().unwrap(),
        plan["deferred_sources"][0].as_str().unwrap(),
    ] {
        library_atlas::evidence::exclude(&s, source, true, "test exclusion").unwrap();
    }
    let active = extraction::status(&s).unwrap();
    assert_eq!(active["attempts"], 60);
    assert_eq!(active["successful"], 59);
    assert_eq!(active["total"], 59);
    assert_eq!(active["deferred"], 4);
    assert_eq!(active["excluded"], 2);
    assert_eq!(active["candidate_total"], 65);
}

#[test]
fn oversized_document_is_terminal_with_a_counted_gap_and_cannot_resume_forever() {
    let (_dir, s, worker, model) = extraction_fixture(1, true);
    let result = extraction::run(&s, &worker, &model, |_| {}).unwrap();
    assert_eq!(result["state"], "complete_with_gaps");
    assert_eq!(result["failed"], 1);
    assert_eq!(result["pending"], 0);
    assert_eq!(result["successful"], 0);
    let again = extraction::run(&s, &worker, &model, |_| {}).unwrap();
    assert_eq!(again["attempts"], result["attempts"]);
}

#[test]
fn completion_policy_processes_every_document_and_preserves_later_chunk_facts() {
    let (_dir, s, worker, model) = extraction_fixture_policy(71, false, true);
    let result = extraction::run(&s, &worker, &model, |_| {}).unwrap();
    assert_eq!(result["successful"], 71);
    assert_eq!(result["deferred"], 0);
    assert_eq!(result["pending"], 0);
    assert_eq!(result["state"], "complete");
    assert_eq!(
        extraction::run(&s, &worker, &model, |_| {}).unwrap()["attempts"],
        71
    );
    let (_dir, s, worker, model) = extraction_fixture_policy(1, false, true);
    let text = format!("{}Name: Jamie\nFather: Alex", "हिन्दी text ".repeat(1200));
    s.seed(
        "UPDATE observations SET body=? WHERE stage='ocr'",
        [json!({"ocr":[{"text":text,"confidence":0.99,"box":[0.1,0.1,0.4,0.1]}]}).to_string()],
    )
    .unwrap();
    let result = extraction::run(&s, &worker, &model, |_| {}).unwrap();
    assert_eq!(result["state"], "complete");
    assert!(result["successful"].as_u64().unwrap() > 10);
    let plan: Value =
        serde_json::from_str(&s.get("connected_extraction_plan").unwrap().unwrap()).unwrap();
    let joined = plan["packets"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["rows"].as_array().unwrap())
        .map(|r| r["text"].as_str().unwrap())
        .collect::<String>();
    assert_eq!(joined, text);
    let job = {
        let snapshot = s.snapshot().unwrap();
        let mut q = snapshot
            .prepare("SELECT id,context FROM visual_jobs WHERE phase='profile-extract'")
            .unwrap();
        q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .find(|(_, ctx)| ctx.contains("Father: Alex"))
            .unwrap()
            .0
    };
    let raw =
        json!({"id":job,"body":relation("Name: Jamie\nFather: Alex","Alex","Jamie","parent_of")});
    s.seed(
        "UPDATE visual_jobs SET raw=? WHERE id=?",
        rusqlite::params![raw.to_string(), job],
    )
    .unwrap();
    let facts =
        extraction::records(&s, &library_atlas::scouting::records(&s, "ocr").unwrap()).unwrap();
    assert_eq!(facts.len(), 1);
}
