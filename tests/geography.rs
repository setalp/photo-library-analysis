use library_atlas::{
    geography,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, digest},
};
fn asset(index: usize, day: &str, point: [f64; 2]) -> Asset {
    Asset {
        id: digest(format!("geo-{index}").as_bytes()),
        kind: "still".into(),
        copies: vec![],
        metadata: Metadata::default(),
        capture_day: Some(day.into()),
        capture_utc: None,
        date_conflict: false,
        gps: Some(point),
        gps_conflict: false,
        origin: "unknown".into(),
    }
}
fn inventory(assets: Vec<Asset>) -> Inventory {
    Inventory {
        format: FORMAT.into(),
        run_id: "fictional".into(),
        snapshot: "fixture".into(),
        complete: true,
        coverage: Coverage::default(),
        assets,
        issues: vec![],
    }
}
#[test]
fn geodesic_sightings_cross_the_dateline_and_preserve_period_gaps() {
    assert!(geography::distance_km([0.0, 179.95], [0.0, -179.95]) < 12.0);
    let mut inv = inventory(vec![
        asset(0, "2024-01-01", [0.0, 179.95]),
        asset(1, "2024-01-02", [0.0, -179.95]),
        asset(2, "2024-02-20", [0.0, 179.95]),
        asset(3, "2024-02-21", [0.0, 170.0]),
    ]);
    let result = geography::analyze(&inv);
    assert_eq!(result["places"].as_array().unwrap().len(), 2);
    assert_eq!(result["periods"].as_array().unwrap().len(), 3);
    assert_eq!(result["periods"][0]["observed_days"], 2);
    assert_eq!(result["travel_candidates"].as_array().unwrap().len(), 1);
    inv.assets.reverse();
    assert_eq!(result, geography::analyze(&inv));
}
#[test]
fn conflicting_metadata_and_ambiguous_same_day_order_do_not_create_trips() {
    let mut rows = vec![
        asset(0, "2024-01-01", [20.0, 70.0]),
        asset(1, "2024-01-01", [40.0, 80.0]),
        asset(2, "2024-01-02", [10.0, 10.0]),
        asset(3, "2024-01-03", [30.0, 30.0]),
    ];
    rows[3].date_conflict = true;
    let result = geography::analyze(&inventory(rows));
    assert_eq!(result["eligible_assets"], 3);
    assert_eq!(result["unresolved_or_missing_assets"], 1);
    assert_eq!(result["ambiguous_multiplace_days"][0], "2024-01-01");
    assert!(result["travel_candidates"].as_array().unwrap().is_empty());
}
