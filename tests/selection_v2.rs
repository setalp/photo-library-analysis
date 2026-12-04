mod support;
use support::FixtureStore;

use library_atlas::{
    connected::{self, discovery},
    evidence, evidence_units,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, Occurrence, digest},
    profile, sampling, scouting,
    store::Store,
    visual, workflow,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

struct Fixture {
    _dir: tempfile::TempDir,
    s: Store,
    inv: Inventory,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();

        s.set("scout_version", "fixture").unwrap();
        let inv = Inventory {
            format: FORMAT.into(),
            run_id: s.run_id.clone(),
            snapshot: "fixture".into(),
            complete: true,
            coverage: Coverage::default(),
            assets: vec![],
            issues: vec![],
        };
        Self { _dir: dir, s, inv }
    }
    fn add(&mut self, day: &str, gps: Option<[f64; 2]>) -> String {
        let id = format!(
            "A{}",
            digest(format!("{day}/{gps:?}/{}", self.inv.assets.len()).as_bytes())
        );
        self.inv.assets.push(Asset {
            id: id.clone(),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: Some(day.into()),
            capture_utc: None,
            date_conflict: false,
            gps,
            gps_conflict: false,
            origin: "possible_camera".into(),
        });
        id
    }
    fn save(&self) {
        self.s
            .seed(
                "INSERT OR REPLACE INTO snapshots VALUES(?,?)",
                rusqlite::params![self.inv.snapshot, serde_json::to_string(&self.inv).unwrap()],
            )
            .unwrap();
        self.s.set("inventory", &self.inv.snapshot).unwrap();
    }
    fn plan(&self, percent: f64) -> sampling::CandidatePlan {
        let p =
            sampling::candidates_for_store(&self.s, &self.inv, percent, "fixture", 2, 2).unwrap();
        let body = serde_json::to_string(&p).unwrap();
        let id = digest(body.as_bytes());
        self.s
            .seed(
                "INSERT OR IGNORE INTO samples VALUES(?,?,?)",
                rusqlite::params![id, p.snapshot, body],
            )
            .unwrap();
        self.s.set("candidates", &id).unwrap();
        p
    }
    fn native(&self, source: &str, stage: &str, body: Value) {
        self.s
            .seed(
                "INSERT OR REPLACE INTO observations VALUES(?,?,?,'fixture','done',?,NULL,1)",
                rusqlite::params![format!("{stage}-{source}"), source, stage, body.to_string()],
            )
            .unwrap();
    }
    fn scout(&self, p: &sampling::CandidatePlan, faces: bool) {
        for s in &p.faces {
            let mut embedding = vec![0.; 128];
            embedding[0] = 1.;
            self.native(s,"faces",if faces {json!({"faces":[{"box":[0.1,0.1,0.3,0.3],"detection_confidence":1.,"embedding":embedding,"thumbnail":""}]})} else {json!({"faces":[]})});
        }
        for s in &p.ocr {
            self.native(s, "ocr", json!({"ocr":[]}));
        }
    }
}

#[test]
fn shared_units_preserve_year_continuity_and_separate_long_gaps_and_nearby_venues() {
    let mut f = Fixture::new();
    let a = f.add("2020-12-31", Some([19., 73.]));
    let b = f.add("2021-01-02", Some([19.0003, 73.]));
    let c = f.add("2021-10-02", Some([19., 73.]));
    let d = f.add("2021-01-02", Some([19.01, 73.]));
    f.add("2021-01-02", Some([19., 73.]));
    f.inv.assets.last_mut().unwrap().gps_conflict = true;
    f.add("not a date", Some([19., 73.]));
    let units = evidence_units::build(&f.inv);
    assert_eq!(units.places.len(), 2);
    assert_eq!(units.source_units.len(), 4);
    let home = units
        .places
        .iter()
        .find(|p| p.source_ids.contains(&a))
        .unwrap();
    assert_eq!(home.periods.len(), 2);
    assert_eq!(home.periods[0].first, "2020-12-31");
    assert_eq!(home.periods[0].last, "2021-01-02");
    assert!(home.periods[0].source_ids.contains(&b));
    assert_eq!(home.periods[1].source_ids, vec![c]);
    assert_ne!(
        units.source_units[&a].place_id,
        units.source_units[&d].place_id
    );
    f.inv.assets.reverse();
    assert_eq!(
        serde_json::to_value(&units).unwrap(),
        serde_json::to_value(evidence_units::build(&f.inv)).unwrap()
    );
}

#[test]
fn bootstrap_preserves_one_percent_reserve_and_cap_and_is_resumable_without_names() {
    let mut f = Fixture::new();
    for i in 0..1000 {
        f.add(
            &format!("2020-{:02}-{:02}", 1 + i % 12, 1 + (i / 12) % 28),
            Some([19. + (i % 3) as f64, 73.]),
        );
    }
    f.save();
    let initial = f.plan(1.);
    assert_eq!(initial.target, 10);
    assert_eq!((initial.faces.len(), initial.ocr.len()), (10, 10));
    assert_eq!(initial.reserve.len(), 2);
    assert!(sampling::complete_bootstrap(&f.s).is_err());
    f.scout(&initial, true);
    assert!(
        scouting::people(&f.s)
            .unwrap()
            .iter()
            .all(|p| p.label.is_none())
    );
    let expanded = sampling::complete_bootstrap(&f.s).unwrap();
    assert_eq!(expanded["face_cap"], 20);
    let final_plan = scouting::plan(&f.s).unwrap();
    assert_eq!((final_plan.faces.len(), final_plan.ocr.len()), (20, 20));
    assert_eq!(final_plan.target, 10);
    assert_eq!(final_plan.reserve, initial.reserve);
    assert!(initial.faces.iter().all(|s| final_plan.faces.contains(s)));
    assert_eq!(
        sampling::candidates_for_store(&f.s, &f.inv, 1., "fixture", 2, 2).unwrap(),
        final_plan
    );
    assert!(sampling::candidates_for_store(&f.s, &f.inv, 2., "fixture", 2, 2).is_err());
    assert!(profile::freeze(&f.s).is_err());
    assert!(f.s.get("visual_sample").unwrap().is_none());
    f.scout(&final_plan, true);
    let sample = profile::freeze(&f.s).unwrap();
    assert_eq!(sample.selected.len(), 10);
    assert!(
        initial
            .reserve
            .iter()
            .all(|s| sample.selected.iter().any(|v| &v.asset == s))
    );
    let saved = f.s.get("candidates").unwrap();
    assert_eq!(
        sampling::complete_bootstrap(&f.s).unwrap()["candidate_plan"],
        saved.clone().unwrap()
    );
    assert_eq!(f.s.get("candidates").unwrap(), saved);
}

#[test]
fn scouting_uses_both_tranches_to_cover_new_dates_and_prioritizes_ocr_clues() {
    let mut f = Fixture::new();
    for day in 1..=16 {
        for minute in 0..12 {
            f.add(&format!("2022-01-{day:02}"), Some([19., 73.]));
            f.inv.assets.last_mut().unwrap().capture_utc =
                Some(format!("2022-01-{day:02}T12:{minute:02}:00Z"));
        }
    }
    let text: Vec<_> = ["Scan_001.jpg", "receipt-01.jpg"]
        .into_iter()
        .map(|member| {
            let id = f.add("2022-01-16", None);
            f.inv.assets.last_mut().unwrap().copies.push(Occurrence {
                archive: "fixture".into(),
                member: member.into(),
                index: 0,
                bytes: 100,
            });
            id
        })
        .collect();
    f.save();
    let first = f.plan(4.);
    assert_eq!((first.faces.len(), first.ocr.len()), (8, 8));
    assert!(text.iter().all(|id| first.ocr.contains(id)));
    assert!(first.ocr.iter().any(|id| !text.contains(id)));
    f.scout(&first, false);
    sampling::complete_bootstrap(&f.s).unwrap();

    let final_plan = scouting::plan(&f.s).unwrap();
    assert_eq!((final_plan.faces.len(), final_plan.ocr.len()), (16, 16));
    assert!(final_plan.faces.starts_with(&first.faces));
    assert!(final_plan.ocr.starts_with(&first.ocr));
    let sampled_dates: BTreeSet<_> = f
        .inv
        .assets
        .iter()
        .filter(|asset| final_plan.faces.contains(&asset.id))
        .filter_map(|asset| asset.capture_day.as_deref())
        .collect();
    assert_eq!(sampled_dates.len(), 16);
}

#[test]
fn second_face_tranche_samples_distinct_moments_on_social_and_travel_dates() {
    let mut f = Fixture::new();
    let mut add_moment = |day: &str, gps, minute| {
        f.add(day, gps);
        f.inv.assets.last_mut().unwrap().capture_utc = Some(format!("{day}T12:{minute:02}:00Z"));
    };
    for month in 1..=3 {
        for day in 1..=28 {
            for minute in [0, 1, 8, 16, 24] {
                add_moment(&format!("2022-{month:02}-{day:02}"), None, minute);
            }
        }
    }
    for minute in [0, 1, 8, 16, 24] {
        add_moment("2022-04-14", Some([40., -74.]), minute);
    }
    add_moment("2022-04-15", Some([40., -74.]), 0);
    f.save();
    let first = f.plan(12.);
    f.scout(&first, false);
    let anchor = f
        .inv
        .assets
        .iter()
        .find(|a| a.gps.is_none() && first.faces.contains(&a.id))
        .unwrap();
    let mut first_embedding = vec![0.; 128];
    let mut second_embedding = vec![0.; 128];
    first_embedding[0] = 1.;
    second_embedding[1] = 1.;
    f.native(
        &anchor.id,
        "faces",
        json!({"faces":[
            {"box":[0.1,0.1,0.3,0.3],"detection_confidence":1.,"embedding":first_embedding},
            {"box":[0.6,0.1,0.3,0.3],"detection_confidence":1.,"embedding":second_embedding}
        ]}),
    );
    sampling::complete_bootstrap(&f.s).unwrap();
    let final_plan = scouting::plan(&f.s).unwrap();
    assert_eq!(final_plan.faces.len(), first.target * 2);
    assert!(final_plan.faces.starts_with(&first.faces));
    let mut moments = std::collections::BTreeMap::<_, Vec<_>>::new();
    for photo in f
        .inv
        .assets
        .iter()
        .filter(|a| final_plan.faces.contains(&a.id))
    {
        moments
            .entry(photo.capture_day.as_deref().unwrap())
            .or_default()
            .push(
                photo
                    .capture_utc
                    .as_deref()
                    .unwrap()
                    .get(14..16)
                    .unwrap()
                    .parse::<u32>()
                    .unwrap(),
            );
    }
    assert!(moments.len() > 70);
    assert!(moments.values().all(|picks| picks.len() <= 4));
    for day in [anchor.capture_day.as_deref().unwrap(), "2022-04-14"] {
        let mut picks = moments[day].clone();
        picks.sort_unstable();
        assert_eq!(picks.len(), 4);
        assert!(picks.windows(2).all(|pair| pair[1] - pair[0] >= 5));
    }
}

#[test]
fn empty_and_single_source_bootstraps_never_inflate_percent_or_native_allowance() {
    for count in [0, 1] {
        let mut f = Fixture::new();
        for _ in 0..count {
            f.add("2020-01-01", None);
        }
        f.save();
        let p = f.plan(1.);
        f.scout(&p, false);
        sampling::complete_bootstrap(&f.s).unwrap();
        let final_plan = scouting::plan(&f.s).unwrap();
        assert_eq!(final_plan.faces.len(), count);
        assert_eq!(final_plan.ocr.len(), count);
        assert_eq!(profile::freeze(&f.s).unwrap().selected.len(), count);
    }
}

#[test]
fn v2_freeze_omits_excluded_reserve_and_preserves_a_coherent_evidence_revision() {
    for all in [false, true] {
        let mut f = Fixture::new();
        for day in 1..=10 {
            f.add(&format!("2020-01-{day:02}"), Some([19., 73.]));
        }
        f.save();
        let first = f.plan(100.);
        f.scout(&first, false);
        sampling::complete_bootstrap(&f.s).unwrap();
        let marker: Value =
            serde_json::from_str(&f.s.get("native_bootstrap_plan").unwrap().unwrap()).unwrap();
        assert_eq!(
            marker["evidence_revision"],
            profile::revision(&f.s).unwrap()
        );
        let excluded = if all {
            f.inv.assets.iter().map(|a| a.id.clone()).collect()
        } else {
            first.reserve.clone()
        };
        for source in &excluded {
            evidence::exclude(&f.s, source, true, "excluded before freeze").unwrap();
        }
        let sample = profile::freeze(&f.s).unwrap();
        assert_eq!(sample.selected.len(), 10 - excluded.len());
        assert!(sample.reserve.is_empty());
        assert!(sample.selected.iter().all(|s| !excluded.contains(&s.asset)));
        assert_eq!(sample.evidence_revision, profile::revision(&f.s).unwrap());
        assert_eq!(sample.allocation["requested_target"], 10);
        assert_eq!(sample.allocation["available_target"], 10 - excluded.len());
    }
}

#[test]
fn discovery_preview_reserves_trip_probes_independently_of_named_claim_order() {
    let mut f = Fixture::new();
    for place in 0..30 {
        for month in 1..=3 {
            for day in 1..=4 {
                f.add(
                    &format!("2020-{month:02}-{day:02}"),
                    Some([19. + place as f64 * 0.005, 73.]),
                );
            }
        }
    }
    let trip = f.add("2020-06-01", Some([40., 10.]));
    f.save();
    let ordered = sampling::context_order(
        2,
        &f.inv.assets.iter().collect::<Vec<_>>(),
        &f.inv,
        &[],
        "balanced",
    );
    assert!(ordered[..2].contains(&trip));
    let before = discovery::preview(&f.s).unwrap();
    assert!(before.visual_ids.is_empty());
    assert!(before.source_ids.contains(&trip));
    assert!(before.source_ids.len() <= 60);
    let mut profile = connected::build(&f.s).unwrap();
    profile.claims.reverse();
    let after = discovery::preview(&f.s).unwrap();
    assert_eq!(before.source_ids, after.source_ids);
    assert_eq!(before.max_visual_requests, 12);
    assert_eq!(before.max_seconds, 1800);
}

#[cfg(unix)]
fn run_fixture(
    with_faces: bool,
    fail_images: bool,
) -> (Fixture, std::path::PathBuf, std::path::PathBuf) {
    run_fixture_policy(with_faces, fail_images, false)
}
#[cfg(unix)]
fn run_fixture_policy(
    with_faces: bool,
    fail_images: bool,
    completion: bool,
) -> (Fixture, std::path::PathBuf, std::path::PathBuf) {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    let mut f = Fixture::new();
    if completion {
        library_atlas::execution::initialize(&f.s, None).unwrap();
    }
    let archive = f._dir.path().join("fixture.zip");
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    for i in 0..10 {
        f.add(&format!("2020-01-{:02}", i + 1), Some([19., 73.]));
        let bytes = format!("fictional protocol image {i}");
        let member = format!("image{i}.jpg");
        writer
            .start_file(&member, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(bytes.as_bytes()).unwrap();
        let asset = f.inv.assets.last_mut().unwrap();
        asset.id = format!("A{}", digest(bytes.as_bytes()));
        asset.copies = vec![library_atlas::model::Occurrence {
            archive: archive.to_string_lossy().into(),
            member,
            index: i,
            bytes: bytes.len() as u64,
        }];
    }
    writer.finish().unwrap();
    f.save();
    let worker = f._dir.path().join("worker.py");
    let model = f._dir.path().join("model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(model.join("config.json"), "{}").unwrap();
    let script=r#"#!/usr/bin/python3
import sys,json
print(json.dumps({'ready':'fixture'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'operation' in r:
  faces=[{'box':[0.1,0.1,0.3,0.3],'detection_confidence':1.,'embedding':[1.]+[0.]*127,'thumbnail':''}] if FACES else []
  out={'faces':faces,'ocr':[]}
 elif 'measure' in r: out={'measurements':[{'id':x['id'],'input_tokens':100} for x in r['measure']]}
 else:
  body={'medium':'photograph','layout':'single_scene','visible':[{'subject':'scene','detail':'Office desks and computers in a workspace','face_id':None}],'documentary':[],'uncertainties':[],'scene_context':{'settings':[{'kind':'office_workspace','support':'clear','visible_refs':[0],'ocr_refs':[]}]}}
  out={'results':[{'id':x['id'],'error':'fixture failure'} if FAIL else {'id':x['id'],'body':body} for x in r['batch']]}
 print(json.dumps(out),flush=True)
"#.replace("FACES",if with_faces {"True"}else{"False"}).replace("FAIL",if fail_images {"True"}else{"False"});
    std::fs::write(&worker, script).unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = visual::Config {
        version: "fixture".into(),
        contract: "fixture".into(),
        model_digest: digest(
            &serde_json::to_vec(&visual::fingerprint_model(&model).unwrap()).unwrap(),
        ),
        worker_digest: digest(&std::fs::read(&worker).unwrap()),
        sample: "untouched".into(),
        max_tokens: 1200,
        max_seconds: 100,
        max_repairs: 1,
        max_batch_width: 1,
        max_alignment_tokens: 32,
        max_input_tokens: 8192,
        mode: "fixture".into(),
    };
    f.s.set("visual_config", &serde_json::to_string(&config).unwrap())
        .unwrap();
    (f, worker, model)
}

#[cfg(unix)]
#[test]
fn adaptive_images_wait_for_native_results_and_stop_when_settings_are_solved() {
    let (f, worker, model) = run_fixture(false, false);
    let pre = discovery::preview(&f.s).unwrap();
    assert!(pre.visual_ids.is_empty());
    let result = discovery::run(&f.s, &worker, &worker, &model, |_| {}).unwrap();
    // The place is clarified by two dates. The companion question stays open:
    // no detected faces must not prevent useful empty-workplace observations.
    assert_eq!(result["native_done"], 20);
    assert_eq!(result["image_done"], 2);
    assert_eq!(result["tranches"], 1);
    assert_eq!(result["state"], "complete_with_gaps");
    assert_eq!(result["unresolved_questions"], 1);
    let before: i64 =
        f.s.snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM runtime_ledger", [], |r| r.get(0))
            .unwrap();
    assert_eq!(
        result,
        discovery::run(&f.s, &worker, &worker, &model, |_| {}).unwrap()
    );
    assert_eq!(
        before,
        f.s.snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM runtime_ledger", [], |r| r
                .get::<_, i64>(0))
            .unwrap()
    );
    let records = discovery::records(&f.s).unwrap();
    assert_eq!(records.len(), 2);
    let excluded = records.keys().next().unwrap();
    evidence::exclude(&f.s, excluded, true, "fixture exclusion").unwrap();
    let status = discovery::status(&f.s).unwrap();
    assert_eq!(status["image_done"], 1);
    assert_eq!(status["image_excluded"], 1);
    assert_eq!(status["state"], "complete_with_gaps");
    assert_eq!(discovery::records(&f.s).unwrap().len(), 1);
}

#[cfg(unix)]
#[test]
fn failed_adaptive_images_finish_with_gaps_and_frozen_tranches_never_replay() {
    let (f, worker, model) = run_fixture(true, true);
    let result = discovery::run(&f.s, &worker, &worker, &model, |_| {}).unwrap();
    assert_eq!(result["state"], "complete_with_gaps");
    assert_eq!(result["tranches"], 2);
    assert!(result["image_failed"].as_u64().unwrap() > 0);
    assert!(result["image_total"].as_u64().unwrap() <= 12);
    let p = discovery::preview(&f.s).unwrap();
    assert_eq!(
        p.visual_ids.iter().collect::<BTreeSet<_>>().len(),
        p.visual_ids.len()
    );
    let state = f.s.get("context_discovery_tranches_v2").unwrap();
    assert_eq!(
        result,
        discovery::run(&f.s, &worker, &worker, &model, |_| {}).unwrap()
    );
    assert_eq!(f.s.get("context_discovery_tranches_v2").unwrap(), state);
}

#[cfg(unix)]
#[test]
fn native_face_results_unlock_companion_choices_without_changing_primary_sample() {
    let (f, worker, model) = run_fixture(true, false);
    let initial = f.plan(1.);
    f.scout(&initial, false);
    sampling::complete_bootstrap(&f.s).unwrap();
    let expanded = scouting::plan(&f.s).unwrap();
    f.scout(&expanded, false);
    let sample = profile::freeze(&f.s).unwrap();
    let sample_id = f.s.get("visual_sample").unwrap();
    assert_eq!(sample.selected.len(), 1);
    let before = discovery::preview(&f.s).unwrap();
    assert!(before.visual_ids.is_empty());
    assert!(!before.source_ids.contains(&sample.selected[0].asset));
    let result = discovery::run(&f.s, &worker, &worker, &model, |_| {}).unwrap();
    assert!(result["image_done"].as_u64().unwrap() > 2);
    let after = discovery::preview(&f.s).unwrap();
    assert!(!after.visual_ids.contains(&sample.selected[0].asset));
    assert_eq!(f.s.get("visual_sample").unwrap(), sample_id);
    assert_eq!(profile::freeze(&f.s).unwrap().selected.len(), 1);
    assert!(
        scouting::people(&f.s)
            .unwrap()
            .iter()
            .all(|p| p.label.is_none())
    );
}

#[cfg(unix)]
#[test]
fn exhausted_allowance_is_terminal_and_never_restarts_workers_or_inflates_budget() {
    let (f, worker, model) = run_fixture(false, false);
    f.s.seed("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('context2-native',0,1800000,'done','prior bounded work')",[]).unwrap();
    let result = discovery::run(&f.s, &worker, &worker, &model, |_| {}).unwrap();
    assert_eq!(result["state"], "budget_exhausted");
    assert_eq!(result["charged_seconds"], 1800.);
    assert_eq!(result["native_done"], 0);
    assert_eq!(result["image_total"], 0);
    assert_eq!(
        result,
        discovery::run(&f.s, &worker, &worker, &model, |_| {}).unwrap()
    );
    assert_eq!(
        f.s.snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM runtime_ledger", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[cfg(unix)]
#[test]
fn conflicting_settings_keep_the_place_question_open() {
    let (f, _, _) = run_fixture(false, false);
    let context = library_atlas::grounding::context(&[], &json!({"ocr":[]}));
    for (asset, kind) in f
        .inv
        .assets
        .iter()
        .take(2)
        .zip(["office_workspace", "residential_interior"])
    {
        let body = json!({"medium":"photograph","layout":"single_scene","visible":[{"subject":"scene","detail":"Furniture in a room","face_id":null}],"documentary":[],"uncertainties":[],"scene_context":{"settings":[{"kind":kind,"support":"clear","visible_refs":[0],"ocr_refs":[]}]}});
        let grounded = workflow::validate_observation(&f.s, &body, &context).unwrap();
        f.s.seed("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,?,?)",rusqlite::params![asset.id,asset.id,context.to_string(),serde_json::to_string(&grounded).unwrap()]).unwrap();
    }
    let plan = discovery::preview(&f.s).unwrap();
    assert_eq!(plan.adaptive.unwrap()["questions"], 2);
}

#[cfg(unix)]
#[test]
fn completion_context_retries_each_failed_image_once_and_then_settles() {
    let (f, worker, model) = run_fixture_policy(true, true, true);
    let result = discovery::run(&f.s, &worker, &worker, &model, |_| {}).unwrap();
    assert_eq!(result["state"], "complete_with_gaps");
    assert_eq!(result["max_visual_requests"], 24);
    let (jobs,attempts,min,max):(i64,i64,i64,i64)=f.s.snapshot().unwrap().query_row("SELECT count(*),sum(attempts),min(attempts),max(attempts) FROM visual_jobs WHERE phase='context-observe-v2'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert!(jobs > 0 && jobs <= 12);
    assert_eq!(attempts, jobs * 2);
    assert_eq!((min, max), (2, 2));
    assert_eq!(
        discovery::run(&f.s, &worker, &worker, &model, |_| {}).unwrap(),
        result
    );
}
