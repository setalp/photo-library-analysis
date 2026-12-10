//! Bounded native crop checks on uncertain text inside the frozen visual sample.
use crate::{
    evidence, inventory,
    model::{Progress, digest},
    profile, scouting,
    store::{Store, atomic_write},
    visual,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

const POLICY: &str = "atlas-text-verification-1";
const REQUEST_SECONDS: u64 = 30;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Region {
    pub id: String,
    pub source_box: Value,
    pub original_text: String,
    pub original_confidence: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub asset: String,
    pub regions: Vec<Region>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub version: String,
    pub source_revision: String,
    pub jobs: Vec<Job>,
    pub region_limit: usize,
    pub max_repairs: usize,
    pub max_seconds: u64,
}

type RequestKey = (String, String);

pub(crate) struct Observation {
    pub status: String,
    body: Option<String>,
    attempts: i64,
}

fn request_id(asset: &str, version: &str) -> String {
    digest(format!("{asset}/{version}").as_bytes())
}

/// Collect results keyed by the hash of the exact saved crop plan.
pub(crate) fn observations(store: &Store) -> Result<BTreeMap<RequestKey, Option<Observation>>> {
    let mut results = BTreeMap::new();
    let mut add_plan = |plan: Plan, version: &str| {
        for job in plan.jobs {
            let id = request_id(&job.asset, version);
            results.insert((job.asset, id), None);
        }
    };
    if let Some(raw) = store.get("text_verification_plan")? {
        add_plan(serde_json::from_str(&raw)?, &digest(raw.as_bytes()));
    }
    let mut q = store
        .db
        .prepare("SELECT id,body FROM derived_plans WHERE kind='text-verification'")?;
    for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (version, body) = row?;
        let mut body: Value = serde_json::from_str(&body)?;
        add_plan(serde_json::from_value(body["plan"].take())?, &version);
    }
    let mut q = store.db.prepare("SELECT asset,request_id,status,body,attempts FROM observations WHERE stage='ocr-verify' ORDER BY rowid")?;
    for row in q.query_map([], |r| {
        Ok((
            (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
        ))
    })? {
        let (key, status, body, attempts) = row?;
        results.insert(
            key,
            Some(Observation {
                status,
                body,
                attempts,
            }),
        );
    }
    Ok(results)
}

fn same_box(left: &Value, right: &Value) -> bool {
    let (Some(a), Some(b)) = (left.as_array(), right.as_array()) else {
        return false;
    };
    a.len() == 4
        && b.len() == 4
        && a.iter().zip(b).all(|(x, y)| {
            x.as_f64()
                .zip(y.as_f64())
                .is_some_and(|(x, y)| (x - y).abs() <= 8.0 * f64::EPSILON)
        })
}

pub fn make_plan(
    selected: &[String],
    ocr: &BTreeMap<String, Value>,
    source_revision: String,
) -> Plan {
    make_plan_with_limit(
        selected,
        ocr,
        source_revision,
        selected.len().div_ceil(5).clamp(1, 64),
    )
}
fn make_plan_with_limit(
    selected: &[String],
    ocr: &BTreeMap<String, Value>,
    source_revision: String,
    region_limit: usize,
) -> Plan {
    let mut candidates = Vec::new();
    for asset in selected {
        for (i, row) in ocr
            .get(asset)
            .into_iter()
            .flat_map(|b| b["ocr"].as_array())
            .flatten()
            .enumerate()
        {
            let Some(confidence) = row["confidence"].as_f64().filter(|c| *c >= 0.0 && *c < 0.8)
            else {
                continue;
            };
            let Some(text) = row["text"].as_str().filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            let Some(b) = row["box"].as_array().filter(|b| b.len() == 4) else {
                continue;
            };
            let Some(b) = b.iter().map(Value::as_f64).collect::<Option<Vec<_>>>() else {
                continue;
            };
            if !b.iter().all(|n| n.is_finite() && (0.0..=1.0).contains(n))
                || b[2] <= 0.0
                || b[3] <= 0.0
                || b[0] + b[2] > 1.000001
                || b[1] + b[3] > 1.000001
            {
                continue;
            }
            let label = text.contains([':', '：']);
            let digits = text.chars().any(char::is_numeric);
            let priority = match (label, digits) {
                (true, true) => 0,
                (_, true) => 1,
                (true, _) => 2,
                _ => 3,
            };
            candidates.push((
                priority,
                asset.clone(),
                i,
                Region {
                    id: format!("T{}", i + 1),
                    source_box: row["box"].clone(),
                    original_text: text.into(),
                    original_confidence: confidence,
                },
            ));
        }
    }
    candidates.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
    let mut jobs = BTreeMap::<String, Vec<Region>>::new();
    let mut count = 0;
    for (_, asset, _, region) in candidates {
        if count >= region_limit {
            break;
        }
        let rows = jobs.entry(asset).or_default();
        if rows.len() < 2 {
            rows.push(region);
            count += 1;
        }
    }
    let jobs: Vec<_> = jobs
        .into_iter()
        .map(|(asset, regions)| Job { asset, regions })
        .collect();
    Plan {
        version: POLICY.into(),
        source_revision,
        region_limit,
        max_repairs: jobs.len().div_ceil(5),
        max_seconds: 120,
        jobs,
    }
}

pub fn validate(response: &Value, job: &Job) -> Result<Value> {
    ensure!(
        response["method"] == "atlas-native-text-crop-1",
        "Unexpected crop recognition method"
    );
    let rows = response["regions"]
        .as_array()
        .context("Missing crop results")?;
    ensure!(
        rows.len() == job.regions.len(),
        "Missing or duplicate crop results"
    );
    let mut decisions = Vec::new();
    for region in &job.regions {
        let matches: Vec<_> = rows.iter().filter(|r| r["id"] == region.id).collect();
        ensure!(matches.len() == 1, "Wrong crop source reference");
        let row = matches[0];
        ensure!(
            same_box(&row["source_box"], &region.source_box),
            "Crop source geometry changed"
        );
        let variants = row["variants"]
            .as_array()
            .context("Missing recognition variants")?;
        ensure!(
            variants.len() == 2,
            "Expected two bounded recognition variants"
        );
        let mut readings = Vec::new();
        for correction in [false, true] {
            let matching: Vec<_> = variants
                .iter()
                .filter(|v| v["language_correction"] == correction)
                .collect();
            ensure!(matching.len() == 1, "Missing recognition setting");
            let rows = matching[0]["rows"]
                .as_array()
                .context("Missing variant text")?;
            let reading = if rows.len() == 1 {
                rows[0]["text"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.chars().count() <= 350)
                    .zip(
                        rows[0]["confidence"]
                            .as_f64()
                            .filter(|c| (0.0..=1.0).contains(c)),
                    )
                    .map(|(text, confidence)| (text.to_string(), confidence))
            } else {
                None
            };
            readings.push(reading);
        }
        let normalize = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let accepted = match (&readings[0], &readings[1]) {
            (Some(a), Some(b)) => {
                normalize(&a.0) == normalize(&b.0)
                    && a.1 >= 0.3
                    && b.1 >= 0.8
                    && b.1 > region.original_confidence
            }
            _ => false,
        };
        let (text, confidence) = if accepted {
            readings[1].clone().unwrap()
        } else {
            (region.original_text.clone(), region.original_confidence)
        };
        decisions.push(json!({"id":region.id,"source_box":region.source_box,"original_text":region.original_text,"original_confidence":region.original_confidence,"text":text,"confidence":confidence,"status":if accepted {"crop_agreement_unverified"}else{"unresolved"},"reason":if accepted {"Native-scale crop readings agree with and without language correction; correlated OCR agreement is not ground truth"}else{"Crop readings disagree, remain uncertain, or do not isolate one line; original reading retained"}}));
    }
    Ok(json!({"policy":POLICY,"regions":decisions,"raw":response}))
}

pub fn crop_records(store: &Store) -> Result<BTreeMap<String, Value>> {
    let mut crops = BTreeMap::<String, Value>::new();
    for ((asset, _), row) in observations(store)? {
        if let Some(row) = row.filter(|row| row.status == "done") {
            let body: Value = serde_json::from_str(&row.body.context("Missing crop result")?)?;
            ensure!(
                crops.insert(asset, body).is_none(),
                "Multiple independent crop plans for one source"
            );
        }
    }
    Ok(crops)
}

pub fn records(store: &Store) -> Result<BTreeMap<String, Value>> {
    let mut original = scouting::records(store, "ocr")?;
    for (asset, body) in crop_records(store)? {
        let Some(source) = original.get_mut(&asset) else {
            continue;
        };
        for decision in body["regions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["status"] == "crop_agreement_unverified")
        {
            let i = decision["id"]
                .as_str()
                .and_then(|s| s.strip_prefix('T'))
                .and_then(|s| s.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
                .context("Invalid saved crop reference")?;
            let row = source["ocr"]
                .as_array_mut()
                .and_then(|rows| rows.get_mut(i))
                .context("Saved crop has no original OCR region")?;
            ensure!(
                row["text"] == decision["original_text"]
                    && same_box(&row["box"], &decision["source_box"]),
                "Original OCR changed after crop verification"
            );
            row["text"] = decision["text"].clone();
            row["confidence"] = decision["confidence"].clone();
            row["verification"] = decision.clone();
        }
    }
    Ok(original)
}

pub fn run(
    store: &Store,
    worker: &mut Worker,
    visual_limit: Option<u64>,
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    let visual_limit = match (visual_limit, visual::configured_time_limit(store)?) {
        (Some(requested), Some(saved)) => Some(requested.min(saved)),
        (requested, saved) => requested.or(saved),
    };
    let sample = profile::freeze(store)?;
    let selected: Vec<_> = sample.selected.iter().map(|s| s.asset.clone()).collect();
    let original = scouting::records(store, "ocr")?;
    let sample_id = store.get("visual_sample")?.context("Missing sample")?;
    let revision_for = |id: &str, ids: &[String]| -> Result<String> {
        let sources: BTreeMap<_, _> = original.iter().filter(|(id, _)| ids.contains(id)).collect();
        Ok(digest(
            serde_json::to_string(&json!({"sample":id,"ocr":sources,"worker":worker.version}))?
                .as_bytes(),
        ))
    };
    let revision = revision_for(&sample_id, &selected)?;
    let mut previous_regions = 0usize;
    let mut previous_jobs = 0usize;
    let mut considered = std::collections::BTreeSet::<String>::new();
    let mut q = store
        .db
        .prepare("SELECT body FROM derived_plans WHERE kind='text-verification'")?;
    for row in q.query_map([], |r| r.get::<_, String>(0))? {
        let row: Value = serde_json::from_str(&row?)?;
        let p: Plan = serde_json::from_value(row["plan"].clone())?;
        previous_regions += p.jobs.iter().map(|j| j.regions.len()).sum::<usize>();
        previous_jobs += p.jobs.len();
        considered.extend(serde_json::from_value::<Vec<String>>(
            row["considered_assets"].clone(),
        )?);
    }
    let mut saved_plan = store.get("text_verification_plan")?;
    if let Some(saved) = saved_plan.as_ref() {
        let p: Plan = serde_json::from_str(saved)?;
        ensure!(p.version == POLICY, "Crop policy changed; use a fresh run");
        if p.source_revision != revision {
            let completed = store
                .get("text_verification_result")?
                .context("Resume current crop preparation before expanding")?;
            let old = crate::expansion::history(store)?
                .into_iter()
                .find(|(id, s)| {
                    let ids: Vec<_> = s.selected.iter().map(|s| s.asset.clone()).collect();
                    revision_for(id, &ids).is_ok_and(|r| r == p.source_revision)
                })
                .context("Crop verification inputs changed outside an approved sample expansion")?;
            ensure!(old.0 != sample_id, "Crop source context changed");
            let old_ids: Vec<_> = old.1.selected.iter().map(|s| s.asset.clone()).collect();
            let archive = json!({"plan":p,"result":serde_json::from_str::<Value>(&completed)?,"sample":old.0,"considered_assets":old_ids});
            // Archive and replace the plan atomically below; no old contexts are reinspected.
            previous_regions += p.jobs.iter().map(|j| j.regions.len()).sum::<usize>();
            previous_jobs += p.jobs.len();
            considered.extend(old_ids);
            let fresh: Vec<_> = selected
                .iter()
                .filter(|id| !considered.contains(*id))
                .cloned()
                .collect();
            let mut next = make_plan_with_limit(
                &fresh,
                &original,
                revision.clone(),
                selected
                    .len()
                    .div_ceil(5)
                    .clamp(1, 64)
                    .saturating_sub(previous_regions),
            );
            next.max_repairs = (previous_jobs + next.jobs.len()).div_ceil(5);
            let tx = store.edit()?;
            tx.execute(
                "INSERT OR IGNORE INTO derived_plans VALUES(?,'text-verification',?,?)",
                params![
                    digest(saved.as_bytes()),
                    p.source_revision,
                    archive.to_string()
                ],
            )?;
            tx.execute(
                "UPDATE state SET value=? WHERE key='text_verification_plan'",
                [serde_json::to_string(&next)?],
            )?;
            tx.execute("DELETE FROM state WHERE key='text_verification_result'", [])?;
            tx.commit()?;
            saved_plan = Some(serde_json::to_string(&next)?);
        }
    }
    let raw_plan = match saved_plan {
        Some(saved) => saved,
        None => {
            let raw = serde_json::to_string(&make_plan(&selected, &original, revision))?;
            store.write(|tx| tx.set("text_verification_plan", &raw))?;
            raw
        }
    };
    let plan: Plan = serde_json::from_str(&raw_plan)?;
    atomic_write(
        &store.root.join("text-verification-plan.json"),
        &serde_json::to_vec_pretty(&plan)?,
    )?;
    let version = digest(raw_plan.as_bytes());
    // Once preparation returns, later exclusion restores or resume must not
    // change contexts underneath already scheduled visual jobs.
    if let Some(saved) = store.get("text_verification_result")? {
        return Ok(serde_json::from_str(&saved)?);
    }
    store.write(|tx| Ok(tx.execute("UPDATE observations SET status='failed',error='Interrupted crop check' WHERE stage='ocr-verify' AND status='running'",[])?))?;
    store.write(|tx| Ok(tx.execute("UPDATE runtime_ledger SET elapsed_ms=30000,status='interrupted_upper_bound' WHERE phase='visual-text-verification' AND status='running'",[])?))?;
    let elapsed = || -> Result<f64> {
        Ok(store.db.query_row("SELECT COALESCE(sum(elapsed_ms),0) FROM runtime_ledger WHERE phase='visual-text-verification'",[],|r|r.get::<_,i64>(0))? as f64/1000.0)
    };
    let excluded = evidence::excluded(store)?;
    let inv = store.inventory()?;
    let started = Instant::now();
    let completion_first = crate::execution::enabled(store)?;
    let unattended = crate::execution::unattended(store)?;
    let mut last_backend_failure: Option<&str> = None;
    let mut backend_unavailable = false;
    'passes: for pass in 0..2 {
        for job in &plan.jobs {
            if excluded.contains(&job.asset) {
                continue;
            }
            let id = request_id(&job.asset, &version);
            let previous: Option<(String, i64)> = store
                .db
                .query_row(
                    "SELECT status,attempts FROM observations WHERE stage='ocr-verify' AND request_id=?",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (status, attempts) = previous.unwrap_or(("queued".into(), 0));
            if status == "done"
                || attempts >= 2
                || (pass == 0 && attempts > 0)
                || (pass == 1 && attempts == 0)
            {
                continue;
            }
            if elapsed()? + REQUEST_SECONDS as f64 > plan.max_seconds as f64 {
                break 'passes;
            }
            if let Some(limit) = visual_limit
                && visual::elapsed_seconds(store)? + REQUEST_SECONDS as f64 > limit as f64
            {
                break;
            }
            if pass == 1 {
                let repairs = observations(store)?
                    .into_values()
                    .flatten()
                    .map(|r| (r.attempts - 1).max(0))
                    .sum::<i64>();
                if !completion_first && repairs >= plan.max_repairs as i64 {
                    break;
                }
            }
            if !worker.is_alive()? {
                if !completion_first {
                    return Err(crate::worker::NativeWorkerStopped(
                        "Native worker stopped; crop checks can resume",
                    )
                    .into());
                }
                if worker.restart(std::time::Duration::from_secs(5)).is_err() {
                    backend_unavailable = true;
                    break 'passes;
                }
            }
            store.write(|tx| Ok(tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts) VALUES(?,?,'ocr-verify',?,'running',?) ON CONFLICT(request_id) DO UPDATE SET status='running',attempts=excluded.attempts",params![id,job.asset,version,attempts+1])?))?;
            let result = visual::measured(store, "visual-text-verification", &id, || {
                let asset = inv
                    .assets
                    .iter()
                    .find(|a| a.id == job.asset)
                    .context("Selected crop source missing")?;
                let file = inventory::extract(store, asset)?;
                let response=worker.request(&json!({"operation":"verify-ocr","path":file.path(),"regions":job.regions.iter().map(|r|json!({"id":r.id,"box":r.source_box})).collect::<Vec<_>>()}),REQUEST_SECONDS)?;
                validate(&response, job)
            });
            match result {
                Ok(body) => {
                    last_backend_failure = None;
                    store.write(|tx| Ok(tx.execute("UPDATE observations SET status='done',body=?,error=NULL WHERE request_id=?",params![body.to_string(),id])?))?;
                }
                Err(error) => {
                    let vision_failed = error.is::<crate::worker::OcrUnavailable>();
                    if (vision_failed && !completion_first)
                        || (completion_first && !unattended && inventory::source_access(&error))
                    {
                        inventory::defer_source(store, "observations", &id)?;
                        return Err(error);
                    }
                    store.write(|tx| {
                        Ok(tx.execute(
                            "UPDATE observations SET status='failed',error=? WHERE request_id=?",
                            params![format!("{error:#}"), id],
                        )?)
                    })?;
                    if vision_failed || error.is::<crate::worker::TransportFailure>() {
                        if completion_first
                            && last_backend_failure.is_some_and(|asset| asset != job.asset)
                        {
                            backend_unavailable = true;
                            break 'passes;
                        }
                        last_backend_failure = Some(&job.asset);
                    } else {
                        last_backend_failure = None;
                    }
                }
            }
            let rows = observations(store)?;
            let done = rows
                .values()
                .flatten()
                .filter(|r| r.status == "done")
                .count();
            let failed = rows
                .values()
                .flatten()
                .filter(|r| r.status == "failed")
                .count();
            progress(Progress {
                stage: "text-verification".into(),
                completed: done,
                total: previous_jobs + plan.jobs.len(),
                reused: 0,
                failed,
                elapsed_seconds: started.elapsed().as_secs_f64(),
            });
            if !completion_first && !worker.is_alive()? {
                break;
            }
        }
        if !completion_first && !worker.is_alive()? {
            break;
        }
    }
    if !(completion_first || worker.is_alive()?) {
        return Err(crate::worker::NativeWorkerStopped(
            "Native worker stopped; resume crop checks before visual observation",
        )
        .into());
    }
    let completed = crop_records(store)?;
    let decisions: Vec<_> = completed
        .values()
        .flat_map(|v| v["regions"].as_array().into_iter().flatten())
        .collect();
    let epoch_regions = plan.jobs.iter().map(|j| j.regions.len()).sum::<usize>();
    let planned_regions = previous_regions + epoch_regions;
    let result = json!({"planned_regions":planned_regions,"region_limit":selected.len().div_ceil(5).clamp(1,64),"epoch_planned_regions":epoch_regions,"completed_regions":decisions.len(),"unchecked_regions":planned_regions.saturating_sub(decisions.len()),"backend_unavailable":backend_unavailable,"accepted_readings":decisions.iter().filter(|r|r["status"]=="crop_agreement_unverified").count(),"elapsed_seconds":elapsed()?,"max_seconds":plan.max_seconds,"quality":"Correlated native OCR agreement; unchecked regions retain the original OCR"});
    store.write(|tx| tx.set("text_verification_result", &result.to_string()))?;
    Ok(result)
}
