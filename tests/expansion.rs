mod support;
use support::FixtureStore;
#[cfg(unix)]
use support::executable;

use library_atlas::{
    evidence, expansion, inventory,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, digest},
    profile, sampling, scouting,
    store::Store,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, io::Write};

fn save_candidates(store: &Store, inv: &Inventory, percent: f64) {
    let plan = sampling::candidates(inv, percent, "expansion-test", 2, 2).unwrap();
    let body = serde_json::to_string(&plan).unwrap();
    let id = digest(body.as_bytes());
    store
        .seed(
            "INSERT INTO samples VALUES(?,?,?)",
            rusqlite::params![id, inv.snapshot, body],
        )
        .unwrap();
    store.set("candidates", &id).unwrap();
}
fn fixture(
    count: usize,
    percent: f64,
    reverse: bool,
    one_occasion: bool,
) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("run")).unwrap();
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
    let inv = Inventory {
        format: FORMAT.into(),
        run_id: "fixture".into(),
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
            [serde_json::to_string(&inv).unwrap()],
        )
        .unwrap();
    store.set("inventory", "fixture").unwrap();
    save_candidates(&store, &inv, percent);
    seed_discovery(&store);
    profile::freeze(&store).unwrap();
    (dir, store)
}
fn seed_discovery(store: &Store) {
    let plan = scouting::plan(store).unwrap();
    for (stage, ids) in [("faces", plan.faces), ("ocr", plan.ocr)] {
        for id in ids {
            let body = if stage == "faces" {
                json!({"faces":[]})
            } else {
                json!({"ocr":[]})
            };
            store.seed("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,?,'fixture','done',?,1)",rusqlite::params![format!("{id}/{stage}"),id,stage,body.to_string()]).unwrap();
        }
    }
}
fn value(sample: &profile::VisualSample) -> Value {
    serde_json::to_value(sample).unwrap()
}
fn ids(sample: &profile::VisualSample) -> BTreeSet<String> {
    sample.selected.iter().map(|s| s.asset.clone()).collect()
}

#[test]
fn expansion_waits_for_concurrent_review_before_selecting_sources() {
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    static WAITING: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);
    fn waiting_for_writer(attempt: i32) -> bool {
        if let Some(sender) = WAITING.lock().unwrap().take() {
            sender.send(()).unwrap();
        }
        std::thread::sleep(Duration::from_millis(2));
        attempt < 5000
    }

    let (_dir, store) = fixture(20, 10.0, false, false);
    let original = profile::freeze(&store).unwrap();
    let preview = expansion::plan(&store, 40.0).unwrap();
    let excluded = preview
        .selected
        .iter()
        .find(|s| !original.selected.iter().any(|old| old.asset == s.asset))
        .unwrap()
        .asset
        .clone();
    store.set_busy_handler(Some(waiting_for_writer)).unwrap();

    let reviewer = Store::open_live(&store.root).unwrap();
    let review = reviewer.edit().unwrap();
    review
        .execute(
            "INSERT INTO exclusions(asset,active,reason) VALUES(?,1,'concurrent review')",
            [&excluded],
        )
        .unwrap();
    let (started, waiting) = mpsc::channel();
    *WAITING.lock().unwrap() = Some(started);
    let expanding = std::thread::spawn(move || expansion::apply(&store, 40.0));

    // Commit only when expansion attempts its write lock. Planning before that
    // lock would have selected against the old WAL snapshot and missed this edit.
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    review.commit().unwrap();
    let expanded = expanding.join().unwrap().unwrap();
    assert_eq!(expanded.target, 8);
    assert!(!expanded.selected.iter().any(|s| s.asset == excluded));
    assert_eq!(
        expanded.evidence_revision,
        profile::revision(&reviewer).unwrap()
    );
}

#[test]
fn nested_expansions_preserve_exact_choices_reserve_and_immutable_manifests() {
    for count in [0usize, 1, 2, 5, 17, 41] {
        for one_occasion in [false, true] {
            let (_dir, store) = fixture(count, 1.0, false, one_occasion);
            let (_other, other) = fixture(count, 1.0, true, one_occasion);
            let candidate_id = store.get("candidates").unwrap();
            let discovery = scouting::plan(&store).unwrap();
            let mut previous = profile::freeze(&store).unwrap();
            let mut saved = vec![];
            for percent in [20.0, 50.0, 100.0] {
                let target = ((count as f64 * percent / 100.0).ceil() as usize).min(count);
                let current = store.get("visual_sample").unwrap().unwrap();
                let body: String = store
                    .snapshot()
                    .unwrap()
                    .query_row("SELECT body FROM samples WHERE id=?", [&current], |r| {
                        r.get(0)
                    })
                    .unwrap();
                saved.push((current.clone(), body));
                if target == previous.target {
                    assert!(expansion::apply(&store, percent).is_err());
                    continue;
                }
                let preview = expansion::plan(&store, percent).unwrap();
                assert_eq!(store.get("visual_sample").unwrap().unwrap(), current);
                let expanded = expansion::apply(&store, percent).unwrap();
                let reordered = expansion::apply(&other, percent).unwrap();
                assert_eq!(value(&preview), value(&expanded));
                // Evidence revisions can contain run-specific metadata; membership cannot.
                assert_eq!(value(&expanded)["selected"], value(&reordered)["selected"]);
                assert_eq!(expanded.target, target);
                assert_eq!(ids(&expanded).len(), target);
                assert_eq!(
                    &value(&expanded)["selected"].as_array().unwrap()[..previous.target],
                    value(&previous)["selected"].as_array().unwrap()
                );
                assert!(expanded.reserve.starts_with(&previous.reserve));
                assert_eq!(expanded.reserve.len(), target.div_ceil(5));
                assert!(
                    expanded
                        .reserve
                        .iter()
                        .all(|id| ids(&expanded).contains(id))
                );
                assert_eq!(expanded.selection_basis, previous.selection_basis);
                assert_eq!(store.get("candidates").unwrap(), candidate_id);
                assert_eq!(scouting::plan(&store).unwrap(), discovery);
                assert_eq!(expanded.allocation["time_budgets_reset"], false);
                previous = expanded;
            }
            for (id, body) in saved {
                assert_eq!(
                    store
                        .snapshot()
                        .unwrap()
                        .query_row("SELECT body FROM samples WHERE id=?", [id], |r| r
                            .get::<_, String>(0))
                        .unwrap(),
                    body
                );
            }
            assert_eq!(
                expansion::history(&store).unwrap().last().unwrap().1.target,
                count
            );
        }
    }
}

#[test]
fn noops_and_rejected_scope_changes_preserve_sample_bytes() {
    let (_dir, store) = fixture(20, 10.0, false, false);
    let previous = profile::freeze(&store).unwrap();
    let id = store.get("visual_sample").unwrap().unwrap();
    let old = value(&previous);
    let body = store
        .snapshot()
        .unwrap()
        .query_row("SELECT body FROM samples WHERE id=?", [&id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    store
        .set("text_verification_plan", "unfinished preparation")
        .unwrap();
    expansion::apply(&store, 10.0).unwrap();
    for percent in [0.0, 5.0, 100.1, f64::NAN, 50.0] {
        assert!(expansion::apply(&store, percent).is_err());
    }
    assert_eq!(store.get("visual_sample").unwrap().unwrap(), id);
    let persisted: String = store
        .snapshot()
        .unwrap()
        .query_row("SELECT body FROM samples WHERE id=?", [&id], |r| r.get(0))
        .unwrap();
    assert_eq!(persisted, body);
    store
        .seed("DELETE FROM state WHERE key='text_verification_plan'", [])
        .unwrap();
    let expanded = expansion::apply(&store, 40.0).unwrap();
    assert_eq!(expanded.selection_basis, previous.selection_basis);
    assert_eq!(expanded.parent, Some(id));
    assert_eq!(
        expanded.selected[..2]
            .iter()
            .map(|s| &s.asset)
            .collect::<Vec<_>>(),
        old["selected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["asset"].as_str().unwrap())
            .collect::<Vec<_>>()
    );
}

#[test]
fn late_text_evidence_cannot_change_frozen_selection_categories() {
    let (_dir, store) = fixture(30, 10.0, false, false);
    let before = expansion::plan(&store, 60.0).unwrap();
    store.seed("UPDATE observations SET body=? WHERE stage='ocr'",[json!({"ocr":[{"text":"Extra document evidence that would alter an unfrozen bucket"}]}).to_string()]).unwrap();
    let after = expansion::plan(&store, 60.0).unwrap();
    assert_eq!(value(&before)["selected"], value(&after)["selected"]);
    assert_eq!(before.selection_basis, after.selection_basis);
}

#[test]
fn exclusions_retain_history_skip_new_sources_and_reject_impossible_targets() {
    let (_dir, store) = fixture(20, 10.0, false, false);
    let first = profile::freeze(&store).unwrap();
    let selected = ids(&first);
    let unselected = store
        .inventory()
        .unwrap()
        .assets
        .into_iter()
        .find(|a| !selected.contains(&a.id))
        .unwrap()
        .id;
    evidence::exclude(&store, &first.selected[0].asset, true, "fixture").unwrap();
    evidence::exclude(&store, &unselected, true, "fixture").unwrap();
    let expanded = expansion::apply(&store, 50.0).unwrap();
    assert!(ids(&expanded).is_superset(&selected));
    assert!(!ids(&expanded).contains(&unselected));
    assert_eq!(expansion::status(&store).unwrap()["active"], 9);
    let current = store.get("visual_sample").unwrap();
    assert!(expansion::apply(&store, 100.0).is_err());
    assert_eq!(store.get("visual_sample").unwrap(), current);
    evidence::exclude(&store, &unselected, false, "restore").unwrap();
    assert_eq!(expansion::apply(&store, 100.0).unwrap().target, 20);
}

#[test]
fn restored_sources_outside_original_eligible_frame_are_not_admitted() {
    let (_dir, store) = fixture(20, 10.0, false, false);
    let id = store.inventory().unwrap().assets[0].id.clone();
    evidence::exclude(&store, &id, true, "before discovery").unwrap();
    // Construct a fresh candidate snapshot with that source excluded before discovery.
    store
        .seed("DELETE FROM state WHERE key='visual_sample'", [])
        .unwrap();
    store.seed("DELETE FROM observations", []).unwrap();
    save_candidates(&store, &evidence::active_inventory(&store).unwrap(), 10.0);
    seed_discovery(&store);
    profile::freeze(&store).unwrap();
    evidence::exclude(&store, &id, false, "later restore").unwrap();
    let expanded = expansion::apply(&store, 100.0).unwrap();
    assert_eq!(expanded.target, 19);
    assert!(!ids(&expanded).contains(&id));
}

#[test]
#[cfg(unix)]
fn completed_observations_and_crop_contexts_survive_expansion_without_budget_resets() {
    runtime_expansion_fixture(false);
}
#[test]
#[cfg(unix)]
fn exhausted_observation_retries_are_not_reopened_by_expansion() {
    runtime_expansion_fixture(true);
}
#[cfg(unix)]
fn runtime_expansion_fixture(fail_first: bool) {
    use library_atlas::{reconcile, verification, visual, worker::Worker};
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("input.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for i in 0..20 {
        zip.start_file(
            format!("image-{i}.jpg"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(format!("fictional-{i}").as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let mut store = Store::open(&dir.path().join("run")).unwrap();
    let inv = inventory::import(&mut store, &[archive], None, None, |_| {}).unwrap();
    save_candidates(&store, &inv, 10.0);
    let native = dir.path().join("native.py");
    executable(
        &native,
        r#"#!/usr/bin/python3
import json,sys
from pathlib import Path
counter=Path(__file__).with_suffix('.count')
print(json.dumps({'ready':'fixture'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if r['operation']=='scout':
  print(json.dumps({'faces':[],'ocr':[{'text':'Date: uncertain','box':[0.1,0.2,0.5,0.1],'confidence':0.5}]}),flush=True);continue
 n=int(counter.read_text()) if counter.exists() else 0
 counter.write_text(str(n+1))
 rows=[{'id':x['id'],'source_box':x['box'],'variants':[{'language_correction':b,'rows':[{'text':'Date: 25 April','confidence':1.0}]} for b in [False,True]]} for x in r['regions']]
 print(json.dumps({'method':'atlas-native-text-crop-1','regions':rows}),flush=True)
"#,
    );
    scouting::run(&store, &mut Worker::start(&native, &[]).unwrap(), |_| {}).unwrap();
    profile::freeze(&store).unwrap();
    let inference = dir.path().join("inference.py");
    executable(
        &inference,
        r#"#!/usr/bin/python3
import sys,json
from pathlib import Path
counter=Path(__file__).with_suffix('.count')
failed=Path(__file__).with_suffix('.failed')
fail_mode=Path(__file__).with_suffix('.fail').exists()
print(json.dumps({'ready':'atlas-guided-v3'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'measure' in r:
  print(json.dumps({'measurements':[{'id':x['id'],'input_tokens':100} for x in r['measure']]}),flush=True);continue
 if 'batch' not in r:
  allowed=json.loads(r['schema'])['properties']['findings']['items']['properties']['source_ids']['items']['enum']
  body={'findings':[{'description':'Fixture source finding.','status':'source_description','source_ids':allowed,'conflicting_source_ids':[],'alternatives':[]}],'limitations':[]}
  print(json.dumps({'id':r['id'],'body':body}),flush=True);continue
 results=[]
 for x in r['batch']:
  n=int(counter.read_text()) if counter.exists() else 0;counter.write_text(str(n+1))
  body={'medium':'photograph','layout':'single_scene','visible':[],'documentary':[],'uncertainties':[],'scene_context':{'settings':[]}}
  if fail_mode and not failed.exists(): failed.write_text(x['id'])
  results.append({'id':'wrong-source' if fail_mode and x['id']==failed.read_text() else x['id'],'body':body})
 print(json.dumps({'results':results}),flush=True)
"#,
    );
    if fail_first {
        fs::write(inference.with_extension("fail"), "fixture").unwrap();
    }
    let failed_count = i64::from(fail_first);
    let model = dir.path().join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), "{}").unwrap();
    let enrich = || visual::enrich(&store, &native, &inference, &model, 600, true, |_| {}).unwrap();
    assert_eq!(enrich()["successful"], 2 - failed_count);
    let config = store.get("visual_config").unwrap();
    let original = visual::records(&store).unwrap();
    let crops = verification::records(&store).unwrap();
    reconcile::run(&store, &inference, &model, true, |_| {}).unwrap();
    assert!(!reconcile::records(&store).unwrap().is_empty());
    // An interrupted native completion is charged at its request deadline on resume.
    store.seed("INSERT INTO runtime_ledger(phase,started_ms,status,detail) VALUES('visual-native-source',0,'running','fixture interruption')",[]).unwrap();
    let mut elapsed = visual::elapsed_seconds(&store).unwrap();
    for (percent, count, crop_count) in [(30.0, 6, 2), (60.0, 12, 3)] {
        expansion::apply(&store, percent).unwrap();
        assert!(reconcile::records(&store).unwrap().is_empty());
        assert_eq!(enrich()["successful"], count - failed_count);
        assert_eq!(
            fs::read_to_string(inference.with_extension("count")).unwrap(),
            (count + failed_count).to_string()
        );
        assert_eq!(
            fs::read_to_string(native.with_extension("count")).unwrap(),
            crop_count.to_string()
        );
        assert_eq!(store.get("visual_config").unwrap(), config);
        for (id, body) in &original {
            assert_eq!(visual::records(&store).unwrap()[id], *body);
        }
        for id in original.keys() {
            assert_eq!(verification::records(&store).unwrap()[id], crops[id]);
        }
        assert!(visual::elapsed_seconds(&store).unwrap() >= elapsed);
        elapsed = visual::elapsed_seconds(&store).unwrap();
        assert!(elapsed >= 90.0);
        let attempts: i64 = store
            .snapshot()
            .unwrap()
            .query_row(
                "SELECT sum(attempts) FROM visual_jobs WHERE phase='observe'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(attempts, count + failed_count);
        enrich();
        assert_eq!(
            fs::read_to_string(inference.with_extension("count")).unwrap(),
            (count + failed_count).to_string()
        );
    }
    let archived: i64 = store
        .snapshot()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM derived_plans WHERE kind='text-verification'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(archived, 2);
    let result: Value =
        serde_json::from_str(&store.get("text_verification_result").unwrap().unwrap()).unwrap();
    assert_eq!(result["planned_regions"], 3);
    assert_eq!(result["completed_regions"], 3);
    reconcile::refresh_plan(&store).unwrap();
    let result = reconcile::run(&store, &inference, &model, true, |_| {}).unwrap();
    assert!(result["attempts_used"].as_u64().unwrap() >= 2);
    // Exhausted run-wide time cannot be reclaimed by growing the sample or changing a flag.
    store.seed("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-observation',0,600000,'complete','fixture exhausted budget')",[]).unwrap();
    expansion::apply(&store, 100.0).unwrap();
    let native_count = || {
        store
            .snapshot()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM observations WHERE stage IN ('faces','ocr')",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    };
    let native_before = native_count();
    let stopped = visual::enrich(&store, &native, &inference, &model, 600, true, |_| {}).unwrap();
    assert_eq!(stopped["successful"], 12 - failed_count);
    assert!(stopped["unresolved_active"].as_i64().unwrap() > 0);
    assert_eq!(native_count(), native_before);
    let selected = profile::freeze(&store)
        .unwrap()
        .selected
        .into_iter()
        .map(|s| s.asset)
        .collect::<Vec<_>>();
    let mut standalone = Worker::start(&native, &[]).unwrap();
    scouting::run_selected(&store, &mut standalone, &selected, |_| {}).unwrap();
    verification::run(&store, &mut standalone, None, |_| {}).unwrap();
    assert_eq!(native_count(), native_before);
    assert_eq!(
        visual::status(&store).unwrap()["successful"],
        12 - failed_count
    );
    assert_eq!(
        fs::read_to_string(inference.with_extension("count")).unwrap(),
        (12 + failed_count).to_string()
    );
    assert_eq!(
        fs::read_to_string(native.with_extension("count")).unwrap(),
        "3"
    );
    assert!(visual::enrich(&store, &native, &inference, &model, 700, true, |_| {}).is_err());
    assert_eq!(store.get("visual_config").unwrap(), config);
}
