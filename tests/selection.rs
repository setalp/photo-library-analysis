mod support;
use support::FixtureStore;

use library_atlas::{inventory, model::digest, profile, sampling, scouting, store::Store};
use serde_json::json;
use std::{fs::File, io::Write};

#[test]
fn sample_requires_completed_discovery_preserves_reserve_and_survives_names() {
    let d = tempfile::tempdir().unwrap();
    let archive = d.path().join("input.zip");
    let mut writer = zip::ZipWriter::new(File::create(&archive).unwrap());
    for index in 0..15 {
        writer
            .start_file(
                format!("image-{index}.jpg"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer
            .write_all(format!("synthetic-{index}").as_bytes())
            .unwrap();
    }
    writer.finish().unwrap();
    let mut store = Store::open(&d.path().join("run")).unwrap();
    let inv = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();

    let plan = sampling::candidates(&inv, 40.0, "selection-test", 2, 2).unwrap();
    let body = serde_json::to_string(&plan).unwrap();
    let id = digest(body.as_bytes());
    store
        .seed(
            "INSERT INTO samples VALUES(?,?,?)",
            rusqlite::params![id, inv.snapshot, body],
        )
        .unwrap();
    store.set("candidates", &id).unwrap();
    assert!(profile::freeze(&store).is_err());
    let mut embedding = vec![0.0; 128];
    embedding[0] = 1.0;
    for (stage, ids) in [("faces", &plan.faces), ("ocr", &plan.ocr)] {
        for asset in ids {
            let data = if stage == "faces" {
                json!({"faces":[{"box":[0.1,0.1,0.2,0.2],"detection_confidence":0.99,"embedding":embedding,"thumbnail":""}]})
            } else {
                json!({"ocr":[]})
            };
            store.seed("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,?,'test','done',?,1)",rusqlite::params![format!("{asset}/{stage}"),asset,stage,data.to_string()]).unwrap();
        }
    }
    let selected = profile::freeze(&store).unwrap();
    assert_eq!(selected.selected.len(), 6);
    assert_eq!(
        selected.selection_basis["context_policy"],
        library_atlas::workflow::VERSION
    );
    for id in &plan.reserve {
        assert!(selected.selected.iter().any(|s| s.asset == *id));
    }
    let before = serde_json::to_value(&selected).unwrap();
    let semantic_before = library_atlas::reconcile::input_revision(&store).unwrap();
    let person = scouting::people(&store).unwrap().remove(0);
    scouting::feedback(&store, "name", json!({"person":person.id,"label":"Casey"})).unwrap();
    assert_eq!(
        semantic_before,
        library_atlas::reconcile::input_revision(&store).unwrap()
    );
    assert_eq!(
        before,
        serde_json::to_value(profile::freeze(&store).unwrap()).unwrap()
    );
    let extra = d.path().join("extra.zip");
    zip::ZipWriter::new(File::create(&extra).unwrap())
        .finish()
        .unwrap();
    assert!(inventory::import(&mut store, &[extra], None, None, |_| {}).is_err());
}

fn freeze_fixture(
    count: usize,
    percent: f64,
    one_occasion: bool,
    reverse: bool,
) -> serde_json::Value {
    use library_atlas::model::{Asset, Coverage, FORMAT, Inventory, Metadata};
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut assets: Vec<_> = (0..count)
        .map(|i| Asset {
            id: digest(format!("fixture-{i}").as_bytes()),
            kind: "still".into(),
            copies: vec![],
            metadata: Metadata::default(),
            capture_day: one_occasion.then(|| "2020-01-01".into()),
            capture_utc: None,
            date_conflict: false,
            gps: one_occasion.then_some([20.0, 70.0]),
            gps_conflict: false,
            origin: "unknown".into(),
        })
        .collect();
    if reverse {
        assets.reverse();
    }
    let inventory = Inventory {
        format: FORMAT.into(),
        run_id: "constructed-fixture".into(),
        snapshot: "fixture".into(),
        complete: true,
        coverage: Coverage {
            unique_stills: count,
            ..Default::default()
        },
        assets,
        issues: vec![],
    };
    store
        .seed(
            "INSERT INTO snapshots VALUES('fixture',?)",
            [serde_json::to_string(&inventory).unwrap()],
        )
        .unwrap();
    store.set("inventory", "fixture").unwrap();
    let plan = sampling::candidates(&inventory, percent, "edge-cases", 2, 2).unwrap();
    let candidate_body = serde_json::to_string(&plan).unwrap();
    let candidate_id = digest(candidate_body.as_bytes());
    store
        .seed(
            "INSERT INTO samples VALUES(?,'fixture',?)",
            rusqlite::params![candidate_id, candidate_body],
        )
        .unwrap();
    store.set("candidates", &candidate_id).unwrap();
    for (stage, ids) in [("faces", &plan.faces), ("ocr", &plan.ocr)] {
        for asset in ids {
            let data = if stage == "faces" {
                json!({"faces":[]})
            } else {
                json!({"ocr":[]})
            };
            store.seed("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,?,'test','done',?,1)",rusqlite::params![format!("{asset}/{stage}"),asset,stage,data.to_string()]).unwrap();
        }
    }
    let sample = profile::freeze(&store).unwrap();
    let expected = ((count as f64 * percent / 100.0).ceil() as usize).min(count);
    let unique: std::collections::BTreeSet<_> = sample
        .selected
        .iter()
        .map(|row| row.asset.as_str())
        .collect();
    assert_eq!(unique.len(), expected);
    assert_eq!(sample.selected.len(), expected);
    assert_eq!(
        sample.quota.iter().sum::<usize>(),
        expected - plan.reserve.len()
    );
    let allocation = &sample.allocation;
    let allocated = allocation["initial_filled"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_u64().unwrap() as usize)
        .sum::<usize>()
        + allocation["transfers"].as_array().unwrap().len()
        + allocation["fallbacks"].as_array().unwrap().len()
        + plan.reserve.len();
    assert_eq!(allocated, expected);
    assert!(
        plan.reserve
            .iter()
            .all(|asset| unique.contains(asset.as_str()))
    );
    if one_occasion && expected > 2 {
        assert!(sample.cap_relaxed);
    }
    serde_json::to_value(sample).unwrap()
}

#[test]
fn tiny_empty_and_single_occasion_libraries_reach_target_without_order_bias() {
    for count in [0, 1, 2, 5, 17] {
        for percent in [1.0, 20.0, 100.0] {
            for one_occasion in [false, true] {
                assert_eq!(
                    freeze_fixture(count, percent, one_occasion, false),
                    freeze_fixture(count, percent, one_occasion, true),
                    "count={count}, percent={percent}, one_occasion={one_occasion}"
                );
            }
        }
    }
}
