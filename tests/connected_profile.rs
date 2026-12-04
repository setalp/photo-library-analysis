mod support;
use support::FixtureStore;

use library_atlas::{
    connected::{self, extraction},
    evidence,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, digest},
    scouting,
    store::Store,
    visual,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn fixture() -> (tempfile::TempDir, Store, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let ids: Vec<_> = (0..4)
        .map(|i| digest(format!("source-{i}").as_bytes()))
        .collect();
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "fixture".into(),
        complete: true,
        coverage: Coverage {
            unique_stills: 4,
            ..Default::default()
        },
        issues: vec![],
        assets: ids
            .iter()
            .enumerate()
            .map(|(i, id)| Asset {
                id: id.clone(),
                kind: "still".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some(format!("2020-0{}-01", i + 1)),
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "unknown".into(),
            })
            .collect(),
    };
    store
        .seed(
            "INSERT INTO snapshots VALUES('fixture',?)",
            [serde_json::to_string(&inv).unwrap()],
        )
        .unwrap();
    store.set("inventory", "fixture").unwrap();
    for (i, asset) in ids.iter().enumerate() {
        let faces = json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[1.0,0.0],"thumbnail":""},{"box":[0.5,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":[0.0,1.0],"thumbnail":""}]});
        store
            .seed(
                "INSERT INTO observations VALUES(?,?,'faces','fixture','done',?,NULL,1)",
                rusqlite::params![format!("faces-{i}"), asset, faces.to_string()],
            )
            .unwrap();
    }
    let people = scouting::people(&store).unwrap();
    scouting::feedback(
        &store,
        "name",
        json!({"person":people[0].id,"label":"Alex River"}),
    )
    .unwrap();
    scouting::feedback(&store, "owner", json!({"person":people[0].id})).unwrap();
    scouting::feedback(
        &store,
        "name",
        json!({"person":people[1].id,"label":"Jamie"}),
    )
    .unwrap();
    (dir, store, ids)
}
fn ocr(store: &Store, source: &str, lines: &[(&str, f64)]) {
    let record = json!({"ocr":lines.iter().map(|(text,confidence)|json!({"text":text,"confidence":confidence,"box":[0.1,0.1,0.4,0.1]})).collect::<Vec<_>>()});
    store
        .seed(
            "INSERT INTO observations VALUES(?,?,'ocr','fixture','done',?,NULL,1)",
            rusqlite::params![format!("ocr-{source}"), source, record.to_string()],
        )
        .unwrap();
}
#[test]
fn document_values_are_visible_without_assigning_similar_names_to_the_owner() {
    let (_dir, s, ids) = fixture();
    ocr(
        &s,
        &ids[0],
        &[
            ("Patient Name: Alex River", 0.99),
            ("Diagnosis: Example condition", 0.99),
            ("DOB: 01/02/1980", 0.99),
        ],
    );
    ocr(
        &s,
        &ids[1],
        &[("Name: Alex Rivers", 0.99), ("PAN: ABCDE1234F", 0.63)],
    );
    let p = connected::build(&s).unwrap();
    let owner = &p.entities.iter().find(|e| e.owner).unwrap().id;
    let docs: Vec<_> = p.claims.iter().filter(|c| !c.fact_ids.is_empty()).collect();
    assert_eq!(docs.len(), 3);
    assert!(docs.iter().all(|c| !c.subjects.contains(owner)));
    assert_eq!(
        docs.iter()
            .find(|c| c.domain == "documents")
            .unwrap()
            .status,
        "unresolved"
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_library-atlas"))
        .arg("--work")
        .arg(&s.root)
        .arg("connected-profile")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response = String::from_utf8(output.stdout).unwrap();
    let manifest = connected::export(&s).unwrap();
    let reader = std::fs::read_to_string(s.root.join("connected-profile.md")).unwrap();
    let complete =
        std::fs::read_to_string(s.root.join(manifest["complete_file"].as_str().unwrap())).unwrap();
    let visual = connected::presentation::published(&s).unwrap();
    for value in ["Example condition", "ABCDE1234F", "01/02/1980"] {
        assert!(response.contains(value));
        assert!(reader.contains(value));
        assert!(complete.contains(value));
        assert!(visual["records"].to_string().contains(value));
    }
    assert_eq!(manifest["private_values_included"], true);
    assert!(
        visual["records"]
            .to_string()
            .contains("document subject unresolved")
    );
}
#[test]
fn subject_links_are_explicit_undoable_and_hidden_or_changed_identities_suppress_them() {
    let (_dir, s, ids) = fixture();
    ocr(
        &s,
        &ids[0],
        &[
            ("Patient Name: Alex River", 0.99),
            ("Diagnosis: Example condition", 0.99),
        ],
    );
    let p = connected::build(&s).unwrap();
    let subject = &p
        .entities
        .iter()
        .find(|e| e.kind == "document_subject")
        .unwrap()
        .id;
    let owner = &p.entities.iter().find(|e| e.owner).unwrap().id;
    connected::review(
        &s,
        "link_subject",
        &json!({"subject":subject,"person":owner}),
    )
    .unwrap();
    assert!(
        connected::build(&s)
            .unwrap()
            .claims
            .iter()
            .any(|c| c.domain == "health" && c.subjects.contains(owner))
    );
    connected::review(&s, "undo", &json!({})).unwrap();
    assert!(
        connected::build(&s)
            .unwrap()
            .claims
            .iter()
            .filter(|c| c.domain == "health")
            .all(|c| !c.subjects.contains(owner))
    );
    connected::review(
        &s,
        "link_subject",
        &json!({"subject":subject,"person":owner}),
    )
    .unwrap();
    scouting::feedback(&s, "hide", json!({"person":owner})).unwrap();
    let after = connected::build(&s).unwrap();
    assert!(after.claims.iter().all(|c| c.domain != "health"));
    assert!(after.facts.is_empty());
}
#[test]
fn social_pattern_is_not_kinship_and_review_is_separate_from_model_facts() {
    let (_dir, s, ids) = fixture();
    let p = connected::build(&s).unwrap();
    let c = p
        .claims
        .iter()
        .find(|c| c.domain == "relationships")
        .unwrap();
    assert_eq!(c.status, "proposed interpretation");
    assert!(c.detail.contains("4 dated days"));
    assert_eq!(c.best_guess.as_ref().unwrap().label, "Recurring connection");
    assert_eq!(c.best_guess.as_ref().unwrap().strength, "low");
    assert!(connected::review(&s, "confirm", &json!({"claim":c.id,"basis":c.basis})).is_err());
    connected::review(&s,"correct",&json!({"claim":c.id,"basis":c.basis,"text":"We are classmates; this is participant feedback."})).unwrap();
    let after = connected::build(&s).unwrap();
    let reviewed = after.claims.iter().find(|x| x.id == c.id).unwrap();
    assert_eq!(reviewed.status, "participant-confirmed");
    assert!(reviewed.attribution.contains("participant"));
    assert!(reviewed.best_guess.is_none());
    let journal = s.get("connected_reviews").unwrap();
    connected::review(
        &s,
        "confirm",
        &json!({"claim":reviewed.id,"basis":reviewed.basis}),
    )
    .unwrap();
    assert_eq!(s.get("connected_reviews").unwrap(), journal);
    let person = scouting::people(&s).unwrap()[0].id.clone();
    scouting::feedback(&s, "name", json!({"person":person,"label":"Alex Renamed"})).unwrap();
    let renamed = connected::build(&s).unwrap();
    let renamed = renamed.claims.iter().find(|x| x.id == c.id).unwrap();
    assert_eq!(renamed.status, "participant-confirmed");
    assert!(renamed.title.contains("Alex Renamed"));
    connected::review(&s, "undo", &json!({})).unwrap();
    assert_eq!(
        connected::build(&s)
            .unwrap()
            .claims
            .iter()
            .find(|x| x.id == c.id)
            .unwrap()
            .status,
        "proposed interpretation"
    );
    evidence::exclude(&s, &ids[0], true, "fixture").unwrap();
    assert!(connected::review(&s, "confirm", &json!({"claim":c.id,"basis":c.basis})).is_err());
}
fn packet() -> extraction::Packet {
    extraction::Packet {
        part: None,
        source: digest(b"document"),
        fingerprint: "fixture".into(),
        rows: json!([
            {"id":"T1","text":"Patient Name: Alex Rivers","confidence":0.99},
            {"id":"T2","text":"Glucose 105 mg/dL reference range 70-110","confidence":0.99},
            {"id":"T3","text":"Wedding invitation: Jamie and Taylor, 12 March 2020","confidence":0.99}
        ]),
    }
}
fn field(kind: &str, value: &str, quote: &str, regions: &[&str]) -> Value {
    json!({"kind":kind,"label":"Printed field","value":value,"quote":quote,"regions":regions,"subject":"","subject_quote":"","document_date":""})
}
#[test]
fn extraction_rejects_invented_digits_diagnoses_and_partial_lab_values() {
    let p = packet();
    let result=extraction::validate(&json!({"facts":[
        field("health_result","105","Glucose 105 mg/dL reference range 70-110",&["T2"]),
        field("diagnosis","diabetes","Glucose 105 mg/dL reference range 70-110",&["T2"]),
        field("identification","9912345","9912345",&["T2"]),
        field("health_result","Glucose 105 mg/dL reference range 70-110","Glucose 105 mg/dL reference range 70-110",&["T2"])
    ]}),&p).unwrap();
    assert_eq!(result["facts"].as_array().unwrap().len(), 1);
    assert_eq!(result["rejected"].as_array().unwrap().len(), 3);
    assert_eq!(result["facts"][0]["subject"], "");
    assert_eq!(result["facts"][0]["kind"], "health_result");
}
#[test]
fn invitations_keep_event_subjects_and_dates_separate_from_capture_dates() {
    let p = packet();
    let mut f = field(
        "event",
        "Wedding invitation: Jamie and Taylor, 12 March 2020",
        "Wedding invitation: Jamie and Taylor, 12 March 2020",
        &["T3"],
    );
    f["document_date"] = json!("12 March 2020");
    let result = extraction::validate(&json!({"facts":[f.clone()]}), &p).unwrap();
    assert_eq!(result["facts"].as_array().unwrap().len(), 1);
    f["subject"] = json!("Jamie");
    f["subject_quote"] = json!("Wedding invitation: Jamie and Taylor, 12 March 2020");
    let result = extraction::validate(&json!({"facts":[f]}), &p).unwrap();
    assert_eq!(result["facts"].as_array().unwrap().len(), 1);
    assert_eq!(result["facts"][0]["subject"], "");
    assert_eq!(result["rejected"][0]["field"], "subject");
}
#[test]
fn keyword_packets_preserve_all_ocr_rows_including_rare_late_fields() {
    let rows:Vec<_>=(0..100).map(|i|json!({"text":if i==99{"Patient Name: Last row".to_string()}else{format!("line {i}")},"confidence":0.99})).collect();
    let input = BTreeMap::from([("source".into(), json!({"ocr":rows}))]);
    let packets = extraction::packets_v2(&input).0;
    assert_eq!(packets[0].rows.as_array().unwrap().len(), 100);
    assert_eq!(packets[0].rows[99]["id"], "T100");
}

#[test]
fn historical_base_and_bounded_trip_do_not_establish_home_or_owner_attendance() {
    let (_dir, s, _) = fixture();
    let mut inv = s.inventory().unwrap();
    inv.assets.clear();
    let dates: Vec<_> = (1..=3)
        .flat_map(|month| {
            (1..=4).map(move |day| (format!("2020-{month:02}-{day:02}"), [19.0, 73.0]))
        })
        .chain([
            (String::from("2020-02-15"), [15.0, 74.0]),
            (String::from("2020-02-16"), [15.0, 74.0]),
        ])
        .collect();
    for (i, (day, gps)) in dates.into_iter().enumerate() {
        inv.assets.push(Asset {
            id: digest(format!("gps-{i}").as_bytes()),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some(day),
            capture_utc: None,
            date_conflict: false,
            gps: Some(gps),
            gps_conflict: false,
            origin: "unknown".into(),
        });
    }
    let office = json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"room","detail":"An office meeting room","face_id":null}],"documentary":[],"uncertainties":[],"scene_context":{"settings":[{"kind":"office_workspace","support":"clear","visible_refs":[0],"ocr_refs":[]}]}},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fixture","native_fields":[]});
    for day in ["2010-01-01", "2010-02-01"] {
        let mut asset = inv.assets[0].clone();
        asset.id = digest(day.as_bytes());
        asset.capture_day = Some(day.into());
        s.seed("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,'{}',?)",rusqlite::params![asset.id,asset.id,office.to_string()]).unwrap();
        inv.assets.push(asset);
    }
    inv.snapshot = "geography".into();
    s.seed(
        "INSERT INTO snapshots VALUES('geography',?)",
        [serde_json::to_string(&inv).unwrap()],
    )
    .unwrap();
    s.set("inventory", "geography").unwrap();
    let p = connected::build(&s).unwrap();
    let bases: Vec<_> = p
        .claims
        .iter()
        .filter(|c| c.predicate == "base_area_candidate")
        .collect();
    assert_eq!(bases.len(), 1);
    assert!(bases[0].period.contains("historical"));
    assert_eq!(
        bases[0].best_guess.as_ref().unwrap().label,
        "Likely primary base area"
    );
    assert_eq!(bases[0].status, "proposed interpretation");
    assert!(bases[0].title.starts_with("Near "));
    let trips: Vec<_> = p
        .claims
        .iter()
        .filter(|c| c.domain == "life_events")
        .collect();
    assert_eq!(trips.len(), 1);
    assert!(trips[0].attribution.contains("owner need not be present"));
    assert_eq!(trips[0].best_guess.as_ref().unwrap().label, "Likely trip");
    assert_eq!(trips[0].source_ids.len(), 4);
    for asset in &inv.assets[..2] {
        s.seed("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,'{}',?)",rusqlite::params![asset.id,asset.id,office.to_string()]).unwrap();
    }
    let newer = connected::build(&s).unwrap();
    let venue = newer
        .claims
        .iter()
        .find(|c| {
            c.domain == "venues"
                && c.period.starts_with("2020")
                && c.context["anchor"] == json!([19.0, 73.0])
        })
        .unwrap();
    let best = venue.best_guess.as_ref().unwrap();
    assert_eq!(best.label, "Likely office / workplace");
    assert_eq!(venue.context["roles"][0]["days"], 2);
    assert_eq!(best.supporting_source_ids.len(), 2);
    assert!(
        best.supporting_source_ids
            .iter()
            .all(|s| inv.assets[..2].iter().any(|a| &a.id == s))
    );
}

#[test]
fn reviews_with_an_earlier_basis_do_not_change_current_guesses() {
    let (_dir, s, _) = fixture();
    let p = connected::build(&s).unwrap();
    let c = p
        .claims
        .iter()
        .find(|c| c.domain == "relationships")
        .unwrap();
    let original_detail = "4 shared images across 4 dated days and 4 groups after known copy links. A recurring social connection is a candidate for review.";
    let signatures: Vec<_> = c
        .subjects
        .iter()
        .map(|id| {
            let e = p.entities.iter().find(|e| &e.id == id).unwrap();
            (&e.id, &e.signature)
        })
        .collect();
    let old_basis = format!(
        "basis-{}",
        &digest(
            &serde_json::to_vec(&(
                original_detail,
                &c.period,
                &c.support,
                &c.attribution,
                signatures
            ))
            .unwrap()
        )[..24]
    );
    s.set(
        "connected_reviews",
        &json!([{"seq":1,"claim":c.id,"basis":old_basis,"action":"confirm"}]).to_string(),
    )
    .unwrap();
    assert_eq!(
        connected::build(&s)
            .unwrap()
            .claims
            .iter()
            .find(|r| r.id == c.id)
            .unwrap()
            .status,
        "proposed interpretation"
    );
    s.set("connected_reviews",&json!([{"seq":1,"claim":c.id,"basis":old_basis,"action":"correct","text":"We are colleagues."}]).to_string()).unwrap();
    let corrected = connected::build(&s).unwrap();
    let row = corrected.claims.iter().find(|r| r.id == c.id).unwrap();
    assert_eq!(row.status, "proposed interpretation");
    assert_ne!(row.detail, "We are colleagues.");
    assert!(row.best_guess.is_some());
}

#[test]
fn unrelated_date_is_withheld_without_losing_literal_fact_or_rewriting_original_response() {
    let p = packet();
    let mut f = field(
        "health_result",
        "Glucose 105 mg/dL reference range 70-110",
        "Glucose 105 mg/dL reference range 70-110",
        &["T2"],
    );
    f["document_date"] = json!("12 March 2020");
    let raw = json!({"facts":[f]});
    let checked = extraction::validate(&raw, &p).unwrap();
    assert_eq!(checked["facts"].as_array().unwrap().len(), 1);
    assert_eq!(checked["facts"][0]["document_date"], "");
    assert_eq!(checked["rejected"][0]["field"], "document_date");
    assert_eq!(raw["facts"][0]["document_date"], "12 March 2020");
}

#[test]
fn doctor_name_cannot_be_promoted_to_patient_even_when_quote_is_exact() {
    let mut p = packet();
    p.rows[0]["text"] = json!("Doctor Name: Alex Rivers");
    let mut f = field(
        "health_result",
        "Glucose 105 mg/dL reference range 70-110",
        "Glucose 105 mg/dL reference range 70-110",
        &["T2"],
    );
    f["subject"] = json!("Alex Rivers");
    f["subject_quote"] = json!("Doctor Name: Alex Rivers");
    let checked = extraction::validate(&json!({"facts":[f]}), &p).unwrap();
    assert_eq!(checked["facts"].as_array().unwrap().len(), 1);
    assert_eq!(checked["facts"][0]["subject"], "");
    assert_eq!(checked["rejected"][0]["field"], "subject");
}

#[test]
fn source_groups_and_member_merges_recompute_without_losing_document_links() {
    let (_dir, s, ids) = fixture();
    ocr(
        &s,
        &ids[0],
        &[("Name: Alex River", 0.99), ("PAN: ABCDE1234F", 0.99)],
    );
    let p = connected::build(&s).unwrap();
    let subject = p
        .entities
        .iter()
        .find(|e| e.kind == "document_subject")
        .unwrap()
        .id
        .clone();
    let people = scouting::people(&s).unwrap();
    connected::review(
        &s,
        "link_subject",
        &json!({"subject":subject,"person":people[0].id}),
    )
    .unwrap();
    scouting::feedback(
        &s,
        "merge",
        json!({"keep":people[1].id,"remove":people[0].id}),
    )
    .unwrap();
    let after = connected::build(&s).unwrap();
    assert!(
        after
            .claims
            .iter()
            .any(|c| c.domain == "documents" && c.subjects.contains(&people[1].id))
    );
    assert_eq!(after.coverage["suppressed_document_subjects"], 0);
    let before = connected::export(&s).unwrap();
    let old_source = s.root.join(before["source_index_file"].as_str().unwrap());
    let bytes = std::fs::read(&old_source).unwrap();
    evidence::exclude(&s, &ids[1], true, "remove source").unwrap();
    let after = connected::export(&s).unwrap();
    assert_ne!(before["revision"], after["revision"]);
    assert_eq!(std::fs::read(&old_source).unwrap(), bytes);
}
#[cfg(unix)]
#[test]
fn extraction_resume_is_idempotent_and_preserves_original_attempts_and_pins() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, s, ids) = fixture();
    ocr(&s, &ids[0], &[("Patient Name: Example", 0.99)]);
    let worker = dir.path().join("worker.py");
    let model = dir.path().join("model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(model.join("config.json"), "{}").unwrap();
    std::fs::write(
        &worker,
        r#"#!/usr/bin/python3
import sys,json
print(json.dumps({'ready':'fixture'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'measure' in r: out={'measurements':[{'id':x['id'],'input_tokens':150} for x in r['measure']]}
 else: out={'id':r['id'],'body':{'facts':[]}}
 print(json.dumps(out),flush=True)
"#,
    )
    .unwrap();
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
    let config = serde_json::to_string(&config).unwrap();
    s.set("visual_config", &config).unwrap();
    s.seed("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES('old','old','reconcile','old','done',2,'{}','{}')",[]).unwrap();
    let result = extraction::run(&s, &worker, &model, |_| {}).unwrap();
    assert_eq!(result["state"], "complete");
    assert_eq!(result["attempts"], 1);
    let again = extraction::run(&s, &worker, &model, |_| {}).unwrap();
    assert_eq!(again["attempts"], 1);
    assert_eq!(s.get("visual_config").unwrap().unwrap(), config);
    assert_eq!(
        s.snapshot()
            .unwrap()
            .query_row("SELECT attempts FROM visual_jobs WHERE id='old'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        s.snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM inference_attempts", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn published_fallback_uses_current_relationship_rules_and_honest_disclosure() {
    let (_dir, store, _) = fixture();
    let profile = connected::build(&store).unwrap();
    let relationship = profile
        .claims
        .iter()
        .find(|claim| claim.domain == "relationships")
        .unwrap();
    let guess = relationship.best_guess.as_ref().unwrap();
    assert_eq!(guess.label, "Recurring connection");
    assert!(
        guess
            .reason
            .contains("do not distinguish friends, relatives or colleagues")
    );
    assert!(profile.gaps.iter().any(|gap| {
        gap.contains("A possible partner is a hypothesis, not an established relationship")
    }));
    connected::export(&store).unwrap();
    let reader = std::fs::read_to_string(store.root.join("connected-profile.md")).unwrap();
    assert!(reader.contains("Recurring connection"));
    assert!(reader.contains("A possible partner is a hypothesis, not an established relationship"));
    assert!(!reader.contains("No personality, political/religious identity, romantic role or biological kinship is inferred"));
}
