use library_atlas::{
    model::{Asset, Coverage, FORMAT, Inventory, Metadata},
    sampling,
    store::Store,
    workflow,
};
use serde_json::json;
use std::collections::BTreeSet;

#[test]
fn fresh_workspaces_use_the_current_observation_contract() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let context = json!({"faces":[],"ocr":[],"face_aliases":{"F1":"private-id"}});
    let prompt = workflow::observation_prompt(&context).unwrap();
    assert!(prompt.contains("scene_context"));
    assert!(!prompt.contains("private-id"));
    assert!(prompt.contains("Prefer a suggestive guess over unknown"));
    assert!(prompt.contains("owner_context"));
    assert!(
        workflow::observation_schema(&context).unwrap()["properties"]["scene_context"].is_object()
    );
    // A bare workspace uses the same observation contract as a saved run.
    let contract = workflow::observation_contract(&store).unwrap();
    store
        .write(|tx| {
            tx.set(
                "fresh_pipeline",
                &json!({"version":workflow::pipeline::RUN_VERSION}).to_string(),
            )
        })
        .unwrap();
    assert_eq!(workflow::observation_contract(&store).unwrap(), contract);
}

fn asset(id: &str, day: &str, gps: [f64; 2]) -> Asset {
    Asset {
        id: id.into(),
        kind: "still".into(),
        copies: vec![],
        metadata: Metadata::default(),
        capture_day: Some(day.into()),
        capture_utc: None,
        date_conflict: false,
        gps: Some(gps),
        gps_conflict: false,
        origin: "possible_camera".into(),
    }
}

#[test]
fn context_order_pairs_distinct_dates_and_spreads_visit_coverage() {
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: "fixture".into(),
        snapshot: "fixture".into(),
        complete: true,
        coverage: Coverage::default(),
        issues: vec![],
        assets: vec![
            asset("a", "2024-01-01", [19., 73.]),
            asset("burst", "2024-01-01", [19., 73.]),
            asset("b", "2024-02-01", [19., 73.]),
            asset("c", "2024-03-01", [19., 73.]),
            asset("d", "2024-01-01", [25., 75.]),
            asset("e", "2024-02-01", [25., 75.]),
            asset("f", "2024-02-02", [25., 75.]),
        ],
    };
    let assets: Vec<_> = inv.assets.iter().collect();
    let index: std::collections::BTreeMap<_, _> =
        assets.iter().map(|a| (a.id.clone(), *a)).collect();
    let order = sampling::context_order(1, &assets, &inv, &[], "seed");
    assert_eq!(index[&order[0]].gps, index[&order[1]].gps);
    assert_ne!(index[&order[0]].capture_day, index[&order[1]].capture_day);
    assert_ne!(index[&order[0]].gps, index[&order[2]].gps);
    assert_eq!(order.iter().collect::<BTreeSet<_>>().len(), assets.len());
    let reversed: Vec<_> = assets.iter().rev().copied().collect();
    assert_eq!(
        order,
        sampling::context_order(1, &reversed, &inv, &[], "seed")
    );
    let visits = sampling::context_order(2, &assets, &inv, &[], "seed");
    // Five distinct visits precede a second source from any visit (Feb 1–2 are one visit).
    let first_five: BTreeSet<_> = visits[..5]
        .iter()
        .map(|id| {
            let a = index[id];
            format!("{:?}/{:?}", a.gps, a.capture_day)
        })
        .collect();
    assert_eq!(first_five.len(), 5);
}
