mod support;
use support::FixtureStore;

use library_atlas::{
    evidence,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, digest},
    store::Store,
};
fn fixture() -> (tempfile::TempDir, Store, Vec<String>) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let ids: Vec<_> = (0..3)
        .map(|i| digest(format!("capture-{i}").as_bytes()))
        .collect();
    let assets = ids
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
        .collect();
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: "test-snapshot".into(),
        complete: true,
        coverage: Coverage {
            unique_stills: 3,
            dated_assets: 3,
            ..Default::default()
        },
        assets,
        issues: vec![],
    };
    store
        .seed(
            "INSERT INTO snapshots VALUES('test-snapshot',?)",
            [serde_json::to_string(&inv).unwrap()],
        )
        .unwrap();
    store.set("inventory", "test-snapshot").unwrap();
    (root, store, ids)
}
/// A document copy link between two sources (the engine reads these links;
/// no command writes them).
fn link(store: &Store, left: &str, right: &str, confirmed: bool) {
    let (left, right) = if left < right {
        (left, right)
    } else {
        (right, left)
    };
    store
        .seed(
            "INSERT INTO lineage(left_asset,right_asset,kind,basis,confirmed) \
             VALUES(?,?,'document','fixture',?)",
            rusqlite::params![left, right, confirmed],
        )
        .unwrap();
}

#[test]
fn exclusions_recompute_active_inventory_and_aggregates() {
    let (_root, store, ids) = fixture();
    assert_eq!(evidence::active_inventory(&store).unwrap().assets.len(), 3);
    support::exclude(&store, &ids[1], true);
    let active = evidence::active_inventory(&store).unwrap();
    assert_eq!(active.assets.len(), 2);
    assert!(active.assets.iter().all(|asset| asset.id != ids[1]));
    support::exclude(&store, &ids[1], false);
    assert_eq!(evidence::active_inventory(&store).unwrap().assets.len(), 3);
}

#[test]
fn forwarded_and_cropped_statement_links_reduce_support_without_erasing_fields() {
    let (_root, store, ids) = fixture();
    link(&store, &ids[0], &ids[1], true);
    let support = evidence::support(&store, &ids, "document").unwrap();
    assert_eq!(support["observed_sources"], 3);
    assert_eq!(support["source_groups_after_known_copy_links"], 2);
    assert_eq!(
        support["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["assets"].as_array().unwrap().len())
            .sum::<usize>(),
        3
    );
    link(&store, &ids[1], &ids[2], false);
    let uncertain = evidence::support(&store, &ids, "document").unwrap();
    assert_eq!(uncertain["source_groups_after_known_copy_links"], 2);
    assert_eq!(uncertain["uncertain_links"].as_array().unwrap().len(), 1);
    support::exclude(&store, &ids[1], true);
    assert!(
        evidence::support(&store, &ids, "document").unwrap()["uncertain_links"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
