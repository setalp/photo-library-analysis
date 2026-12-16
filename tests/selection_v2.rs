mod support;
use support::FixtureStore;

use library_atlas::{
    evidence_units,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, Occurrence, digest},
    profile, sampling, scouting,
    store::Store,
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
    // A small random reserve (5%); the rest of the sample is chosen.
    assert_eq!(initial.reserve.len(), 1);
    assert!(sampling::complete_bootstrap(&f.s).is_err());
    f.scout(&initial, true);
    assert!(
        scouting::people(&f.s)
            .unwrap()
            .iter()
            .all(|p| p.label.is_none())
    );
    let expanded = sampling::complete_bootstrap(&f.s).unwrap();
    // Faces: ten times the 1% sample (100), but at least half of this small
    // library (500). Text: 5% of the library.
    assert_eq!(expanded["face_cap"], 500);
    let final_plan = scouting::plan(&f.s).unwrap();
    assert_eq!((final_plan.faces.len(), final_plan.ocr.len()), (500, 50));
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
    // A bootstrap saved by the previous build (same format, older version
    // label) still completes, so a stopped run can be resumed.
    let saved = f.s.get("native_bootstrap_plan").unwrap().unwrap();
    let mut legacy: serde_json::Value = serde_json::from_str(&saved).unwrap();
    legacy["version"] = serde_json::json!("atlas-native-bootstrap-4");
    f.s.set("native_bootstrap_plan", &legacy.to_string())
        .unwrap();
    sampling::complete_bootstrap(&f.s).unwrap();

    let final_plan = scouting::plan(&f.s).unwrap();
    // Faces on half of this small library; text unchanged.
    assert_eq!((final_plan.faces.len(), final_plan.ocr.len()), (97, 16));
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
    let first = f.plan(2.);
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
    // Ten times the sample: within the floor and ceiling here.
    assert_eq!(
        final_plan.faces.len(),
        (first.target * 10)
            .max(first.eligible.div_ceil(2))
            .min(first.eligible)
    );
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
    // The social and travel days are covered moment by moment: each of their
    // four distinct moments (photos 5 or more minutes apart) is scanned.
    for day in [anchor.capture_day.as_deref().unwrap(), "2022-04-14"] {
        let mut picks = moments[day].clone();
        picks.sort_unstable();
        picks.dedup_by(|later, earlier| *later - *earlier < 5);
        assert_eq!(picks.len(), 4, "{day}: {:?}", moments[day]);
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
            support::exclude(&f.s, source, true);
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
fn named_documents_are_read_beyond_the_cap_and_never_sent_to_the_photo_model() {
    let mut f = Fixture::new();
    for i in 0..1000 {
        let id = f.add(
            &format!("2020-{:02}-{:02}", 1 + i % 12, 1 + (i / 12) % 28),
            None,
        );
        if i % 25 == 0 {
            let asset = f.inv.assets.iter_mut().find(|a| a.id == id).unwrap();
            asset.metadata.add("takeout", "album", "Documents");
        }
    }
    f.save();
    let named: BTreeSet<_> = f
        .inv
        .assets
        .iter()
        .filter(|a| !a.metadata.values.is_empty())
        .map(|a| a.id.clone())
        .collect();
    assert_eq!(named.len(), 40);
    // The first tranche already holds more than the frozen cap of 20.
    let initial = f.plan(1.);
    assert_eq!(initial.target, 10);
    assert!(initial.ocr.len() > 20 && initial.ocr.len() <= 10 + 40);
    assert!(named.iter().all(|id| initial.ocr.contains(id)));
    f.scout(&initial, true);
    let expanded = sampling::complete_bootstrap(&f.s).unwrap();
    assert_eq!(expanded["ocr_cap"], 50);
    let plan = scouting::plan(&f.s).unwrap();
    assert!(initial.ocr.iter().all(|id| plan.ocr.contains(id)));
    // Named documents count against one allowance across both tranches.
    assert_eq!(plan.ocr.len(), initial.ocr.len());
    f.scout(&plan, true);
    for id in &named {
        f.native(
            id,
            "ocr",
            json!({"ocr":[{"text":"Certificate of completion awarded to the holder"}]}),
        );
    }
    // Documents are read by the text step from the text scan; none is sent
    // to the photo model on top of the share.
    let sample = profile::freeze(&f.s).unwrap();
    assert!(
        sample
            .selected
            .iter()
            .all(|s| s.reason != "document-always")
    );
    assert_eq!(sample.target, 10);
    let larger = library_atlas::expansion::plan(&f.s, 2.).unwrap();
    assert_eq!(larger.target, 20);
    assert_eq!(larger.allocation["added_count"], 10);
    assert_eq!(larger.reserve.len(), 1);
    assert!(library_atlas::expansion::plan(&f.s, 1.2).is_ok());
}

#[test]
fn second_animal_tranche_follows_up_the_dates_of_first_sightings_within_a_bound() {
    let mut f = Fixture::new();
    // One hundred fictional dates, eight distinct hours each.
    for day in 0..100 {
        let date = format!("2021-{:02}-{:02}", day / 25 + 1, day % 25 + 1);
        for minute in 0..8 {
            f.add(&date, None);
            f.inv.assets.last_mut().unwrap().capture_utc = Some(format!("{date}T1{minute}:00:00Z"));
        }
    }
    f.save();
    f.s.set("fresh_pipeline",&json!({"version":library_atlas::workflow::pipeline::RUN_VERSION,"archives":[],"percent":1.0,"native_digest":"","inference_digest":"","model_digest":"","requested_max_seconds":null,"visual_max_seconds":null,"forecast":{},"stage":"freeze","state":"running","started_ms":0,"updated_ms":0,"completed":["face_review"],"outcomes":{},"error":null,"recoveries":[]}).to_string()).unwrap();
    let first = f.plan(1.);
    assert!(!first.animals.is_empty());
    f.scout(&first, false);
    let sighting = first.animals[0].clone();
    let animal = |rows: Value| json!({"schema_version":"animal-detections-1","coordinate_space":"normalized-oriented-top-left","width":2000,"height":1500,"detector_version":"fixture-animal","animals":rows});
    for source in &first.animals {
        let rows = if *source == sighting {
            json!([{"box":[0.1,0.2,0.4,0.5],"species_candidates":[{"species":"dog","score":0.9}],"detection_confidence":0.9,"scene_status":"unknown","individual_identity":"unavailable","thumbnail":""}])
        } else {
            json!([])
        };
        f.native(source, "animals", animal(rows));
    }
    let result = sampling::complete_bootstrap(&f.s).unwrap();
    let plan = scouting::plan(&f.s).unwrap();
    let face_cap = plan.faces.len();
    assert_eq!(result["animal_cap"], face_cap + face_cap / 20);
    assert!(plan.animals.len() <= face_cap + face_cap / 20);
    assert_eq!(&plan.animals[..face_cap], &plan.faces[..]);
    let day_of = |id: &String| {
        f.inv
            .assets
            .iter()
            .find(|a| &a.id == id)
            .unwrap()
            .capture_day
            .clone()
    };
    let follow_up = &plan.animals[face_cap..];
    let unprobed_that_day = f
        .inv
        .assets
        .iter()
        .filter(|a| a.capture_day == day_of(&sighting) && !plan.faces.contains(&a.id))
        .count();
    assert!(!follow_up.is_empty());
    assert_eq!(follow_up.len(), unprobed_that_day.min(6));
    assert!(follow_up.iter().all(|id| day_of(id) == day_of(&sighting)));
    assert_eq!(
        follow_up.iter().collect::<BTreeSet<_>>().len(),
        follow_up.len()
    );
}
