//! Fixed-evidence cases. No native worker, archive or inference process is used.
use chrono::{Duration, NaiveDate};
use library_atlas::{
    connected::{Claim, questions},
    model::{Asset, Coverage, Inventory, Metadata, digest},
    scouting::{Face, Person},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

struct Library {
    inv: Inventory,
    people: Vec<Person>,
    obs: BTreeMap<String, Value>,
    cards: Vec<Claim>,
    copies: BTreeMap<String, String>,
}
impl Library {
    fn new() -> Self {
        Self {
            inv: Inventory {
                format: "fixture".into(),
                run_id: "fixture".into(),
                snapshot: "fixture".into(),
                complete: true,
                coverage: Coverage::default(),
                assets: vec![],
                issues: vec![],
            },
            people: ["Robin", "Morgan"]
                .into_iter()
                .enumerate()
                .map(|(i, n)| Person {
                    id: n.into(),
                    label: Some(n.into()),
                    owner: i == 0,
                    faces: vec![],
                    distinct_assets: 0,
                    basis: String::new(),
                    different_from: vec![],
                })
                .collect(),
            obs: BTreeMap::new(),
            cards: vec![],
            copies: BTreeMap::new(),
        }
    }
    fn photo(&mut self, d: &str, caption: &str, setting: &str, pair: bool, action: &str) -> String {
        let id = digest(format!("source-{}", self.inv.assets.len()).as_bytes());
        let mut md = Metadata::default();
        md.add("sidecar", "title", json!(caption));
        self.inv.assets.push(Asset {
            id: id.clone(),
            kind: "still".into(),
            copies: vec![],
            metadata: md,
            capture_day: Some(d.into()),
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "possible_camera".into(),
        });
        let mut people = vec![];
        if pair {
            for p in &mut self.people {
                let fid = format!("{}-{}", id, p.id);
                p.faces.push(Face {
                    id: fid.clone(),
                    asset: id.clone(),
                    index: 0,
                    box_normalized: vec![],
                    embedding: vec![],
                    thumbnail: String::new(),
                    detection_confidence: 1.,
                });
                people.push(json!({"face_id":fid,"clothing":"","expression":"","interaction":"","with_face_id":null,"action":if p.owner{action}else{"standing"}}));
            }
        }
        self.obs.insert(id.clone(),json!({"warnings":[],"rejected_fields":[],"transcription_status":[],"field_role_status":[],"status":"done","observation":{"medium":"photograph","layout":"single_scene","visible":[],"documentary":[],"uncertainties":[],"person_observations":people,
    "scene_context":{"settings":[{"kind":setting,"support":"clear","visible_refs":[],"ocr_refs":[]}]}}}));
        id
    }
    fn area(&mut self, predicate: &str, place: &str, ids: &[String]) {
        self.cards.push(serde_json::from_value(json!({"id":format!("{predicate}-{place}"),"domain":"places","predicate":predicate,"subjects":[place],"title":place,"detail":"","status":"proposed interpretation","period":"","source_ids":ids,"fact_ids":[],"support":{},"alternatives":[],"contradictions":[],"attribution":"","transcription":"","sensitive":false,"basis":"","review":null,"context":{"place_id":place,"destination_source_ids":ids}})).unwrap());
    }
    fn presence_scenes(&self) -> BTreeMap<String, library_atlas::grounding::Observation> {
        self.obs
            .iter()
            .map(|(id, record)| {
                let grounded: library_atlas::grounding::Grounded =
                    serde_json::from_value(record.clone()).unwrap();
                (id.clone(), grounded.observation)
            })
            .collect()
    }
    fn questions(&self) -> Vec<Claim> {
        questions::build(
            &self.inv,
            &self.people,
            &self.obs,
            &self.presence_scenes(),
            &BTreeMap::new(),
            &self.cards,
            &self.copies,
            &self
                .obs
                .iter()
                .filter_map(|(id, scene)| {
                    let faces = scene["observation"]["person_observations"].as_array()?;
                    Some((id.clone(), faces.len()))
                })
                .collect(),
            &Default::default(),
        )
    }
}
#[test]
fn event_dates_and_distinct_years_survive_bursts_moving_holidays_and_copies() {
    let mut l = Library::new();
    for y in [2019, 2020, 2021] {
        let day = NaiveDate::from_ymd_opt(y, 3, 15).unwrap();
        for off in [2, 3, 5, 9, 11, 14] {
            l.photo(
                &(day + Duration::days(off)).to_string(),
                "",
                "outdoors",
                false,
                "",
            );
        }
        for _ in 0..9 {
            l.photo(&day.to_string(), "", "outdoors", false, "");
        }
    }
    for _ in 0..50 {
        l.photo("2020-10-31", "Holi album", "outdoors", false, "");
    }
    l.photo("2019-10-27", "दीपावली", "outdoors", false, "");
    l.photo("2020-11-14", "Diwali", "outdoors", false, "");
    for d in ["2019-07-01", "2020-07-04"] {
        l.photo(d, "", "residential_interior", true, "blowing out candles");
    }
    let q = l.questions();
    assert!(
        q.iter()
            .any(|c| c.title.contains("March 15") && c.detail.contains("3 separately covered"))
    );
    assert!(q.iter().any(|c| c.title.contains("Diwali across 2 years")));
    assert!(
        q.iter()
            .any(|c| c.title.contains("Robin · possible birthday")
                && c.detail.contains("different years"))
    );
    assert!(!q.iter().any(|c| c.title.contains("Holi across")));
    for a in &l.inv.assets {
        if a.capture_day.as_deref() == Some("2021-03-15") {
            l.copies.insert(a.id.clone(), "one-copy".into());
        }
    }
    assert!(!l.questions().iter().any(|c| c.title.contains("March 15")));
}
#[test]
fn stable_school_or_work_cohorts_need_independent_venue_evidence_and_social_dates() {
    for (setting, expected) in [
        ("classroom", "school or college friends"),
        ("office_workspace", "colleagues who also socialize"),
    ] {
        let mut l = Library::new();
        let first = l.photo("2020-01-05", "", "unknown", true, "");
        let second = l.photo("2020-02-05", "", "unknown", true, "");
        let independent = l.photo("2020-02-20", "", setting, false, "");
        l.photo("2020-04-05", "", "hospitality", true, "");
        l.area(
            "venue_period",
            "site",
            &[first, second, independent.clone()],
        );
        let claims = l.questions();
        assert!(claims.iter().any(|c| c.title.contains(expected)));
        l.obs.remove(&independent);
        assert!(!l.questions().iter().any(|c| c.title.contains(expected)));
    }
}
#[test]
fn shared_home_hypothesis_and_distinct_trips_survive_leave_one_base_out() {
    let mut l = Library::new();
    let home =
        ["2020-01-01", "2020-02-03"].map(|d| l.photo(d, "", "residential_interior", true, ""));
    l.area("venue_period", "living room", &home);
    l.area("base_area_candidate", "base", &home);
    let first = l.photo("2020-05-01", "", "outdoors", true, "");
    let second = l.photo("2021-02-01", "", "outdoors", true, "");
    l.photo("2021-04-01", "", "outdoors", true, "");
    l.area("trip_candidate", "destination A", &[first]);
    l.area("trip_candidate", "destination B", &[second]);
    assert!(
        l.questions()
            .iter()
            .any(|c| c.title.contains("household or family circle"))
    );
    assert!(
        l.questions()
            .iter()
            .any(|c| c.title.contains("Likely home or family base"))
    );
    l.cards.retain(|c| c.predicate != "trip_candidate");
    assert!(
        !l.questions()
            .iter()
            .any(|c| c.title.contains("Likely home or family base"))
    );
}
#[test]
fn pair_overlap_uses_either_person_and_native_counts_include_unnamed_faces() {
    let mut l = Library::new();
    let first = l.photo("2020-01-02", "", "hospitality", true, "");
    let group = l.photo("2020-03-08", "", "hospitality", true, "");
    let single = l.photo("2020-04-07", "", "hospitality", true, "");
    l.obs.get_mut(&single).unwrap()["observation"]["person_observations"]
        .as_array_mut()
        .unwrap()
        .pop();
    l.people[1].faces.retain(|face| face.asset != single);
    let later = l.photo("2022-01-10", "", "hospitality", true, "");
    let last = l.photo("2022-04-10", "", "hospitality", true, "");
    let faces = BTreeMap::from([(first, 2), (group, 4), (later, 2)]);
    let claims = questions::build(
        &l.inv,
        &l.people,
        &l.obs,
        &l.presence_scenes(),
        &BTreeMap::new(),
        &l.cards,
        &l.copies,
        &faces,
        &Default::default(),
    );
    let pair = claims
        .iter()
        .find(|c| c.context["section"] == "circle")
        .unwrap();
    let history = &pair.context["comparison"];
    assert_eq!(history["together_days"], 4);
    assert_eq!(history["two_detected_face_days"], 2);
    assert_eq!(history["additional_detected_face_days"], 1);
    assert_eq!(history["periods"][0]["either_days"], 3);
    assert_eq!(history["periods"][1]["either_days"], 2);
    assert_eq!(history["last_together"], "2022-04-10");
    let overlap = &pair.context["evidence"][0];
    assert!(
        overlap["text"]
            .as_str()
            .unwrap()
            .contains("4 of 5 checked dates")
    );
    assert!(
        overlap["sources"]
            .as_array()
            .unwrap()
            .contains(&json!(single))
    );
    assert!(
        !overlap["examples"]
            .as_array()
            .unwrap()
            .contains(&json!(single))
    );
    assert!(pair.source_ids.contains(&last));
}

#[test]
fn open_actions_a_document_milestone_and_constrained_citations_work_without_gps() {
    let mut l = Library::new();
    let a = l.photo("2020-01-01", "", "unknown", true, "weaving a basket");
    l.photo("2021-02-01", "", "unknown", true, "weaving the basket");
    l.area("education", "Certificate", std::slice::from_ref(&a));
    l.cards[0].domain = "work_education".into();
    l.cards[0].fact_ids = vec!["fact".into()];
    l.cards[0].detail = "The certificate names Morgan as the recipient.".into();
    let q = l.questions();
    assert!(q.iter().any(|c| c.title.contains("weaving basket")));
    assert!(
        q.iter()
            .any(|c| c.detail.contains("certificate names Morgan"))
    );
    let p = questions::packets(&q, &l.obs).unwrap().remove(0);
    let check = |answer: Value| library_atlas::reconcile::validate_and_resolve(&answer, &p);
    let example = p.body["evidence"][0]["statement"].as_str().unwrap();
    assert!(check(json!({"basis":["E200"]})).is_err());
    assert!(check(json!({"basis":["E1","E1"]})).is_err());
    assert!(check(json!({"basis":["E1"],"reading":"The owner graduated in Paris."})).is_err());
    let selected = check(json!({"basis":["E1"]})).unwrap();
    assert_eq!(selected["findings"][0]["narrative"]["authored"], false);
    assert_eq!(selected["findings"][0]["description"], example);
}

#[test]
fn parent_direction_requires_a_linked_subject_and_unique_named_match() {
    let mut l = Library::new();
    l.photo("2021-04-08", "", "unknown", true, "");
    l.photo("2022-06-10", "", "unknown", true, "");
    let doc = l.photo("2022-06-11", "", "unknown", false, "");
    l.area("relationship", "document", std::slice::from_ref(&doc));
    let c = &mut l.cards[0];
    c.domain = "documents".into();
    c.subjects = vec!["doc subject".into(), "Robin".into()];
    c.fact_ids = vec!["fact".into()];
    c.context = json!({"kind":"document_relationship","statement":{"role":"parent_of"},"subject_candidates":["Robin"],"object_candidates":["Morgan"]});
    assert!(l.questions().iter().any(|c| {
        c.title.contains("Possible parent and child")
            && c.context["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["text"].as_str().unwrap().contains("parent of Morgan"))
    }));
    l.cards[0].subjects.pop();
    assert!(
        !l.questions()
            .iter()
            .any(|c| c.title.contains("parent and child"))
    );
}
#[test]
fn repeated_labeled_project_in_saved_text_survives_without_a_known_person() {
    let mut l = Library::new();
    let mut ocr = BTreeMap::new();
    for d in ["2020-01-12", "2020-05-17"] {
        let s = l.photo(d, "", "unknown", false, "");
        ocr.insert(
            s,
            json!({"ocr":[{"text":"Project: Community Garden","confidence":0.95}]}),
        );
    }
    let cs = questions::build(
        &l.inv,
        &[],
        &l.obs,
        &l.presence_scenes(),
        &ocr,
        &[],
        &l.copies,
        &BTreeMap::new(),
        &Default::default(),
    );
    assert!(
        cs.iter()
            .any(|c| c.title.contains("community garden") && c.subjects.is_empty())
    );
    for row in ocr.values_mut() {
        row["ocr"][0]["confidence"] = json!(0.5);
    }
    assert!(
        questions::build(
            &l.inv,
            &[],
            &l.obs,
            &l.presence_scenes(),
            &ocr,
            &[],
            &l.copies,
            &BTreeMap::new(),
            &Default::default()
        )
        .is_empty()
    );
}

#[test]
fn a_screen_face_and_the_person_beside_the_screen_support_different_claims() {
    use library_atlas::grounding::{Grounded, Presence};
    let mut l = Library::new();
    let dates = ["2020-05-01", "2021-06-13", "2022-07-15"];
    for d in dates {
        let source = l.photo(
            d,
            "",
            "residential_interior",
            true,
            "watching the television",
        );
        let left = l.people[0].faces.last().unwrap().id.clone();
        let right = l.people[1].faces.last().unwrap().id.clone();
        l.obs.get_mut(&source).unwrap()["observation"]["visible"] = json!([
            {"face_id":left,"subject":"person","detail":"Standing beside the television watching the video call"},
            {"face_id":right,"subject":"person","detail":"Face on the right side of the screen"}
        ]);
        let g: Grounded = serde_json::from_value(l.obs[&source].clone()).unwrap();
        assert_eq!(g.observation.presence(&left), Presence::InScene);
        assert_eq!(g.observation.presence(&right), Presence::Depicted);
        assert_eq!(g.observation.presence("unattributed"), Presence::Uncertain);
    }
    assert!(!l.questions().iter().any(|c| c.domain == "relationships"));
}

#[test]
fn unfamiliar_titles_and_named_activities_survive_across_distinct_visits() {
    let mut l = Library::new();
    let mut later = Vec::new();
    for i in 0..8 {
        let d = format!("2016-01-{:02}", i + 1);
        let id = l.photo(&d, "", "outdoors", false, "");
        l.area("trip_candidate", &format!("visit {i}"), &[id]);
        l.cards.last_mut().unwrap().context["place_id"] = json!("Delta");
    }
    for (i, d) in ["2020-10-04", "2021-10-10"].into_iter().enumerate() {
        let id = l.photo(
            d,
            "Event: Lantern Walk",
            "outdoors",
            true,
            "weaving a basket",
        );
        l.area(
            "trip_candidate",
            &format!("late visit {i}"),
            std::slice::from_ref(&id),
        );
        l.cards.last_mut().unwrap().context["place_id"] = json!("Delta");
        later.push(id);
    }
    l.area("venue_period", "East courtyard", &later);
    let cards = l.questions();
    assert!(
        cards
            .iter()
            .any(|c| c.title.contains("Lantern Walk across 2 years"))
    );
    let repeated_activity = |c: &Claim| {
        c.title.ends_with("return visits")
            && c.context["evidence"].as_array().is_some_and(|rows| {
                rows.iter()
                    .filter_map(|row| row["text"].as_str())
                    .any(|text| {
                        text.contains("weaving") && text.contains("2 separate destination periods")
                    })
            })
    };
    assert!(cards.iter().any(repeated_activity));
    // Sending the second observation to another venue removes the repeated-venue inference.
    l.cards.last_mut().unwrap().source_ids.pop();
    assert!(!l.questions().iter().any(repeated_activity));
}

#[test]
fn specific_family_role_needs_an_attributed_caption_or_record() {
    let mut l = Library::new();
    l.people[1].label = Some("Morgan Example".into());
    l.photo(
        "2022-01-12",
        "My sibling Morgan Example",
        "hospitality",
        true,
        "",
    );
    l.photo("2023-03-22", "", "hospitality", true, "");
    assert!(
        l.questions()
            .iter()
            .any(|c| c.title.contains("Possible sibling")
                && c.context["comparison"]["leading_role"] == "sibling")
    );
    let first = &mut l.inv.assets[0];
    first.metadata = Default::default();
    first
        .metadata
        .add("sidecar", "title", "Our ceremony with Morgan Example");
    assert!(
        !l.questions()
            .iter()
            .any(|c| c.title.contains("Possible sibling"))
    );
}

#[test]
fn home_uses_the_fine_site_and_chapter_keeps_its_own_boundaries() {
    let mut l = Library::new();
    let days = [
        "2020-01-02",
        "2020-01-28",
        "2020-02-10",
        "2020-02-21",
        "2020-03-15",
        "2020-03-26",
        "2020-04-10",
        "2020-04-25",
        "2020-05-27",
    ];
    let ids: Vec<_> = days
        .iter()
        .map(|d| l.photo(d, "", "residential_interior", true, ""))
        .collect();
    for a in &mut l.inv.assets {
        a.gps = Some([40.7128, -74.006]);
        a.metadata.add(
            "exif",
            "capture_local",
            format!("{}T20:30:00", a.capture_day.as_ref().unwrap()),
        );
    }
    l.inv.assets.last_mut().unwrap().gps = Some([40.7160, -74.006]);
    l.area("venue_period", "Waterfront · Place 1", &ids);
    l.cards[0].context["anchor"] = json!([40.7128, -74.006]);
    l.area("base_area_candidate", "Waterfront", &ids);
    let claims = l.questions();
    let site = claims
        .iter()
        .find(|c| c.context["comparison"]["kind"] == "site_role")
        .unwrap();
    assert!(site.title.ends_with("Likely home"));
    assert_eq!(site.context["comparison"]["radius_m"], 250);
    assert_eq!(site.context["comparison"]["capture_days"], 8);
    assert!(!site.source_ids.contains(ids.last().unwrap()));
    let phase = claims
        .iter()
        .find(|c| c.context["comparison"]["kind"] == "life_phase")
        .unwrap();
    assert_eq!(phase.context["comparison"]["last"], "2020-05-27");
    assert_eq!(site.context["comparison"]["last"], "2020-04-25");
}

#[test]
fn group_occasions_need_same_scene_and_a_destination_counts_once() {
    let mut l = Library::new();
    let mut third = l.people[1].clone();
    third.id = "Avery".into();
    third.label = Some("Avery".into());
    l.people.push(third);

    let trip_one = l.photo("2020-04-03", "", "hospitality", true, "");
    let trip_two = l.photo("2020-04-04", "", "hospitality", true, "");
    l.area("trip_candidate", "Destination", &[trip_one, trip_two]);
    assert!(
        !l.questions()
            .iter()
            .any(|c| c.context["section"] == "groups")
    );

    let later = l.photo("2021-05-13", "", "hospitality", true, "");
    let same_day_pair = l.photo("2021-05-13", "", "hospitality", true, "");
    let outside = l.photo("2022-07-16", "", "hospitality", true, "");
    l.people[2]
        .faces
        .retain(|f| f.asset != same_day_pair && f.asset != outside);
    let claims = l.questions();
    let group = claims
        .iter()
        .find(|c| c.context["section"] == "groups")
        .unwrap();
    assert_eq!(group.context["comparison"]["occasions"], 2);
    assert_eq!(group.context["comparison"]["capture_days"], 3);
    assert!(group.source_ids.contains(&later));
    let pair = claims
        .iter()
        .find(|c| c.context["section"] == "circle" && !c.subjects.iter().any(|id| id == "Avery"))
        .unwrap();
    assert_eq!(pair.context["comparison"]["group"]["inside"], 2);
    assert_eq!(pair.context["comparison"]["group"]["outside"], 1);
}

#[test]
fn overlapping_pairs_do_not_imply_a_group_scene() {
    let mut l = Library::new();
    let mut third = l.people[1].clone();
    third.id = "Avery".into();
    third.label = Some("Avery".into());
    l.people.push(third);
    for (i, day) in [
        "2020-04-01",
        "2020-04-03",
        "2020-04-05",
        "2021-04-01",
        "2021-04-03",
        "2021-04-05",
    ]
    .into_iter()
    .enumerate()
    {
        let source = l.photo(day, "", "hospitality", true, "");
        l.people[i % 3].faces.retain(|f| f.asset != source);
    }
    assert!(
        !l.questions()
            .iter()
            .any(|c| c.context["section"] == "groups")
    );
}

#[test]
fn partner_hypothesis_stays_low_confidence_and_keeps_competing_relationships_visible() {
    let mut l = Library::new();
    let home =
        ["2020-01-01", "2020-02-03"].map(|day| l.photo(day, "", "residential_interior", true, ""));
    l.area("venue_period", "living room", &home);
    l.area("base_area_candidate", "base", &home);
    let first = l.photo("2020-05-01", "", "outdoors", true, "");
    let second = l.photo("2021-02-01", "", "outdoors", true, "");
    l.area("trip_candidate", "destination A", &[first]);
    l.area("trip_candidate", "destination B", &[second]);
    assert!(
        !l.questions()
            .iter()
            .any(|claim| claim.title.contains("Possible partner"))
    );
    for day in ["2020-03-01", "2020-06-01", "2020-10-01", "2021-04-01"] {
        l.photo(day, "", "outdoors", true, "");
    }
    let claims = l.questions();
    let proposed = claims
        .iter()
        .find(|claim| claim.title.contains("Possible partner"))
        .unwrap();
    assert_eq!(proposed.status, "proposed interpretation");
    assert_eq!(proposed.context["comparison"]["confidence"], "low");
    assert!(proposed.detail.contains("low-confidence hypothesis"));
    assert!(
        proposed
            .alternatives
            .iter()
            .any(|text| text.contains("relative or friend"))
    );
    assert!(
        proposed
            .alternatives
            .iter()
            .any(|text| text.contains("without a person-linked caption, record or confirmation"))
    );
}
