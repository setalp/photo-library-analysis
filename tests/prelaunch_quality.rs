mod support;
use support::FixtureStore;

use library_atlas::{
    connected::{document_policy, extraction},
    evidence_units, metadata,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata},
};
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn supported_fields_route_without_unrelated_whitelist_headers() {
    for (kind, quote, value) in [
        (
            "education",
            "Qualification awarded: Bachelor of Science",
            "Bachelor of Science",
        ),
        (
            "education",
            "Diploma: Mechanical Engineering",
            "Mechanical Engineering",
        ),
        ("birth_date", "Date of birth: 1987-04-12", "1987-04-12"),
        ("address", "Address: 42 Fiction Lane", "42 Fiction Lane"),
        ("diagnosis", "निदान: बुखार", "बुखार"),
        ("education", "उपाधि: विज्ञान स्नातक", "विज्ञान स्नातक"),
        ("employment", "Occupation: Engineer", "Engineer"),
        ("prescription", "दवा: उदाहरण औषधि", "उदाहरण औषधि"),
    ] {
        let ocr: BTreeMap<_, _> = [(
            "source".into(),
            json!({"ocr":[{"text":quote,"confidence":1.0}]}),
        )]
        .into();
        let (packets, deferred) = extraction::packets_v2(&ocr);
        assert_eq!(packets.len(), 1, "{quote}");
        assert!(deferred.is_empty());
        let response = json!({"facts":[{"kind":kind,"label":"Printed field","value":value,"quote":quote,"regions":["T1"],"subject":"","subject_quote":"","document_date":"","relationship":null}]});
        let checked = extraction::validate(&response, &packets[0]).unwrap();
        assert_eq!(
            checked["facts"].as_array().unwrap().len(),
            1,
            "{quote}: {checked}"
        );
    }
    for text in [
        "Shopping list: apples, bread",
        "A happy day at the park",
        "companion landscape",
        "राष्ट्रपति भवन",
        "",
        "Apples: 3\nBread: 2\nMilk: 1",
    ] {
        assert!(!document_policy::route(text).eligible, "{text}");
    }
    assert_eq!(
        document_policy::route(
            "Record\nName: Morgan Fiction\nCategory: Full member\nValid until: 2028-01-01"
        )
        .reason,
        "document_structure"
    );
    assert!(document_policy::route("Example University").eligible);
    // Phone screenshots that only mention a family or event word stay out;
    // one showing a labelled field still routes.
    for text in [
        "9:48\n20\nr/example\nMy brother loves this app",
        "10:56\nfiction_user 10h\nHappy Birthday\nSend Message",
        "7:02 pm\nSet up security questions\nIn what city were you born?",
    ] {
        let route = document_policy::route(text);
        assert!(!route.eligible, "{text}");
        assert_eq!(route.reason, "screenshot_without_fields");
    }
    assert!(document_policy::route("9:41\nProfile\nDate of birth: 01/02/1990").eligible);
    assert!(!document_policy::supports(
        "education",
        "Example University"
    ));
}

fn asset(points: &[[f64; 2]]) -> Asset {
    let mut a = Asset {
        id: "Afixture".into(),
        kind: "still".into(),
        copies: vec![],
        metadata: Metadata::default(),
        capture_day: None,
        capture_utc: None,
        date_conflict: false,
        gps: None,
        gps_conflict: false,
        origin: "unknown".into(),
    };
    a.metadata
        .add("fixture", "capture_local", "2025-05-10T12:00:00");
    for p in points {
        a.metadata.add("fixture", "gps", json!(p));
    }
    metadata::resolve_with(&mut a, None);
    a
}
#[test]
fn spatial_uncertainty_keeps_regions_without_inventing_venues() {
    let a = asset(&[[12.9716, 77.5946], [12.99, 77.62]]);
    let b = asset(&[[12.99, 77.62], [12.9716, 77.5946], [12.99, 77.62]]);
    assert_eq!(a.gps, b.gps);
    assert!(!a.gps_conflict);
    assert!(!metadata::fine_gps_usable(&a));
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: "fixture".into(),
        snapshot: "fixture".into(),
        complete: true,
        coverage: Coverage::default(),
        assets: vec![a.clone()],
        issues: vec![],
    };
    let units = evidence_units::build(&inv);
    assert_eq!(units.regions.len(), 1);
    assert_eq!(units.episodes.len(), 1);
    assert!(units.places.is_empty());
    assert_eq!(units.source_units[&a.id].place_id, None);
    let close = asset(&[[12.9716, 77.5946], [12.9717, 77.5947]]);
    assert!(metadata::fine_gps_usable(&close));
    let wide = asset(&[[12., 77.], [15., 77.]]);
    assert!(wide.gps_conflict);
    assert!(wide.gps.is_none());
    let across = asset(&[[0., 179.9999], [0., -179.9999]]);
    assert!(metadata::fine_gps_usable(&across));
    assert!((across.gps.unwrap()[1].abs() - 180.).abs() < 1e-6);
}

#[test]
fn hindi_ocr_label_separator_keeps_the_literal_subject_and_quote() {
    let quote = "निदानः बुखार";
    let subject = "रोगी का नामः मीरा उदाहरण";
    let input: BTreeMap<_, _> = [(
        "source".into(),
        json!({"ocr":[{"text":subject,"confidence":1.0},{"text":quote,"confidence":1.0}]}),
    )]
    .into();
    let packet = extraction::packets_v2(&input).0.remove(0);
    let response = json!({"facts":[{"kind":"diagnosis","label":"निदान","value":"बुखार","quote":quote,"regions":["T2"],"subject":"मीरा उदाहरण","subject_quote":subject,"document_date":"","relationship":null}]});
    let result = extraction::validate(&response, &packet).unwrap();
    assert_eq!(result["facts"][0]["subject"], "मीरा उदाहरण");
    assert_eq!(result["facts"][0]["quote"], quote);
    assert_eq!(result["facts"][0]["subject_quote"], subject);
}

#[test]
fn successful_crop_does_not_hide_a_failed_independent_crop_on_the_same_source() {
    let dir = tempfile::tempdir().unwrap();
    let s = library_atlas::store::Store::open(dir.path()).unwrap();
    s.seed("INSERT INTO observations VALUES('crop1','source','ocr-verify','v1','failed',NULL,'failure',2),('crop2','source','ocr-verify','v2','done','{}',NULL,1)",[]).unwrap();
    let audit = library_atlas::workflow::coverage::native(&s).unwrap();
    assert_eq!(audit["complete"], false);
    assert_eq!(audit["stages"]["ocr-verify"]["failed"], 1);
    assert_eq!(audit["stages"]["ocr-verify"]["done"], 1);
}

#[test]
fn readable_text_without_boxes_counts_as_coverage_and_is_never_cropped() {
    use library_atlas::{execution, scouting, store::Store, verification, workflow::coverage};
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    execution::initialize(&store, None).unwrap();
    let body = scouting::checked_native(
        &store,
        json!({"ocr":[
            {"text":"Name: Alex","confidence":1.0,"box":[0.3,-0.055,0.4,0.85]},
            {"text":"DOB: 1990-04-12","confidence":0.5,"box":[0.2,0.1,-1,0.3]},
            {"text":"Printed label","confidence":0.4}
        ]}),
        "ocr",
    )
    .unwrap();
    store
        .seed(
            "INSERT INTO observations VALUES('text','source','ocr','v1','done',?,NULL,1)",
            [body.to_string()],
        )
        .unwrap();
    let a = coverage::native(&store).unwrap();
    assert_eq!(a["complete"], true);
    assert_eq!(a["text_only_ocr_regions"], 3);
    assert_eq!(a["ocr_sources_with_text_only_regions"], 1);
    assert_eq!(a["unusable_ocr_sources"], 0);
    assert_eq!(a["rejected_ocr_regions"], 0);
    let rows = verification::records(&store).unwrap();
    let plan = verification::make_plan(&["source".into()], &rows, "fixture".into());
    assert!(plan.jobs.is_empty());
    let packets = library_atlas::connected::extraction::packets_v2(&rows).0;
    assert_eq!(packets[0].rows[1]["id"], "T2");
    assert_eq!(packets[0].rows[1]["geometry_warning"], "unusable_box");
    assert_eq!(packets[0].rows[1]["confidence"], 0.5);
}

#[test]
fn partial_ocr_rejections_are_counted_but_only_total_loss_blocks_completion() {
    let dir = tempfile::tempdir().unwrap();
    let s = library_atlas::store::Store::open(dir.path()).unwrap();
    for (id, rows, complete) in [
        ("one", json!([{"text":"usable"}]), true),
        ("two", json!([]), false),
    ] {
        let body = json!({"ocr": rows, "rejected_regions":[{},{}]});
        s.seed(
            "INSERT INTO observations VALUES(?,?,'ocr','v1','done',?,NULL,1)",
            rusqlite::params![id, id, body.to_string()],
        )
        .unwrap();
        let audit = library_atlas::workflow::coverage::native(&s).unwrap();
        assert_eq!(audit["complete"], complete);
        assert_eq!(
            audit["ocr_sources_with_rejections"],
            if complete { 1 } else { 2 }
        );
        assert_eq!(audit["unusable_ocr_sources"], usize::from(!complete));
        assert_eq!(audit["rejected_ocr_regions"], if complete { 2 } else { 4 });
    }
}
