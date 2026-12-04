mod support;
use support::FixtureStore;

use library_atlas::{
    connected, grounding,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, digest},
    scouting,
    store::Store,
};
use serde_json::json;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    inv: Inventory,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();

        let inv = Inventory {
            format: FORMAT.into(),
            run_id: store.run_id.clone(),
            snapshot: "fixture".into(),
            complete: true,
            coverage: Coverage::default(),
            assets: vec![],
            issues: vec![],
        };
        Self {
            _dir: dir,
            store,
            inv,
        }
    }
    fn add(
        &mut self,
        day: &str,
        gps: Option<[f64; 2]>,
        settings: &[(&str, &str)],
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
            self.store
                .seed(
                    "INSERT INTO observations VALUES(?,?,'faces','fixture','done',?,NULL,1)",
                    rusqlite::params![format!("face-{id}"), id, json!({"faces":faces}).to_string()],
                )
                .unwrap();
        }
        let observation = json!({"medium":"photograph","layout":"single_scene","visible":[{"subject":"scene","detail":"Tables, chairs and people in a room","face_id":null}],"documentary":[],"uncertainties":[],"scene_context":{"settings":settings.iter().map(|(kind,support)|json!({"kind":kind,"support":support,"visible_refs":[0],"ocr_refs":[]})).collect::<Vec<_>>()}});
        let grounded = grounding::validate(&observation, &json!({"faces":[],"ocr":[]})).unwrap();
        self.store.seed("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,'{}',?)",rusqlite::params![id,id,serde_json::to_string(&grounded).unwrap()]).unwrap();
        id
    }
    fn time(&mut self, id: &str, time: &str) {
        self.inv
            .assets
            .iter_mut()
            .find(|a| a.id == id)
            .unwrap()
            .capture_utc = Some(time.into());
    }
    fn save(&mut self) {
        self.inv.snapshot = format!("fixture-{}", self.inv.assets.len());
        self.store
            .seed(
                "INSERT OR REPLACE INTO snapshots VALUES(?,?)",
                rusqlite::params![self.inv.snapshot, serde_json::to_string(&self.inv).unwrap()],
            )
            .unwrap();
        self.store.set("inventory", &self.inv.snapshot).unwrap();
    }
    fn build(&mut self) -> connected::Profile {
        self.save();
        connected::build(&self.store).unwrap()
    }
    fn base(&mut self) {
        for month in 1..=3 {
            for day in 1..=4 {
                self.add(
                    &format!("2020-{month:02}-{day:02}"),
                    Some([19., 73.]),
                    &[],
                    &[],
                );
            }
        }
    }
}

#[test]
fn fresh_unnamed_pairs_use_shared_structured_context_across_new_year() {
    let mut f = Fixture::new();
    for day in ["2019-12-31", "2020-01-02"] {
        f.add(
            day,
            Some([19., 73.]),
            &[("office_workspace", "clear")],
            &[0, 1],
        );
    }
    let p = f.build();
    let venues: Vec<_> = p.claims.iter().filter(|c| c.domain == "venues").collect();
    assert_eq!(venues.len(), 1);
    assert_eq!(
        venues[0].best_guess.as_ref().unwrap().label,
        "Likely office / workplace"
    );
    assert_eq!(venues[0].context["roles"][0]["days"], 2);
    let relation = p
        .claims
        .iter()
        .find(|c| c.predicate == "contextual_relationship")
        .unwrap();
    assert_eq!(
        relation.best_guess.as_ref().unwrap().label,
        "Likely colleagues"
    );
    assert_eq!(p.coverage["named_people"], 0);
    let id = relation.id.clone();
    for (i, person) in scouting::people(&f.store).unwrap().iter().enumerate() {
        scouting::feedback(
            &f.store,
            "name",
            json!({"person":person.id,"label":format!("Member {i}")}),
        )
        .unwrap();
    }
    let after = f.build();
    assert!(after.claims.iter().any(|c| {
        c.id == id
            && c.best_guess
                .as_ref()
                .is_some_and(|g| g.label == "Likely colleagues")
    }));
    let count: i64 = f
        .store
        .snapshot()
        .unwrap()
        .query_row("SELECT count(*) FROM visual_jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2);
}

#[test]
fn role_ties_stay_visible_and_long_gaps_split_periods() {
    let mut f = Fixture::new();
    for day in ["2020-01-01", "2020-01-02"] {
        f.add(
            day,
            Some([19., 73.]),
            &[
                ("residential_interior", "clear"),
                ("office_workspace", "clear"),
            ],
            &[],
        );
    }
    f.add(
        "2021-01-01",
        Some([19., 73.]),
        &[("classroom", "clear")],
        &[],
    );
    let p = f.build();
    let venues: Vec<_> = p.claims.iter().filter(|c| c.domain == "venues").collect();
    assert_eq!(venues.len(), 2);
    let mixed = venues
        .iter()
        .find(|c| c.period.starts_with("2020"))
        .unwrap();
    assert_eq!(
        mixed.best_guess.as_ref().unwrap().label,
        "Possible mixed-use place"
    );
    assert_eq!(mixed.context["role_tie"], true);
    assert_eq!(mixed.context["role_scores"].as_array().unwrap().len(), 2);
    let school = venues
        .iter()
        .find(|c| c.period.starts_with("2021"))
        .unwrap();
    assert!(
        !school.context["scene_sources"]["work"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
    );
}

#[test]
fn same_day_separate_people_need_a_bounded_event_not_just_the_same_venue() {
    let mut f = Fixture::new();
    let a = f.add(
        "2020-01-01",
        Some([19., 73.]),
        &[("office_workspace", "clear")],
        &[0],
    );
    let b = f.add(
        "2020-01-01",
        Some([19., 73.]),
        &[("office_workspace", "clear")],
        &[1],
    );
    assert!(
        !f.build()
            .claims
            .iter()
            .any(|c| c.predicate == "contextual_relationship")
    );
    f.time(&a, "2020-01-01T10:00:00Z");
    f.time(&b, "2020-01-01T20:00:00Z");
    assert!(
        !f.build()
            .claims
            .iter()
            .any(|c| c.predicate == "contextual_relationship")
    );
    f.time(&b, "2020-01-01T11:00:00Z");
    let p = f.build();
    let relation = p
        .claims
        .iter()
        .find(|c| c.predicate == "contextual_relationship")
        .unwrap();
    assert_eq!(
        relation.best_guess.as_ref().unwrap().label,
        "Possible colleagues"
    );
}

#[test]
fn destination_pair_support_is_owner_independent_and_excludes_base_bookends() {
    let mut f = Fixture::new();
    f.base();
    f.add("2020-02-01", Some([19., 73.]), &[], &[2, 3]);
    let destination = f.add(
        "2020-02-15",
        Some([20., 80.]),
        &[("outdoors", "clear")],
        &[0, 1],
    );
    let p = f.build();
    let relation = p
        .claims
        .iter()
        .find(|c| {
            c.context["roles"]
                .as_array()
                .is_some_and(|r| r.iter().any(|r| r["role"] == "travel"))
        })
        .unwrap();
    assert_eq!(
        relation.context["roles"][0]["source_ids"],
        json!([destination])
    );
    assert_eq!(
        p.claims
            .iter()
            .filter(|c| c.context["roles"]
                .as_array()
                .is_some_and(|r| r.iter().any(|r| r["role"] == "travel")))
            .count(),
        1
    );
    assert!(!scouting::people(&f.store).unwrap().iter().any(|p| p.owner));
}

#[test]
fn non_gps_episode_links_are_tentative_and_conflicting_anchors_block_them() {
    let mut f = Fixture::new();
    let a = f.add(
        "2020-02-15",
        Some([20., 80.]),
        &[("outdoors", "clear")],
        &[0],
    );
    let b = f.add("2020-02-15", None, &[("outdoors", "clear")], &[0, 1]);
    f.time(&a, "2020-02-15T10:00:00Z");
    f.time(&b, "2020-02-15T11:00:00Z");
    let p = f.build();
    let visit = p
        .claims
        .iter()
        .find(|c| c.context["kind"] == "visit")
        .unwrap();
    assert_eq!(visit.context["associated_source_ids"], json!([b]));
    assert!(
        !visit.context["destination_source_ids"]
            .as_array()
            .unwrap()
            .contains(&json!(b))
    );
    assert!(
        visit.context["episode_associations"]
            .to_string()
            .contains("inferred")
    );
    assert!(visit.context["people"].as_array().unwrap().iter().all(|p| {
        !p["verified_source_ids"]
            .as_array()
            .unwrap()
            .contains(&json!(b))
    }));
    let conflicting = f.add(
        "2020-02-15",
        Some([45., 10.]),
        &[("outdoors", "clear")],
        &[2],
    );
    f.time(&conflicting, "2020-02-15T10:30:00Z");
    let p = f.build();
    assert!(
        p.claims
            .iter()
            .filter(|c| c.context["kind"] == "visit")
            .all(|c| !c.context["associated_source_ids"]
                .as_array()
                .unwrap()
                .contains(&json!(b)))
    );
}

#[test]
fn weak_context_is_not_reclassified_from_prose_and_no_role_defaults_to_friends() {
    let mut f = Fixture::new();
    for day in ["2020-01-01", "2020-01-02", "2020-01-03"] {
        f.add(day, Some([19., 73.]), &[], &[0, 1]);
    }
    let p = f.build();
    let relation = p
        .claims
        .iter()
        .find(|c| c.domain == "relationships")
        .unwrap();
    assert_eq!(
        relation.best_guess.as_ref().unwrap().label,
        "Recurring connection"
    );
    assert!(
        p.claims.iter().filter(|c| c.domain == "venues").all(|c| c
            .best_guess
            .as_ref()
            .unwrap()
            .label
            .contains("unresolved"))
    );
}

#[test]
fn only_supplied_local_time_can_strengthen_a_suggestive_setting() {
    let mut f = Fixture::new();
    for (i, day) in [
        "2020-01-06",
        "2020-01-07",
        "2020-01-08",
        "2020-01-09",
        "2020-01-10",
        "2020-01-13",
    ]
    .iter()
    .enumerate()
    {
        let setting = if i == 0 {
            vec![("office_workspace", "suggestive")]
        } else {
            vec![]
        };
        let id = f.add(day, Some([19., 73.]), &setting, &[]);
        f.time(&id, &format!("{day}T10:00:00Z"));
    }
    let p = f.build();
    let venue = p.claims.iter().find(|c| c.domain == "venues").unwrap();
    assert!(
        venue
            .best_guess
            .as_ref()
            .unwrap()
            .label
            .contains("unresolved")
    );
    for a in &mut f.inv.assets {
        a.metadata.add(
            "fixture",
            "capture_local",
            format!("{}T10:00:00", a.capture_day.as_ref().unwrap()),
        );
    }
    let p = f.build();
    let venue = p.claims.iter().find(|c| c.domain == "venues").unwrap();
    assert_eq!(
        venue.best_guess.as_ref().unwrap().label,
        "Possible office / workplace"
    );
    assert_eq!(venue.context["capture_cadence"]["work_support"], true);
}

#[test]
fn copied_suggestive_scenes_do_not_become_independent_setting_support() {
    let mut f = Fixture::new();
    let a = f.add(
        "2020-01-01",
        Some([19., 73.]),
        &[("office_workspace", "suggestive")],
        &[],
    );
    let b = f.add(
        "2020-01-02",
        Some([19., 73.]),
        &[("office_workspace", "suggestive")],
        &[],
    );
    f.save();
    library_atlas::evidence::link(&f.store, &a, &b, "capture", "known copy", true).unwrap();
    let p = f.build();
    assert!(
        p.claims.iter().filter(|c| c.domain == "venues").all(|c| c
            .best_guess
            .as_ref()
            .unwrap()
            .label
            .contains("unresolved"))
    );
}

#[test]
fn copy_dates_do_not_strengthen_relationship_labels() {
    let mut f = Fixture::new();
    let a = f.add(
        "2020-01-01",
        Some([19., 73.]),
        &[("office_workspace", "clear")],
        &[0, 1],
    );
    let b = f.add(
        "2020-01-02",
        Some([19., 73.]),
        &[("office_workspace", "clear")],
        &[0, 1],
    );
    f.save();
    library_atlas::evidence::link(&f.store, &a, &b, "capture", "known copy", true).unwrap();
    let p = f.build();
    let c = p
        .claims
        .iter()
        .find(|c| c.predicate == "contextual_relationship")
        .unwrap();
    assert_eq!(c.best_guess.as_ref().unwrap().label, "Possible colleagues");
    assert_eq!(c.context["roles"][0]["days"], 1);
}

#[test]
fn complete_reconciliation_covers_every_observed_source_without_twelve_packet_cap() {
    let mut f = Fixture::new();
    library_atlas::execution::initialize(&f.store, None).unwrap();
    for i in 0..125 {
        f.add(&format!("2020-01-{:02}", i % 28 + 1), None, &[], &[]);
    }
    f.save();
    let packets = library_atlas::reconcile::make_packets(&f.store).unwrap();
    let covered: std::collections::BTreeSet<_> =
        packets.iter().flat_map(|p| p.assets.iter()).collect();
    assert_eq!(covered.len(), 125);
    assert!(packets.len() > 12);
    assert!(
        packets.iter().any(|p| p.assets.len() > 1),
        "Whole sources should be packed together rather than needlessly split into single-photo requests"
    );
    assert!(
        packets.len() < 60,
        "Small sources caused excessive model requests"
    );
}

#[test]
fn regional_gps_agreement_cannot_supply_fine_venue_or_venue_based_relationship_evidence() {
    let mut f = Fixture::new();
    library_atlas::execution::initialize(&f.store, None).unwrap();
    for day in ["2020-01-02", "2020-02-02", "2020-03-02"] {
        let source = f.add(
            day,
            Some([12.9716, 77.5946]),
            &[("office_workspace", "clear")],
            &[0, 1],
        );
        let a = f.inv.assets.iter_mut().find(|a| a.id == source).unwrap();
        a.metadata
            .add("fixture", "capture_local", format!("{day}T12:00:00"));
        a.metadata.add("exif", "gps", json!([12.9716, 77.5946]));
        a.metadata.add("takeout", "gps", json!([12.99, 77.62]));
        library_atlas::metadata::resolve(a);
    }
    let profile = f.build();
    assert!(!profile.claims.iter().any(|c| c.predicate == "venue_period"));
    assert_eq!(
        profile.coverage["input_files"]["fine_location_ambiguous_sources"],
        3
    );
    assert!(
        !library_atlas::evidence_units::build(&f.inv)
            .regions
            .is_empty()
    );
    // Direct shared-photo setting evidence can still be useful. It must not be
    // represented as proof of co-presence at a particular inferred venue.
    assert!(profile.claims.iter().any(|c| c.domain == "relationships"));
}

#[test]
fn long_reconciliation_ocr_is_partitioned_without_losing_text_or_policies() {
    let mut f = Fixture::new();
    library_atlas::execution::initialize(&f.store, None).unwrap();
    let source = f.add("2020-01-01", None, &[], &[]);
    f.save();
    let text = "पिता: Alex. ".repeat(1600);
    f.store
        .seed(
            "INSERT INTO observations VALUES('large-ocr',?,'ocr','fixture','done',?,NULL,1)",
            rusqlite::params![
                source,
                json!({"ocr":[{"text":text,"confidence":0.99,"box":[0.1,0.1,0.4,0.1]}]})
                    .to_string()
            ],
        )
        .unwrap();
    let packets = library_atlas::reconcile::make_packets(&f.store).unwrap();
    assert!(packets.len() > 3);
    assert!(packets.iter().all(|p| p.body.to_string().len() < 10000));
    let parts: Vec<_> = packets
        .iter()
        .filter(|p| p.focus == packets[0].focus)
        .flat_map(|p| p.body["sources"].as_array().unwrap())
        .flat_map(|s| s["native_ocr"].as_array().unwrap())
        .collect();
    let joined = parts
        .iter()
        .map(|v| v["text"].as_str().unwrap())
        .collect::<String>();
    assert_eq!(joined, text);
    assert!(
        packets
            .iter()
            .all(|p| p.body.get("shared_source_policies").is_some())
    );
}
