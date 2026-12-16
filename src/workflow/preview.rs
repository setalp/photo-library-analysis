//! A bounded image preview before review. A byte-identical input can be reused
//! after the final selection, including the original model response.
use crate::{
    evidence, inventory,
    model::{Progress, digest},
    sampling, scouting,
    store::Store,
    visual,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Instant,
};

const PHASE: &str = "image-preview";
pub(crate) const KEY: &str = "image_preview_selection";

/// Preview photos for a sample share: a twentieth, at most 24.
pub(crate) fn planned_count(target: usize) -> usize {
    target.div_ceil(20).min(24)
}

pub(crate) fn records(store: &Store) -> Result<BTreeMap<String, Value>> {
    visual::supplemental_records(store, PHASE, None)
}

pub(crate) fn run(
    store: &Store,
    inference: &Path,
    model: &Path,
    mut send: impl FnMut(Progress),
) -> Result<Value> {
    let inv = evidence::active_inventory(store)?;
    let excluded = evidence::excluded(store)?;
    let ids: Vec<String> = if let Some(saved) = store.get(KEY)? {
        serde_json::from_str(&saved)?
    } else {
        let candidates = scouting::plan(store)?;
        let face: BTreeSet<_> = candidates.faces.iter().collect();
        let ocr: BTreeSet<_> = candidates.ocr.iter().collect();
        let eligible: Vec<_> = inv
            .assets
            .iter()
            .filter(|a| face.contains(&a.id) && ocr.contains(&a.id))
            .collect();
        // A focused sample is chosen from reviewed people, not from preview
        // scenes: measured on a real run, its preview fed no finding.
        let count = if crate::profile::will_focus(store)? {
            0
        } else {
            planned_count(candidates.target)
        };
        let ids: Vec<_> = sampling::reviewed_order(&eligible, "review-preview")
            .into_iter()
            .take(count)
            .collect();
        store.write(|tx| tx.set(KEY, &serde_json::to_string(&ids)?))?;
        ids
    };
    let version = super::observation_contract(store)?;
    let faces = scouting::faces(store)?;
    let ocr = crate::verification::records(store)?;
    let clues = super::document_clues(store, &ocr)?;
    let start = Instant::now();
    let mut done = 0;
    let mut failed = 0;
    let mut reused = 0;
    let mut worker = None;
    let active: Vec<_> = ids.iter().filter(|s| !excluded.contains(*s)).collect();
    for source in &active {
        let source = *source;
        let asset = inv
            .assets
            .iter()
            .find(|a| &a.id == source)
            .context("Missing preview photo")?;
        let mut context = super::image_context(
            store,
            &faces
                .iter()
                .filter(|f| &f.asset == source)
                .cloned()
                .collect::<Vec<_>>(),
            ocr.get(source).unwrap_or(&json!({"ocr":[]})),
        )?;
        crate::animals::scene::context(store, source, &mut context)?;
        super::add_document_clues(&mut context, clues.get(source));
        super::add_owner_context(&mut context, Some(asset));
        super::add_capture_context(&mut context, Some(asset));
        let context_body = context.to_string();
        let job = digest(format!("{PHASE}/{source}/{version}/{context_body}").as_bytes());
        let state: Option<String> = store
            .db
            .query_row("SELECT status FROM visual_jobs WHERE id=?", [&job], |r| {
                r.get(0)
            })
            .optional()?;
        if state.as_deref() == Some("done") {
            done += 1;
            reused += 1;
            continue;
        }
        if state.is_some() {
            if matches!(state.as_deref(), Some("running" | "queued")) {
                crate::execution::recover_interrupted_jobs(
                    store,
                    "UPDATE visual_jobs SET status='failed',error=COALESCE(error,'Preview interrupted') WHERE id=?",
                    [&job],
                )?;
            } else {
                store.write(|tx| Ok(tx.execute("UPDATE visual_jobs SET status='failed',error=COALESCE(error,'Preview interrupted') WHERE id=?", [&job])?))?;
            }
            failed += 1;
            continue;
        }
        let original = match inventory::extract(store, asset) {
            Ok(original) => original,
            Err(error) if crate::execution::unattended(store)? => {
                store.write(|tx| Ok(tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,error) VALUES(?,?,?,?,'failed',0,?,?)",params![job,source,PHASE,version,context_body,format!("Preview source unavailable: {error:#}")])?))?;
                failed += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        if worker.is_none() {
            let loaded = Worker::start(
                inference,
                &["--model".into(), model.to_string_lossy().into_owned()],
            )?;
            ensure!(
                loaded.version == "atlas-guided-v3",
                "Unexpected preview worker"
            );
            worker = Some(loaded);
        }
        let worker = worker.as_mut().unwrap();
        let request = crate::visual::observation_request(
            &job,
            original.path(),
            &context,
            &super::observation_schema(&context)?,
            1200,
        )?;
        store.write(|tx| Ok(tx.execute(
            "INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context) VALUES(?,?,?,?,'running',1,?)",
            params![job,source,PHASE,version,context_body],
        )?))?;
        let result = (|| {
            let measure = worker.request(&json!({"measure":[request.clone()]}), 60)?;
            let row = &measure["measurements"][0];
            ensure!(
                row["id"] == job
                    && row["error"].is_null()
                    && row["input_tokens"]
                        .as_i64()
                        .is_some_and(|n| (1..=8192).contains(&n)),
                "Invalid or oversized preview input"
            );
            let response = visual::measured(store, PHASE, &job, || {
                worker.request(&json!({"batch":[request]}), 240)
            })?;
            let row = &response["results"][0];
            ensure!(
                row["id"] == job && row["error"].is_null(),
                "Invalid preview response"
            );
            visual::save_response(store, &job, row)?;
            Ok(serde_json::to_value(super::validate_observation(
                store,
                &row["body"],
                &context,
            )?)?)
        })();
        if result.is_ok() {
            done += 1;
        } else {
            failed += 1;
        }
        visual::save_result(store, &job, result)?;
        send(Progress {
            stage: "Analyzing preview photos".into(),
            completed: done + failed,
            total: active.len(),
            reused,
            failed,
            elapsed_seconds: start.elapsed().as_secs_f64(),
        });
        if !worker.is_alive()? {
            return Ok(json!({"state":"interrupted","done":done,"failed":failed}));
        }
    }
    Ok(
        json!({"state":if failed == 0 {"complete"} else {"complete_with_gaps"},"done":done,"failed":failed,"total":active.len()}),
    )
}
