//! Opt-in report latency measurement on fictional metadata, faces and observations.
use chrono::{Duration, NaiveDate};
use library_atlas::{
    connected,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, digest},
    scouting,
    store::Store,
    workflow::pipeline::REVIEWED_VERSION,
};
use serde_json::json;
use std::time::Instant;

#[test]
#[ignore = "diagnostic benchmark; run in release mode with --ignored --nocapture"]
fn report_and_review_latency() {
    let count: usize = std::env::var("ATLAS_BENCH_ASSETS")
        .unwrap_or_else(|_| "10000".into())
        .parse()
        .unwrap();
    assert!((1_000..=100_000).contains(&count));
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let start = NaiveDate::from_ymd_opt(2016, 1, 1).unwrap();
    let assets: Vec<_> = (0..count)
        .map(|i| Asset {
            id: digest(format!("fictional-photo-{i}").as_bytes()),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some((start + Duration::days((i % 3650) as i64)).to_string()),
            capture_utc: None,
            date_conflict: false,
            gps: Some([19.0 + ((i / 200) % 3) as f64, 73.0]),
            gps_conflict: false,
            origin: "possible_camera".into(),
        })
        .collect();
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "fictional-benchmark".into(),
        complete: true,
        coverage: Coverage {
            unique_stills: count,
            ..Default::default()
        },
        assets,
        issues: vec![],
    };
    store.write(|tx| {
        tx.execute("INSERT INTO snapshots VALUES(?,?)", rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?])?;
        tx.set("inventory", &inventory.snapshot)?;
        tx.set("reviewed_pilot", REVIEWED_VERSION)?;
        for (i, asset) in inventory.assets.iter().step_by(count / 300).take(300).enumerate() {
            let faces: Vec<_> = [i % 12, (i + 1) % 12].into_iter().enumerate().map(|(index, person)| {
                let mut embedding = vec![0.0; 128]; embedding[person] = 1.0;
                json!({"box":[0.1 + index as f64 * 0.3,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":embedding,"thumbnail":""})
            }).collect();
            tx.execute("INSERT INTO observations VALUES(?,?,'faces','fixture','done',?,NULL,1)",
                rusqlite::params![format!("face-{i}"),asset.id,json!({"faces":faces}).to_string()])?;
            let kind = if i % 2 == 0 {"residential_interior"} else {"office_workspace"};
            let body = json!({"observation":{"medium":"photograph","layout":"single_scene","visible":[{"subject":"scene","detail":"Fictional gathering","face_id":null}],"documentary":[],"uncertainties":[],"scene_context":{"settings":[{"kind":kind,"support":"clear","visible_refs":[0],"ocr_refs":[]}]}},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fixture","native_fields":[]});
            tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,'{}',?)",
                rusqlite::params![asset.id,asset.id,body.to_string()])?;
        }
        Ok(())
    }).unwrap();
    for (i, person) in scouting::people(&store).unwrap().iter().enumerate() {
        scouting::feedback(
            &store,
            "name",
            json!({"person":person.id,"label":format!("Fictional member {i}")}),
        )
        .unwrap();
    }
    let started = Instant::now();
    let profile = connected::build(&store).unwrap();
    let build_ms = started.elapsed().as_millis();
    let claim = profile
        .claims
        .first()
        .expect("Benchmark needs actual reviewable claims");
    let started = Instant::now();
    connected::review(
        &store,
        "correct",
        &json!({"claim":claim.id,"basis":claim.basis,"text":"Fictional participant correction."}),
    )
    .unwrap();
    let review_ms = started.elapsed().as_millis();
    let started = Instant::now();
    connected::export(&store).unwrap();
    let export_ms = started.elapsed().as_millis();
    println!(
        "{}",
        json!({"scope":"synthetic metadata and 300 observed photos; excludes import/inference", "assets":count,"people":12,"claims":profile.claims.len(),"build_ms":build_ms,"review_ms":review_ms,"export_ms":export_ms})
    );
}
