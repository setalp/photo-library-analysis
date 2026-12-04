mod support;
use support::FixtureStore;

use library_atlas::{
    connected::{self, discovery},
    evidence,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, digest},
    scouting,
    store::Store,
    visual,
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
    fn add(
        &mut self,
        day: &str,
        gps: Option<[f64; 2]>,
        scene: Option<(&str, &str)>,
        people: &[usize],
    ) -> String {
        let id = digest(format!("{day}/{gps:?}/{}", self.inv.assets.len()).as_bytes());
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
        if !people.is_empty() {
            let faces:Vec<_>=people.iter().enumerate().map(|(i,p)|{let mut v=vec![0.;128];v[*p]=1.;json!({"box":[i as f64*0.2,0.1,0.1,0.2],"detection_confidence":1.,"embedding":v,"thumbnail":""})}).collect();
            self.s
                .seed(
                    "INSERT INTO observations VALUES(?,?,'faces','fixture','done',?,NULL,1)",
                    rusqlite::params![format!("face-{id}"), id, json!({"faces":faces}).to_string()],
                )
                .unwrap();
        }
        if let Some((layout, detail)) = scene {
            let kind = if detail.contains("college") {
                Some("campus")
            } else if detail.contains("classroom") {
                Some("classroom")
            } else if detail.contains("office") {
                Some("office_workspace")
            } else if detail.contains("living room") || detail.contains("at home") {
                Some("residential_interior")
            } else if detail.contains("restaurant") {
                Some("hospitality")
            } else {
                None
            };
            let settings = kind
                .filter(|_| layout == "single_scene")
                .into_iter()
                .map(|kind| json!({"kind":kind,"support":"clear","visible_refs":[0],"ocr_refs":[]}))
                .collect::<Vec<_>>();
            let body = json!({"observation":{"medium":"photograph","layout":layout,"visible":[{"subject":"scene","detail":detail,"face_id":null}],"documentary":[],"uncertainties":[],"scene_context":{"settings":settings}},"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"fixture","native_fields":[]});
            self.s.seed("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,'{}',?)",rusqlite::params![id,id,body.to_string()]).unwrap();
        }
        id
    }
    fn save(&mut self) {
        self.inv.snapshot = format!("fixture-{}", self.inv.assets.len());
        self.s
            .seed(
                "INSERT OR REPLACE INTO snapshots VALUES(?,?)",
                rusqlite::params![self.inv.snapshot, serde_json::to_string(&self.inv).unwrap()],
            )
            .unwrap();
        self.s.set("inventory", &self.inv.snapshot).unwrap();
    }
    fn names(&self) -> Vec<String> {
        let p = scouting::people(&self.s).unwrap();
        let mut ids = vec![String::new(); p.len()];
        for person in p {
            let index = person.faces[0]
                .embedding
                .iter()
                .position(|x| *x == 1.)
                .unwrap();
            let label = format!("Member {index}");
            scouting::feedback(&self.s, "name", json!({"person":person.id,"label":label})).unwrap();
            if index == 0 {
                scouting::feedback(&self.s, "owner", json!({"person":person.id})).unwrap();
            }
            ids[index] = person.id;
        }
        ids
    }
    fn base(&mut self, year: i32, point: [f64; 2]) {
        for month in 1..=3 {
            for day in 1..=4 {
                self.add(
                    &format!("{year}-{month:02}-{day:02}"),
                    Some(point),
                    None,
                    &[],
                );
            }
        }
    }
}

#[test]
fn published_venue_uses_only_surviving_scene_evidence_without_changing_saved_observations() {
    let mut f = Fixture::new();
    f.s.set(
        "reviewed_pilot",
        library_atlas::workflow::pipeline::REVIEWED_VERSION,
    )
    .unwrap();
    let mut retained = BTreeSet::new();
    let mut saved = Vec::new();
    for (day, first, second, support, references) in [
        (
            "2020-01-01",
            "An outdoor scene at night.",
            "An office workspace contains desks.",
            "clear",
            vec![1],
        ),
        (
            "2020-01-08",
            "An outdoor scene at night.",
            "An office workspace contains monitors.",
            "clear",
            vec![1],
        ),
        (
            "2020-01-15",
            "An office workspace at night.",
            "A blank green wall.",
            "clear",
            vec![0],
        ),
        (
            "2020-01-22",
            "An office workspace at night.",
            "A blank green wall.",
            "suggestive",
            vec![0, 1],
        ),
        (
            "2020-01-29",
            "Not an office workspace at night.",
            "A blank green wall.",
            "negated",
            vec![0],
        ),
    ] {
        let source = f.add(day, Some([19., 73.]), Some(("single_scene", second)), &[]);
        if references == [1] {
            retained.insert(source.clone());
        }
        let raw = json!({
            "medium":"photograph", "layout":"single_scene",
            "visible":[{"subject":"scene","detail":first,"face_id":null},{"subject":"scene","detail":second,"face_id":null}],
            "documentary":[], "uncertainties":[],
            "scene_context":{"settings":[{"kind":"office_workspace","support":support,"visible_refs":references,"ocr_refs":[]}]}
        });
        let grounded =
            library_atlas::grounding::validate(&raw, &json!({"faces":[],"ocr":[]})).unwrap();
        let body = serde_json::to_string(&grounded).unwrap();
        let raw = raw.to_string();
        f.s.seed(
            "UPDATE visual_jobs SET body=?,raw=? WHERE asset=?",
            rusqlite::params![body, raw, source],
        )
        .unwrap();
        saved.push((source, body, raw));
    }
    f.save();

    let profile = connected::build(&f.s).unwrap();
    let venue = profile
        .claims
        .iter()
        .find(|claim| claim.predicate == "venue_period")
        .unwrap();
    let sources: BTreeSet<String> =
        serde_json::from_value(venue.context["scene_sources"]["work"].clone()).unwrap();
    assert_eq!(sources, retained);
    assert_eq!(
        venue.source_ids.iter().collect::<BTreeSet<_>>(),
        saved.iter().map(|(id, _, _)| id).collect()
    );
    let role = venue.context["role_scores"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["role"] == "work")
        .unwrap();
    assert_eq!(role["score"], 4);
    assert_eq!(
        role["negative_dates"], 0,
        "Withheld negative evidence must not contradict retained office evidence"
    );
    assert_eq!(
        venue.best_guess.as_ref().unwrap().label,
        "Likely office / workplace"
    );
    let snapshot = f.s.snapshot().unwrap();
    for (source, body, raw) in saved {
        let persisted: (String, String) = snapshot
            .query_row(
                "SELECT body,raw FROM visual_jobs WHERE asset=?",
                [source],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(persisted, (body, raw));
    }
}

#[test]
fn preserves_all_regions_and_visits_and_recognizes_return_to_former_base() {
    let mut f = Fixture::new();
    f.base(2010, [19., 73.]);
    f.base(2020, [15., 74.]);
    f.add("2020-02-15", Some([19., 73.]), None, &[]);
    f.add("1990-01-01", Some([45., 10.]), None, &[]);
    f.add("2020-08-01", Some([20., 80.]), None, &[]);
    f.save();
    let p = connected::build(&f.s).unwrap();
    assert_eq!(p.coverage["joint_context"]["regions"], 4);
    let visits: Vec<_> = p
        .claims
        .iter()
        .filter(|c| c.context["kind"] == "visit")
        .collect();
    assert_eq!(
        visits.len() as u64,
        p.coverage["joint_context"]["represented_periods"]
            .as_u64()
            .unwrap()
    );
    let covered: BTreeSet<_> = visits
        .iter()
        .flat_map(|c| {
            c.context["destination_source_ids"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
        })
        .collect();
    assert_eq!(covered.len(), f.inv.assets.len());
    assert!(visits.iter().any(|c| c.period.contains("2020-02-15")
        && c.best_guess.as_ref().unwrap().label == "Likely return visit"));
    assert!(visits.iter().any(|c| c.period.contains("1990")
        && c.best_guess.as_ref().unwrap().label.contains("unresolved")));
    assert!(
        visits.iter().any(|c| c.period.contains("2020-08")
            && c.best_guess.as_ref().unwrap().label == "Possible trip")
    );
}
#[test]
fn reviewed_bases_split_inside_a_city_and_only_named_connections_are_built() {
    let mut f = Fixture::new();
    f.s.set(
        "reviewed_pilot",
        library_atlas::workflow::pipeline::REVIEWED_VERSION,
    )
    .unwrap();
    let home = [19.0, 73.0];
    let work = [19.03, 73.0];
    f.base(2020, home);
    f.base(2020, work);
    let first = f.add(
        "2020-03-10",
        Some(home),
        Some(("single_scene", "People at home")),
        &[0, 1, 2],
    );
    let second = f.add(
        "2020-03-11",
        Some(work),
        Some(("single_scene", "People in an office")),
        &[0, 1],
    );
    f.save();
    for person in scouting::people(&f.s)
        .unwrap()
        .into_iter()
        .filter(|p| p.faces[0].embedding[2] != 1.0)
    {
        scouting::feedback(
            &f.s,
            "name",
            json!({"person":person.id,"label":format!("Named {}",person.id)}),
        )
        .unwrap();
    }
    let profile = connected::build(&f.s).unwrap();
    assert_eq!(profile.coverage["joint_context"]["regions"], 1);
    let bases: Vec<_> = profile
        .claims
        .iter()
        .filter(|c| c.context["kind"] == "base")
        .collect();
    assert_eq!(bases.len(), 2);
    assert!(bases.iter().all(|b| b.context["radius_km"] == 2));
    assert!(
        bases
            .iter()
            .all(|b| b.source_ids.contains(&first) != b.source_ids.contains(&second))
    );
    let pairs: Vec<_> = profile
        .claims
        .iter()
        .filter(|c| c.domain == "relationships")
        .collect();
    assert!(!pairs.is_empty());
    assert!(pairs.iter().all(|c| c.subjects.iter().all(|id| {
        profile
            .entities
            .iter()
            .any(|e| &e.id == id && e.label.starts_with("Named "))
    })));
}

#[test]
fn celebrations_without_names_survive_and_same_place_photos_group() {
    let mut f = Fixture::new();
    f.s.set(
        "reviewed_pilot",
        library_atlas::workflow::pipeline::REVIEWED_VERSION,
    )
    .unwrap();
    let first = f.add(
        "2024-10-03",
        Some([19., 73.]),
        Some(("single_scene", "Birthday party with a cake")),
        &[],
    );
    let second = f.add(
        "2024-10-03",
        Some([19.0001, 73.]),
        Some(("single_scene", "Blowing out candles")),
        &[],
    );
    let unrelated = f.add(
        "2024-10-03",
        Some([19.04, 73.]),
        Some(("single_scene", "Birthday party")),
        &[],
    );
    f.add(
        "2024-10-03",
        Some([19., 73.]),
        Some(("single_scene", "A birthday party shown on the screen")),
        &[],
    );
    let greeting = f.add("2024-10-06", None, None, &[]);
    let body = json!({"ocr":[{"text":"Happy anniversary on 5 October","confidence":0.98,"box":[0.1,0.1,0.6,0.1]}]});
    f.s.seed(
        "INSERT INTO observations VALUES(?,?,'ocr','fixture','done',?,NULL,1)",
        rusqlite::params![format!("text-{greeting}"), greeting, body.to_string()],
    )
    .unwrap();
    f.save();
    let profile = connected::build(&f.s).unwrap();
    let events: Vec<_> = profile
        .claims
        .iter()
        .filter(|claim| claim.domain == "important_dates")
        .collect();
    assert_eq!(events.len(), 3);
    assert!(
        events
            .iter()
            .all(|claim| claim.subjects.is_empty() && claim.context["stated_date"].is_null())
    );
    assert!(
        events
            .iter()
            .any(|claim| claim.source_ids.contains(&first) && claim.source_ids.contains(&second))
    );
    assert!(
        events
            .iter()
            .any(|claim| claim.source_ids == [unrelated.clone()])
    );
    assert!(
        events
            .iter()
            .any(|c| c.context["stated_month_day"] == "05 October"
                && c.context["observed_date"] == "2024-10-06")
    );
}

#[test]
fn separates_nearby_venues_and_does_not_move_old_scene_evidence_to_a_new_period() {
    let mut f = Fixture::new();
    for day in ["2010-01-01", "2010-02-01"] {
        f.add(
            day,
            Some([19., 73.]),
            Some(("single_scene", "A school classroom")),
            &[],
        );
    }
    for day in ["2020-01-01", "2020-02-01"] {
        f.add(
            day,
            Some([19., 73.]),
            Some(("single_scene", "An office meeting room")),
            &[],
        );
        f.add(
            day,
            Some([19.01, 73.]),
            Some(("single_scene", "A living room")),
            &[],
        );
    }
    f.save();
    let p = connected::build(&f.s).unwrap();
    assert_eq!(p.coverage["joint_context"]["regions"], 1);
    let venues: Vec<_> = p.claims.iter().filter(|c| c.domain == "venues").collect();
    assert_eq!(venues.len(), 3);
    let old = venues
        .iter()
        .find(|c| c.period.starts_with("2010"))
        .unwrap();
    assert_eq!(old.best_guess.as_ref().unwrap().label, "Likely school");
    assert!(venues.iter().any(|c| c.period.starts_with("2020")
        && c.best_guess.as_ref().unwrap().label == "Likely office / workplace"));
    assert!(
        venues
            .iter()
            .any(|c| c.best_guess.as_ref().unwrap().label == "Likely home / residential place")
    );
}
#[test]
fn companions_are_destination_people_not_base_bookends_or_collages() {
    let mut f = Fixture::new();
    f.base(2020, [19., 73.]);
    let together = f.add(
        "2020-02-15",
        Some([15., 74.]),
        Some(("single_scene", "People at a beach")),
        &[0, 1],
    );
    f.add(
        "2020-02-16",
        Some([15., 74.]),
        Some(("collage", "A collage of people")),
        &[2],
    );
    f.add(
        "2020-02-17",
        Some([15., 74.]),
        Some(("single_scene", "People outdoors")),
        &[3],
    );
    f.add(
        "2020-02-04",
        Some([19., 73.]),
        Some(("single_scene", "People in a living room")),
        &[4],
    );
    f.save();
    let ids = f.names();
    let p = connected::build(&f.s).unwrap();
    let trip = p
        .claims
        .iter()
        .find(|c| c.predicate == "trip_candidate")
        .unwrap();
    let people = trip.context["people"].as_array().unwrap();
    let mate = people.iter().find(|p| p["person"] == ids[1]).unwrap();
    assert_eq!(mate["with_owner_source_ids"], json!([together]));
    assert!(
        !people
            .iter()
            .any(|p| p["person"] == ids[2] || p["person"] == ids[4])
    );
    let separate = people.iter().find(|p| p["person"] == ids[3]).unwrap();
    assert_eq!(separate["method"], "Photographed during this visit");
    assert!(
        separate["with_owner_source_ids"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    f.s.set(
        "reviewed_pilot",
        library_atlas::workflow::pipeline::REVIEWED_VERSION,
    )
    .unwrap();
    let sample = json!({
        "version":"fixture", "snapshot":f.inv.snapshot, "candidate_plan":"fixture", "evidence_revision":"fixture",
        "target":f.inv.assets.len(), "selected":f.inv.assets.iter().map(|a|json!({"asset":a.id,"reason":"fixture"})).collect::<Vec<_>>(),
        "quota":[], "cap_relaxed":false,"validation":"fixture"
    }).to_string();
    let sample_id = digest(sample.as_bytes());
    f.s.seed(
        "INSERT INTO samples VALUES(?,?,?)",
        rusqlite::params![sample_id, f.inv.snapshot, sample],
    )
    .unwrap();
    f.s.set("visual_sample", &sample_id).unwrap();
    let packets = library_atlas::reconcile::make_packets(&f.s).unwrap();
    let visit = packets
        .iter()
        .find(|p| p.focus.contains("destination") && p.assets.contains(&together))
        .unwrap();
    let people = visit.body["person_ids"].as_array().unwrap();
    assert!(people.contains(&json!(ids[0])) && people.contains(&json!(ids[1])));
    assert!(!people.contains(&json!(ids[2])) && !people.contains(&json!(ids[4])));
    let source = visit.assets.iter().position(|s| s == &together).unwrap();
    assert_eq!(
        visit.body["sources"][source]["photographed_people"],
        json!(["Person 1", "Person 2"])
    );
    let request = library_atlas::reconcile::request_for(visit, "fixture", false);
    assert!(!request["prompt"].as_str().unwrap().contains(&ids[1]));
    scouting::feedback(&f.s, "hide", json!({"person":ids[1]})).unwrap();
    let after = connected::build(&f.s).unwrap();
    assert!(!serde_json::to_string(&after).unwrap().contains(&ids[1]));
}
#[test]
fn school_work_and_social_roles_retain_history_and_copy_links_do_not_add_support() {
    let mut f = Fixture::new();
    let mut sources = vec![];
    for day in ["2010-01-01", "2010-02-01"] {
        sources.push(f.add(
            day,
            Some([19., 73.]),
            Some(("single_scene", "A college classroom")),
            &[0, 1],
        ));
    }
    for day in ["2020-01-01", "2020-02-01"] {
        f.add(
            day,
            Some([19.01, 73.]),
            Some(("single_scene", "An office meeting room")),
            &[0, 1],
        );
    }
    for day in ["2020-03-01", "2020-04-01"] {
        f.add(
            day,
            Some([19.02, 73.]),
            Some(("single_scene", "People dining at a restaurant")),
            &[0, 1],
        );
    }
    f.save();
    f.names();
    let p = connected::build(&f.s).unwrap();
    let c = p
        .claims
        .iter()
        .find(|c| c.predicate == "contextual_relationship")
        .unwrap();
    assert_eq!(
        c.best_guess.as_ref().unwrap().label,
        "Likely college and work connection"
    );
    assert!(
        c.context["roles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["role"] == "college" && r["period"].as_str().unwrap().starts_with("2010"))
    );
    evidence::link(
        &f.s,
        &sources[0],
        &sources[1],
        "capture",
        "same source copied with another date",
        true,
    )
    .unwrap();
    let p = connected::build(&f.s).unwrap();
    let c = p
        .claims
        .iter()
        .find(|c| c.predicate == "contextual_relationship")
        .unwrap();
    let college = c.context["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["role"] == "college")
        .unwrap();
    assert_eq!(college["days"], 1);
}
#[test]
fn explicit_relationships_are_directional_undoable_and_follow_membership() {
    let mut f = Fixture::new();
    f.add(
        "2020-01-01",
        None,
        Some(("single_scene", "People together")),
        &[0, 1, 2],
    );
    f.save();
    let ids = f.names();
    connected::review(
        &f.s,
        "relationship",
        &json!({"left":ids[0],"right":ids[1],"role":"parent"}),
    )
    .unwrap();
    connected::review(
        &f.s,
        "relationship",
        &json!({"left":ids[1],"right":ids[2],"role":"parent"}),
    )
    .unwrap();
    let p = connected::build(&f.s).unwrap();
    let derived = p
        .claims
        .iter()
        .find(|c| c.predicate == "participant_chain_grandparent")
        .unwrap();
    assert_eq!(derived.subjects, vec![ids[0].clone(), ids[2].clone()]);
    assert_eq!(derived.context["review_dependencies"], json!([1, 2]));
    scouting::feedback(
        &f.s,
        "name",
        json!({"person":ids[0],"label":"Renamed person"}),
    )
    .unwrap();
    assert!(
        connected::build(&f.s)
            .unwrap()
            .claims
            .iter()
            .any(|c| c.predicate == "participant_chain_grandparent"
                && c.detail.contains("Renamed person"))
    );
    connected::review(&f.s, "undo", &json!({})).unwrap();
    assert!(
        !connected::build(&f.s)
            .unwrap()
            .claims
            .iter()
            .any(|c| c.predicate == "participant_chain_grandparent")
    );
    scouting::feedback(&f.s, "hide", json!({"person":ids[0]})).unwrap();
    assert!(
        !connected::build(&f.s)
            .unwrap()
            .claims
            .iter()
            .any(|c| c.predicate.starts_with("participant_"))
    );
}
#[test]
fn place_feedback_is_historical_and_complete_export_is_immutable() {
    let mut f = Fixture::new();
    for year in [2010, 2020] {
        for month in [1, 2] {
            f.add(
                &format!("{year}-{month:02}-01"),
                Some([19., 73.]),
                None,
                &[],
            );
        }
    }
    f.save();
    let p = connected::build(&f.s).unwrap();
    let c = p
        .claims
        .iter()
        .find(|c| c.domain == "venues" && c.period.starts_with("2010"))
        .unwrap();
    connected::review(
        &f.s,
        "place_role",
        &json!({"claim":c.id,"basis":c.basis,"role":"college"}),
    )
    .unwrap();
    let p = connected::build(&f.s).unwrap();
    assert!(p.claims.iter().any(|c| c.domain == "venues"
        && c.period.starts_with("2010")
        && c.status == "participant-confirmed"));
    assert!(
        p.claims
            .iter()
            .filter(|c| c.domain == "venues" && c.period.starts_with("2020"))
            .all(|c| c.status != "participant-confirmed")
    );
    let m = connected::export(&f.s).unwrap();
    let path = f.s.root.join(m["complete_file"].as_str().unwrap());
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(digest(&bytes), m["complete_sha256"]);
    assert_eq!(
        String::from_utf8(bytes.clone())
            .unwrap()
            .matches("\n## ")
            .count(),
        p.claims.len()
    );
    connected::review(&f.s, "undo", &json!({})).unwrap();
    connected::export(&f.s).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}
#[test]
fn targeted_plan_is_bounded_diverse_and_does_not_change_original_selection() {
    let mut f = Fixture::new();
    for i in 0..80 {
        f.add(
            &format!("2020-{:02}-{:02}", i / 28 + 1, i % 28 + 1),
            Some([10. + i as f64 * 0.6, 73.]),
            None,
            &[],
        );
    }
    f.save();
    let plan = discovery::preview(&f.s).unwrap();
    assert!(plan.source_ids.len() <= 60);
    assert!(plan.visual_ids.is_empty());
    assert_eq!(plan.max_visual_requests, 12);
    assert_eq!(plan.max_seconds, 1800);
    assert_eq!(
        plan.source_ids.iter().collect::<BTreeSet<_>>().len(),
        plan.source_ids.len()
    );
    assert!(f.s.get("context_discovery_plan_v2").unwrap().is_none());
    assert!(f.s.get("visual_config").unwrap().is_none());
}

#[test]
fn keeps_nearby_visits_and_long_stays_and_does_not_make_a_base_from_copies() {
    let mut f = Fixture::new();
    f.base(2020, [19., 73.]);
    f.add("2020-02-15", Some([19.6, 73.]), None, &[]);
    for day in [
        "2020-04-01",
        "2020-04-11",
        "2020-04-21",
        "2020-05-01",
        "2020-05-11",
    ] {
        f.add(day, Some([25., 80.]), None, &[]);
    }
    f.save();
    let p = connected::build(&f.s).unwrap();
    assert!(p.claims.iter().any(|c| {
        c.best_guess
            .as_ref()
            .is_some_and(|g| g.label == "Likely nearby trip / outing")
    }));
    assert!(p.claims.iter().any(|c| {
        c.best_guess
            .as_ref()
            .is_some_and(|g| g.label == "Possible extended stay or move")
    }));
    let root = f.inv.assets[0].id.clone();
    for a in &f.inv.assets[1..12] {
        evidence::link(
            &f.s,
            &root,
            &a.id,
            "capture",
            "same original with changed metadata",
            true,
        )
        .unwrap();
    }
    assert_eq!(
        connected::build(&f.s).unwrap().coverage["joint_context"]["base_periods"],
        0
    );
}

#[test]
fn non_gps_associations_need_shared_source_context_and_an_unambiguous_day() {
    let mut f = Fixture::new();
    f.base(2020, [19., 73.]);
    let destination = f.add(
        "2020-02-15",
        Some([15., 74.]),
        Some(("single_scene", "People outdoors")),
        &[0],
    );
    let extra = f.add(
        "2020-02-15",
        None,
        Some(("single_scene", "People near a table")),
        &[0, 1],
    );
    for a in f
        .inv
        .assets
        .iter_mut()
        .filter(|a| a.id == destination || a.id == extra)
    {
        a.capture_utc = Some("2020-02-15T12:30:00Z".into());
        a.copies = vec![library_atlas::model::Occurrence {
            archive: "same-archive.zip".into(),
            member: a.id.clone(),
            index: 0,
            bytes: 0,
        }];
    }
    f.save();
    let ids = f.names();
    let p = connected::build(&f.s).unwrap();
    let visit = p
        .claims
        .iter()
        .find(|c| {
            c.context["destination_source_ids"]
                .as_array()
                .is_some_and(|ids| ids.contains(&json!(destination)))
        })
        .unwrap();
    assert_eq!(visit.context["associated_source_ids"], json!([extra]));
    let person = visit.context["people"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["person"] == ids[1])
        .unwrap();
    assert_eq!(person["method"], "Possible same-day association");
    assert!(
        person["with_owner_source_ids"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    f.add(
        "2020-02-15",
        Some([40., 10.]),
        Some(("single_scene", "A beach")),
        &[],
    );
    f.inv.assets.last_mut().unwrap().capture_utc = Some("2020-02-15T13:00:00Z".into());
    f.save();
    let p = connected::build(&f.s).unwrap();
    let visit = p
        .claims
        .iter()
        .find(|c| {
            c.context["destination_source_ids"]
                .as_array()
                .is_some_and(|ids| ids.contains(&json!(destination)))
        })
        .unwrap();
    assert!(
        visit.context["associated_source_ids"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
#[test]
fn explicitly_printed_family_fields_remain_unassigned_document_statements() {
    let mut f = Fixture::new();
    let source = f.add("2020-01-01", None, None, &[0, 1]);
    f.save();
    f.names();
    f.s.seed("INSERT INTO observations VALUES('ocr',?,'ocr','fixture','done',?,NULL,1)",rusqlite::params![source,json!({"ocr":[{"text":"Name: Member 0","confidence":1.},{"text":"Father's name: Member 1","confidence":1.}]}).to_string()]).unwrap();
    let p = connected::build(&f.s).unwrap();
    let c = p
        .claims
        .iter()
        .find(|c| c.predicate == "relationship")
        .unwrap();
    assert_eq!(c.status, "source-stated");
    assert!(c.subjects.iter().all(|s| {
        p.entities
            .iter()
            .any(|e| e.id == *s && e.kind == "document_subject")
    }));
}

#[test]
fn participant_place_and_relationship_anchors_help_without_circular_model_support() {
    let mut f = Fixture::new();
    f.add(
        "2020-01-01",
        Some([19., 73.]),
        Some(("single_scene", "An office meeting room")),
        &[0, 1],
    );
    f.add(
        "2020-02-01",
        Some([19., 73.]),
        Some(("single_scene", "People near a table")),
        &[0, 1],
    );
    f.save();
    let ids = f.names();
    let before = connected::build(&f.s).unwrap();
    let venue = before.claims.iter().find(|c| c.domain == "venues").unwrap();
    assert_eq!(venue.context["participant_context"], json!([]));
    assert_eq!(venue.context["roles"][0]["days"], 1);
    connected::review(
        &f.s,
        "relationship",
        &json!({"left":ids[0],"right":ids[1],"role":"colleague"}),
    )
    .unwrap();
    let after = connected::build(&f.s).unwrap();
    let venue = after.claims.iter().find(|c| c.domain == "venues").unwrap();
    assert_eq!(
        venue.best_guess.as_ref().unwrap().label,
        "Possible office / workplace"
    );
    assert_eq!(venue.context["roles"][0]["days"], 1);
    assert_eq!(venue.context["participant_context"][0]["review_seq"], 1);
    connected::review(&f.s, "undo", &json!({})).unwrap();
    let p = connected::build(&f.s).unwrap();
    let venue = p.claims.iter().find(|c| c.domain == "venues").unwrap();
    connected::review(
        &f.s,
        "place_role",
        &json!({"claim":venue.id,"basis":venue.basis,"role":"college"}),
    )
    .unwrap();
    let p = connected::build(&f.s).unwrap();
    let relation = p
        .claims
        .iter()
        .find(|c| c.predicate == "contextual_relationship")
        .unwrap();
    assert_eq!(
        relation.best_guess.as_ref().unwrap().label,
        "Likely college and work connection"
    );
    assert!(
        relation.context["roles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["participant_place_review"] == 3)
    );
}

#[cfg(unix)]
#[test]
fn native_context_probes_preserve_originals_and_resume_without_new_calls() {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    let mut f = Fixture::new();
    library_atlas::execution::initialize(&f.s, None).unwrap();
    f.add("2010-01-01", None, Some(("single_scene", "A tree")), &[]);
    f.add("2020-01-01", Some([19., 73.]), None, &[]);
    let bytes = b"fictional image for a protocol fixture";
    let source = format!("A{}", digest(bytes));
    let archive = f._dir.path().join("fixture.zip");
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    writer
        .start_file("image.jpg", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap();
    let a = f.inv.assets.last_mut().unwrap();
    a.id = source.clone();
    a.copies = vec![library_atlas::model::Occurrence {
        archive: archive.to_string_lossy().into_owned(),
        member: "image.jpg".into(),
        index: 0,
        bytes: bytes.len() as u64,
    }];
    f.save();
    let worker = f._dir.path().join("worker.py");
    let model = f._dir.path().join("model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(model.join("config.json"), "{}").unwrap();
    std::fs::write(&worker,r#"#!/usr/bin/python3
import sys,json
print(json.dumps({'ready':'fixture'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'operation' in r: out={'faces':[],'ocr':[]}
 elif 'measure' in r: out={'measurements':[{'id':x['id'],'input_tokens':100} for x in r['measure']]}
 else: out={'results':[{'id':x['id'],'body':{'medium':'photograph','layout':'single_scene','visible':[{'subject':'scene','detail':'A wooden table outdoors','face_id':None}],'documentary':[],'uncertainties':[],'scene_context':{'settings':[]}}} for x in r['batch']]}
 print(json.dumps(out),flush=True)
"#).unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = visual::Config {
        version: "fixture".into(),
        contract: "fixture".into(),
        model_digest: digest(
            &serde_json::to_vec(&visual::fingerprint_model(&model).unwrap()).unwrap(),
        ),
        worker_digest: digest(&std::fs::read(&worker).unwrap()),
        sample: "untouched-sample".into(),
        max_tokens: 1200,
        max_seconds: 100,
        max_repairs: 1,
        max_batch_width: 1,
        max_alignment_tokens: 32,
        max_input_tokens: 8192,
        mode: "fixture".into(),
    };
    let config = serde_json::to_string(&config).unwrap();
    f.s.set("visual_config", &config).unwrap();
    f.s.set("scout_version", "fixture").unwrap();
    let before: Vec<_> =
        f.s.snapshot()
            .unwrap()
            .prepare("SELECT id,body,attempts FROM visual_jobs WHERE phase='observe'")
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
    assert!(
        library_atlas::workflow::finish(
            &f.s,
            &f._dir.path().join("missing-worker"),
            &worker,
            &model,
            |_| {}
        )
        .is_err()
    );
    assert_eq!(
        library_atlas::workflow::status(&f.s).unwrap()["checkpoint"]["stage"],
        "context"
    );
    let finished = library_atlas::workflow::finish(&f.s, &worker, &worker, &model, |_| {}).unwrap();
    assert_eq!(finished["state"], "complete", "{}", finished["discovery"]);
    assert_eq!(finished["extraction"]["state"], "complete");
    assert!(f.s.root.join("connected-profile.md").exists());
    let result = finished["discovery"].clone();
    assert_eq!(result["state"], "complete");
    assert_eq!(result["image_done"], 0);
    assert_eq!(result["native_done"], 2);
    assert!(discovery::records(&f.s).unwrap().is_empty());
    assert_eq!(visual::records(&f.s).unwrap().len(), 1);
    assert_eq!(f.s.get("visual_config").unwrap().unwrap(), config);
    let ledgers: i64 =
        f.s.snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM runtime_ledger", [], |r| r.get(0))
            .unwrap();
    let resumed = library_atlas::workflow::finish(&f.s, &worker, &worker, &model, |_| {}).unwrap();
    assert_eq!(resumed["state"], "complete");
    assert_eq!(result, resumed["discovery"]);
    assert_eq!(
        f.s.snapshot()
            .unwrap()
            .query_row("SELECT count(*) FROM runtime_ledger", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        ledgers
    );
    let after: Vec<_> =
        f.s.snapshot()
            .unwrap()
            .prepare("SELECT id,body,attempts FROM visual_jobs WHERE phase='observe'")
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
    assert_eq!(before, after);
    evidence::exclude(&f.s, &source, true, "fixture").unwrap();
    assert!(discovery::records(&f.s).unwrap().is_empty());
}
