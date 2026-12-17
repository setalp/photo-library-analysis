use crate::{
    inventory,
    model::{Progress, digest},
    sampling::CandidatePlan,
    store::Store,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

mod feedback_replay;
mod identity;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Face {
    pub id: String,
    pub asset: String,
    pub index: usize,
    pub box_normalized: Vec<f64>,
    pub detection_confidence: f64,
    pub embedding: Vec<f64>,
    pub thumbnail: String,
    /// Shorter face-box side in scout-image pixels; absent from older workers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixels: Option<f64>,
    /// Laplacian variance of the aligned crop; absent from older workers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharpness: Option<f64>,
}
impl Face {
    /// Tiny or blurred faces give unreliable embeddings. They may join a clear
    /// group but must not start one or bridge two groups. Untuned heuristics.
    pub fn low_quality(&self) -> bool {
        self.pixels.is_some_and(|p| p < 40.0) || self.sharpness.is_some_and(|s| s < 20.0)
    }
}

pub fn plan(store: &Store) -> Result<CandidatePlan> {
    let id = store
        .get("candidates")?
        .context("Freeze candidate pools first")?;
    let body: String = store.sample_body(&id)?;
    Ok(serde_json::from_str(&body)?)
}

pub fn run(
    store: &Store,
    worker: &mut Worker,
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    let plan = plan(store)?;
    run_pools(
        store,
        worker,
        &plan.faces,
        &plan.ocr,
        &plan.animals,
        None,
        "visual-native-source",
        &mut progress,
    )
}

pub fn run_selected(
    store: &Store,
    worker: &mut Worker,
    ids: &[String],
    progress: impl FnMut(Progress),
) -> Result<Value> {
    let limit = crate::visual::configured_time_limit(store)?.unwrap_or(10800);
    run_selected_bounded(store, worker, ids, limit, progress)
}

pub(crate) fn run_selected_bounded(
    store: &Store,
    worker: &mut Worker,
    ids: &[String],
    max_seconds: u64,
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    store.write(|tx| Ok(tx.execute("UPDATE runtime_ledger SET elapsed_ms=COALESCE(elapsed_ms,90000),status='interrupted_upper_bound' WHERE phase='visual-native-source' AND status='running'",[])?))?;
    run_pools(
        store,
        worker,
        ids,
        ids,
        if crate::animals::enabled(store)? {
            ids
        } else {
            &[]
        },
        Some(max_seconds),
        "visual-native-source",
        &mut progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_pools(
    store: &Store,
    worker: &mut Worker,
    face_ids: &[String],
    ocr_ids: &[String],
    animal_ids: &[String],
    visual_limit: Option<u64>,
    phase: &str,
    progress: &mut impl FnMut(Progress),
) -> Result<Value> {
    if crate::animals::enabled(store)? && worker.version == crate::animals::NATIVE {
        return crate::animals::scout::run(
            store,
            worker,
            face_ids,
            ocr_ids,
            animal_ids,
            visual_limit,
            phase,
            progress,
        );
    }
    let unattended = crate::execution::unattended(store)?;
    if unattended && !worker.is_alive()? {
        worker.restart(std::time::Duration::from_secs(10))?;
    }
    ensure!(
        worker.is_alive()?,
        "Native worker is unavailable; restart to resume discovery"
    );
    if let Some(version) = store.get("scout_version")? {
        ensure!(
            version == worker.version,
            "Scouting worker changed; use a new run"
        );
    } else {
        store.write(|tx| tx.set("scout_version", &worker.version))?;
    }
    if crate::animals::enabled(store)? {
        crate::animals::scout::unavailable(store, animal_ids, &worker.version)?;
    }
    // The workspace lock proves no previous job is still writing. An interrupted
    // attempt already consumed its budget even when no response was committed.
    store.write(|tx| Ok(tx.execute("UPDATE observations SET status='failed',error='Interrupted before a durable response' WHERE status='running' AND version=? AND stage IN ('faces','ocr')",[&worker.version])?))?;
    let inv = store.inventory()?;
    let plan = plan(store)?;
    ensure!(
        inv.snapshot == plan.snapshot,
        "Inventory changed after candidate freeze"
    );
    let stages = [("faces", face_ids), ("ocr", ocr_ids)];
    let total = face_ids.len() + ocr_ids.len();
    let mut completed = 0;
    let mut reused = 0;
    let mut failed = 0;
    let mut attempted = 0;
    let start = Instant::now();
    let completing = crate::execution::enabled(store)?;
    let mut last_ocr_outage = None;
    let mut ocr_unavailable = false;
    let mut jobs: Vec<_> = stages
        .into_iter()
        .flat_map(|(stage, ids)| ids.iter().map(move |id| (stage, id)))
        .collect();
    if completing {
        jobs.sort_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0)));
    }
    // Adjacent face/OCR probes reuse the same verified cache file even when the
    // complete native pool is larger than the bounded cache.
    for (stage, id) in jobs {
        let request_id = digest(format!("{id}/{stage}/{}", worker.version).as_bytes());
        let previous: Option<(String, i64)> = store
            .db
            .query_row(
                "SELECT status,attempts FROM observations WHERE request_id=?",
                [&request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if previous.as_ref().is_some_and(|p| p.0 == "done") {
            reused += 1;
            completed += 1;
            continue;
        }
        if previous
            .as_ref()
            .is_some_and(|p| p.0 == "blocked" || p.1 >= 2)
        {
            failed += 1;
            completed += 1;
            continue;
        }
        if let Some(limit) = visual_limit
            && crate::visual::elapsed_seconds(store)? + 90.0 > limit as f64
        {
            continue;
        }
        if unattended && stage == "ocr" && ocr_unavailable {
            block_request(
                store,
                id,
                stage,
                &worker.version,
                "OCR backend was unavailable on consecutive photos",
            )?;
            failed += 1;
            completed += 1;
            continue;
        }
        if unattended && !worker.is_alive()? {
            worker.restart(std::time::Duration::from_secs(10))?;
        }
        attempted += 1;
        let asset = inv
            .assets
            .iter()
            .find(|a| a.id == *id)
            .context("Candidate asset missing")?;
        let attempts = previous.map(|p| p.1).unwrap_or(0) + 1;
        store.write(|tx| Ok(tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts) VALUES(?,?,?,?,'running',?) ON CONFLICT(request_id) DO UPDATE SET status='running',attempts=excluded.attempts",params![request_id,id,stage,worker.version,attempts])?))?;
        let mut request = || {
            inventory::extract(store,asset).and_then(|original|worker.request(&json!({"operation":"scout","path":original.path(),"faces":stage=="faces","ocr":stage=="ocr"}),90)).and_then(|body|checked_native(store,body,stage))
        };
        let result = if visual_limit.is_some() {
            crate::visual::measured(store, phase, &request_id, request)
        } else {
            request()
        };
        match result {
            Ok(body) => {
                if stage == "ocr" {
                    last_ocr_outage = None;
                }
                store.write(|tx| {
                    Ok(tx.execute(
                    "UPDATE observations SET status='done',body=?,error=NULL WHERE request_id=?",
                    params![serde_json::to_string(&body)?, request_id],
                )?)
                })?;
            }
            Err(e) => {
                let ocr_outage = stage == "ocr"
                    && (e.is::<crate::worker::OcrUnavailable>()
                        || e.is::<crate::worker::TransportFailure>());
                if !unattended
                    && (e.is::<crate::worker::OcrUnavailable>()
                        || (completing && inventory::source_access(&e)))
                {
                    inventory::defer_source(store, "observations", &request_id)?;
                    return Err(e);
                }
                failed += 1;
                store.write(|tx| {
                    Ok(tx.execute(
                        "UPDATE observations SET status='failed',error=? WHERE request_id=?",
                        params![format!("{e:#}"), request_id],
                    )?)
                })?;
                if unattended && ocr_outage {
                    ocr_unavailable = last_ocr_outage.is_some_and(|previous| previous != id);
                    last_ocr_outage = Some(id);
                } else if stage == "ocr" {
                    last_ocr_outage = None;
                }
            }
        }
        completed += 1;
        progress(Progress {
            stage: if completing {
                "native discovery".into()
            } else {
                stage.into()
            },
            completed,
            total,
            reused,
            failed,
            elapsed_seconds: start.elapsed().as_secs_f64(),
        });
        if !((unattended && stage == "ocr") || worker.is_alive()?) {
            return Err(crate::worker::NativeWorkerStopped(
                "Native worker stopped; committed evidence is saved and untouched sources remain queued. Restart to resume discovery",
            )
            .into());
        }
    }
    // Commit a completed native tranche so later stages reuse its recorded
    // attachment decisions. Initial failed scouts still
    // need their bounded retry before identities become reviewable.
    let ready = plan.faces.iter().map(|id| {
        store.db.query_row("SELECT count(*) FROM observations WHERE asset=? AND stage='faces' AND (status IN ('done','blocked') OR (status='failed' AND attempts>=2))", [id], |r| r.get::<_, i64>(0))
    }).collect::<rusqlite::Result<Vec<_>>>()?.into_iter().all(|n| n == 1);
    if ready {
        freeze_identity_base(store)?;
    }
    Ok(
        json!({"completed":completed,"total":total,"attempted":attempted,"reused":reused,"failed":failed,"elapsed_seconds":start.elapsed().as_secs_f64()}),
    )
}

pub(crate) fn block_request(
    store: &Store,
    asset: &str,
    stage: &str,
    version: &str,
    reason: &str,
) -> Result<()> {
    let request = digest(format!("{asset}/{stage}/{version}").as_bytes());
    store.write(|tx| Ok(tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,error) VALUES(?,?,?,?,'blocked',?) ON CONFLICT(request_id) DO UPDATE SET status='blocked',error=excluded.error WHERE observations.status!='done'",params![request,asset,stage,version,reason])?))?;
    Ok(())
}

/// The recognizer read text, but its rectangle is unsafe to crop or display.
pub(crate) fn text_only(row: &Value) -> bool {
    row["geometry_warning"] == "unusable_box" && row.get("box").is_none()
}

pub(crate) fn validate(body: &Value, stage: &str) -> Result<()> {
    if stage == "animals" {
        return crate::animals::validate(body);
    }
    ensure!(matches!(stage, "faces" | "ocr"), "Unknown native stage");
    let entries = body[stage]
        .as_array()
        .context("Missing native evidence array")?;
    for entry in entries {
        if stage == "ocr"
            && body["ocr_geometry_policy"] == crate::execution::OCR_GEOMETRY
            && text_only(entry)
        {
            ensure!(
                entry["text"].as_str().is_some_and(|s| !s.trim().is_empty()),
                "OCR text missing"
            );
            continue;
        }
        let b = entry["box"].as_array().context("Missing source region")?;
        ensure!(
            b.len() == 4
                && b.iter().all(|v| v
                    .as_f64()
                    .is_some_and(|n| n.is_finite() && (0.0..=1.0).contains(&n))),
            "Invalid source region"
        );
        if stage == "faces" {
            let embedding = entry["embedding"].as_array().context("Missing embedding")?;
            ensure!(
                embedding.len() == 128
                    && embedding
                        .iter()
                        .all(|v| v.as_f64().is_some_and(f64::is_finite)),
                "Invalid face embedding"
            );
        } else {
            ensure!(entry["text"].is_string(), "OCR text missing");
        }
    }
    Ok(())
}

/// Keep the native reading order. Only usable rectangles may leave this
/// boundary as a box. The audit retains the unmodified recognizer output.
pub fn checked_native(store: &Store, mut body: Value, stage: &str) -> Result<Value> {
    if stage == "ocr" && crate::execution::enabled(store)? {
        let margin = 0.05;
        let original = body["ocr"]
            .as_array()
            .context("Missing native OCR array")?
            .clone();
        let mut accepted = vec![];
        let mut rejected = vec![];
        let mut adjusted = vec![];
        let mut unlocated = vec![];
        for (index, row) in original.into_iter().enumerate() {
            if !row["text"].as_str().is_some_and(|s| !s.trim().is_empty()) {
                rejected
                    .push(json!({"index":index,"raw":row,"reason":"Missing or empty OCR text"}));
                continue;
            }
            let mut next = row.clone();
            let coords = row["box"]
                .as_array()
                .filter(|b| b.len() == 4)
                .and_then(|b| b.iter().map(Value::as_f64).collect::<Option<Vec<_>>>());
            let valid = coords.filter(|b| {
                b.iter().all(|x| x.is_finite())
                    && b[2] > 0.
                    && b[3] > 0.
                    && b[0] >= -margin
                    && b[1] >= -margin
                    && b[0] + b[2] <= 1. + margin
                    && b[1] + b[3] <= 1. + margin
            });
            if let Some(b) = valid {
                let x = b[0].clamp(0., 1.);
                let y = b[1].clamp(0., 1.);
                let w = (b[0] + b[2]).clamp(0., 1.) - x;
                let h = (b[1] + b[3]).clamp(0., 1.) - y;
                // Wide labels can overhang by more than 2% while nearly
                // all their text still lies on the image. Require a higher
                // visible fraction when clipping that larger overhang.
                let near_edge =
                    b[0] >= -0.02 && b[1] >= -0.02 && b[0] + b[2] <= 1.02 && b[1] + b[3] <= 1.02;
                let minimum = if near_edge { 0.8 } else { 0.9 };
                if w > 0. && h > 0. && w * h >= minimum * b[2] * b[3] {
                    if b[0] < 0. || b[1] < 0. || b[0] + b[2] > 1. || b[1] + b[3] > 1. {
                        next["box"] = json!([x, y, w, h]);
                    }
                    if next["box"] != row["box"] {
                        adjusted.push(json!({"index":index,"raw":row,"reason":"small image-edge overhang clipped; at least 80% of the original region remains visible"}));
                    }
                    accepted.push(next);
                    continue;
                }
            }
            next.as_object_mut().unwrap().remove("box");
            next["geometry_warning"] = json!("unusable_box");
            unlocated.push(json!({"index":index,"raw":row,"reason":"Text retained without a usable bounding box"}));
            accepted.push(next);
        }
        body["ocr"] = json!(accepted);
        body["ocr_geometry_policy"] = json!(crate::execution::OCR_GEOMETRY);
        if !rejected.is_empty() {
            body["rejected_regions"] = json!(rejected);
        }
        if !adjusted.is_empty() {
            body["normalized_regions"] = json!(adjusted);
        }
        if !unlocated.is_empty() {
            body["text_only_regions"] = json!(unlocated);
        }
    }
    validate(&body, stage)?;
    Ok(body)
}

pub fn records(store: &Store, stage: &str) -> Result<BTreeMap<String, Value>> {
    let mut result = BTreeMap::new();
    let mut stmt=store.db.prepare("SELECT asset,body FROM observations WHERE stage=? AND status='done' ORDER BY asset,request_id")?;
    for row in stmt.query_map([stage], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (id, body) = row?;
        ensure!(
            !result.contains_key(&id),
            "Multiple native versions present; use a coherent snapshot"
        );
        result.insert(id, serde_json::from_str(&body)?);
    }
    Ok(result)
}

pub fn faces(store: &Store) -> Result<Vec<Face>> {
    let mut faces = Vec::new();
    for (asset, body) in records(store, "faces")? {
        for (index, f) in body["faces"]
            .as_array()
            .context("Missing faces")?
            .iter()
            .enumerate()
        {
            faces.push(Face {
                id: format!("F{}", &digest(format!("{asset}/{index}").as_bytes())[..24]),
                asset: asset.clone(),
                index,
                box_normalized: serde_json::from_value(f["box"].clone())?,
                detection_confidence: f["detection_confidence"].as_f64().unwrap_or(0.0),
                embedding: serde_json::from_value(f["embedding"].clone())?,
                thumbnail: f["thumbnail"].as_str().unwrap_or("").into(),
                pixels: f["pixels"].as_f64(),
                sharpness: f["sharpness"].as_f64(),
            });
        }
    }
    faces.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(faces)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Person {
    pub id: String,
    pub label: Option<String>,
    pub owner: bool,
    pub faces: Vec<Face>,
    pub distinct_assets: usize,
    pub basis: String,
    #[serde(default)]
    pub different_from: Vec<String>,
}

impl Person {
    fn new(id: String, faces: Vec<Face>, basis: &str) -> Self {
        Self {
            id,
            label: None,
            owner: false,
            faces,
            distinct_assets: 0,
            basis: basis.into(),
            different_from: Vec::new(),
        }
    }
}

type Edit = (i64, String, Value);
fn active_edits(store: &Store) -> Result<Vec<Edit>> {
    let edits = store
        .feedback_rows()?
        .into_iter()
        .map(|(seq, action, body)| Ok((seq, action, serde_json::from_str(&body)?)))
        .collect::<Result<Vec<Edit>>>()?;
    let undone: BTreeSet<_> = edits
        .iter()
        .filter(|(_, a, _)| a == "undo")
        .filter_map(|(_, _, b)| b["seq"].as_i64())
        .collect();
    Ok(edits
        .into_iter()
        .filter(|(seq, action, _)| action != "undo" && !undone.contains(seq))
        .collect())
}

/// Rejections bind immutable face IDs, so renaming, splitting and merging cannot
/// silently remove a participant's different-person decision.
#[derive(Clone)]
struct Rejection {
    left: BTreeSet<String>,
    right: BTreeSet<String>,
}
fn rejections(edits: &[Edit]) -> Result<Vec<Rejection>> {
    edits
        .iter()
        .filter(|(_, action, _)| action == "reject")
        .map(|(_, _, body)| {
            Ok(Rejection {
                left: serde_json::from_value(body["left_faces"].clone())?,
                right: serde_json::from_value(body["right_faces"].clone())?,
            })
        })
        .collect()
}
fn conflicts(a: &[Face], b: &[Face], rejected: &[Rejection]) -> bool {
    rejected.iter().any(|r| {
        (a.iter().any(|f| r.left.contains(&f.id)) && b.iter().any(|f| r.right.contains(&f.id)))
            || (a.iter().any(|f| r.right.contains(&f.id))
                && b.iter().any(|f| r.left.contains(&f.id)))
    })
}

pub fn cosine(a: &[f64], b: &[f64]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return -1.0;
    }
    let norm = (a.iter().map(|x| x * x).sum::<f64>() * b.iter().map(|x| x * x).sum::<f64>()).sqrt();
    if norm <= 0.0 {
        return -1.0;
    }
    a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>() / norm
}

/// True only when the face scan is settled on every planned photo, read at
/// least one, and found no face at all, hidden or not. Only then may a run
/// continue without anyone marked as "This is me": there is no one to mark.
/// A photo whose scan failed for good (blocked, or out of retries) is ignored,
/// so one unreadable photo does not hold up a library with no faces. Hiding
/// every group, a scan still pending a retry, or a scan that read no photo at
/// all is not the same thing.
pub fn no_faces_found(store: &Store) -> Result<bool> {
    let _snapshot = store.snapshot()?;
    if store.get("candidates")?.is_none() {
        return Ok(false);
    }
    let planned = plan(store)?.faces;
    let mut read = 0;
    for asset in &planned {
        let (done, settled): (i64, i64) = store.db.query_row(
            "SELECT COALESCE(sum(status='done'),0),
                    COALESCE(sum(status='blocked' OR (status='failed' AND attempts>=2)),0)
             FROM observations WHERE asset=? AND stage='faces'",
            [asset],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if done > 0 {
            read += 1;
        } else if settled == 0 {
            return Ok(false);
        }
    }
    Ok(read > 0 && faces(store)?.is_empty())
}

pub fn people(store: &Store) -> Result<Vec<Person>> {
    let _snapshot = store.snapshot()?;
    people_with_base(store, false)
}

pub fn refinement_plan(
    store: &Store,
    persons: &[Person],
) -> Result<Vec<crate::face_clustering::Merge>> {
    let excluded = crate::evidence::excluded(store)?;
    // Keep recorded membership intact; an excluded face must not help justify an
    // automatic match or silently disappear from an undo record.
    let eligible: Vec<_> = persons
        .iter()
        .filter(|p| p.faces.iter().all(|f| !excluded.contains(&f.asset)))
        .cloned()
        .collect();
    Ok(crate::face_clustering::plan(&eligible))
}

/// Names the library owner already gave in Google Photos, per face group.
///
/// A photo with one detected face and one people tag is a near-certain label
/// for that face; such photos vote first, but one of them alone must agree
/// with the group's most common tag. Otherwise a tag present on at least half
/// of a group's photos (and at least two) is suggested. Photos excluded at
/// review do not vote. A suggestion is shown at review; it never names a
/// group by itself.
pub fn tag_suggestions(store: &Store, groups: &[Person]) -> Result<BTreeMap<String, String>> {
    if groups.is_empty() {
        return Ok(BTreeMap::new());
    }
    let Some(tags) = store.snapshot()?.people_tags()? else {
        return Ok(BTreeMap::new());
    };
    let excluded = crate::evidence::excluded(store)?;
    let tags: BTreeMap<&str, Vec<&str>> = tags
        .iter()
        .filter(|(asset, _)| !excluded.contains(*asset))
        .map(|(asset, names)| (asset.as_str(), names.iter().map(String::as_str).collect()))
        .collect();
    if tags.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut faces_per_asset = BTreeMap::<&str, usize>::new();
    for face in groups.iter().flat_map(|group| &group.faces) {
        *faces_per_asset.entry(&face.asset).or_default() += 1;
    }
    let leader = |counts: BTreeMap<&str, usize>| {
        let mut ranked: Vec<_> = counts.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        match ranked.as_slice() {
            [] => None,
            [(name, count)] => Some((name.to_string(), *count)),
            [(name, count), (_, next), ..] => (count > next).then(|| (name.to_string(), *count)),
        }
    };
    let mut suggestions = BTreeMap::new();
    for group in groups {
        let assets: BTreeSet<&str> = group.faces.iter().map(|f| f.asset.as_str()).collect();
        let (mut strong, mut weak) = (BTreeMap::new(), BTreeMap::new());
        for asset in &assets {
            let Some(names) = tags.get(asset) else {
                continue;
            };
            if names.len() == 1 && faces_per_asset.get(asset) == Some(&1) {
                *strong.entry(names[0]).or_insert(0) += 1;
            }
            for name in names {
                *weak.entry(*name).or_insert(0) += 1;
            }
        }
        let common = leader(weak.clone());
        let choice = leader(strong)
            .filter(|(name, count)| {
                *count >= 2 || common.as_ref().is_some_and(|(top, _)| top == name)
            })
            .or_else(|| common.filter(|(_, count)| *count >= 2 && count * 2 >= assets.len()));
        if let Some((name, _)) = choice {
            suggestions.insert(group.id.clone(), name);
        }
    }
    Ok(suggestions)
}

/// Face groups for the review screen, each with any Google Photos name.
pub fn people_for_review(store: &Store) -> Result<Value> {
    let _snapshot = store.snapshot()?;
    let groups = people(store)?;
    let names = tag_suggestions(store, &groups)?;
    let mut per_name = BTreeMap::<&str, usize>::new();
    for name in names.values() {
        *per_name.entry(name).or_default() += 1;
    }
    let mut rows = serde_json::to_value(&groups)?;
    for row in rows.as_array_mut().into_iter().flatten() {
        if let Some(name) = row["id"].as_str().and_then(|id| names.get(id)) {
            row["suggested_name"] = json!(name);
            // Other groups with this name: one person split across groups.
            row["same_name_groups"] = json!(per_name[name.as_str()] - 1);
        }
    }
    Ok(rows)
}

/// Similarity ranks human review candidates; it never merges or labels a face.
/// Groups carrying the same Google Photos name as the reference come first.
pub fn merge_suggestions(store: &Store, person: &str) -> Result<Value> {
    let _snapshot = store.snapshot()?;
    let excluded = crate::evidence::excluded(store)?;
    let groups = people(store)?;
    let names = tag_suggestions(store, &groups)?;
    let same_name = |id: &str| {
        names
            .get(person)
            .is_some_and(|name| names.get(id) == Some(name))
    };
    let reference = groups
        .iter()
        .find(|p| p.id == person)
        .context("Unknown person")?;
    let reference_faces: Vec<_> = reference
        .faces
        .iter()
        .filter(|f| !excluded.contains(&f.asset))
        .collect();
    let mut candidates = Vec::new();
    for group in &groups {
        if group.id == person || reference.different_from.contains(&group.id) {
            continue;
        }
        let mut best = None;
        for right in group.faces.iter().filter(|f| !excluded.contains(&f.asset)) {
            for left in &reference_faces {
                let score = cosine(&left.embedding, &right.embedding);
                if score.is_finite()
                    && best.is_none_or(|(prev, l, r)| {
                        score > prev || (score == prev && (&left.id, &right.id) < (l, r))
                    })
                {
                    best = Some((score, &left.id, &right.id));
                }
            }
        }
        if let Some((score, left, right)) = best {
            let mut row = json!({"person_id":group.id,"reference_face":left,"candidate_face":right,"similarity":score});
            if same_name(&group.id) {
                row["same_google_photos_name"] = json!(true);
            }
            candidates.push((score, &group.id, row));
        }
    }
    candidates.sort_by(|a, b| {
        same_name(b.1)
            .cmp(&same_name(a.1))
            .then(b.0.total_cmp(&a.0))
            .then(a.1.cmp(b.1))
    });
    // Every same-name group is suggested, even past the usual twelve.
    let named = candidates.iter().filter(|(_, id, _)| same_name(id)).count();
    let suggestions: Vec<_> = candidates
        .iter()
        .take_while(|(score, id, _)| same_name(id) || *score >= 0.35)
        .take(named.max(12))
        .map(|(_, _, row)| row)
        .collect();
    let ranked: Vec<_> = candidates.iter().map(|(_, _, row)| row).collect();
    Ok(
        json!({"person":person,"suggestions":suggestions,"ranked":ranked,"basis":"development similarity ranking for participant review; not an identity decision"}),
    )
}

pub fn freeze_identity_base(store: &Store) -> Result<()> {
    let tx = store.edit()?;
    people_with_base(store, true)?;
    tx.commit()?;
    Ok(())
}

/// The workflow saves this outcome and its undoable edit in one transaction.
pub(crate) fn refine_before_review(tx: &crate::store::WriteSession<'_>) -> Result<Value> {
    let store = tx.store();
    let has_feedback: bool =
        store
            .db
            .query_row("SELECT EXISTS(SELECT 1 FROM feedback)", [], |row| {
                row.get(0)
            })?;
    if has_feedback {
        return Ok(json!({"state":"review_started"}));
    }
    let persons = people_with_base(store, true)?;
    let merges = refinement_plan(store, &persons)?;
    let joined = merges
        .iter()
        .map(|merge| merge.members.len() - 1)
        .sum::<usize>();
    if joined > 0 {
        record_feedback(tx, "auto_group", regrouping_feedback(&merges))?;
    }
    Ok(
        json!({"state":"complete","groups_before":persons.len(),"groups_after":persons.len()-joined}),
    )
}

fn regrouping_feedback(merges: &[crate::face_clustering::Merge]) -> Value {
    json!({"version":crate::face_clustering::VERSION,"average":crate::face_clustering::AVERAGE,"strong":crate::face_clustering::STRONG,"merges":merges})
}

fn people_with_base(store: &Store, persist: bool) -> Result<Vec<Person>> {
    // Conservative complete-link hypotheses. This is a development policy,
    // never a validated identity claim or relationship label.
    if store.get("candidates")?.is_some() {
        let mut q = store.db.prepare(
            "SELECT asset FROM observations WHERE stage='faces' AND
             (status IN ('done','blocked') OR (status='failed' AND attempts>=2))
             GROUP BY asset HAVING count(*)=1",
        )?;
        let ready = q
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<BTreeSet<_>, _>>()?;
        ensure!(
            plan(store)?.faces.iter().all(|id| ready.contains(id)),
            "Finish face scouting before reviewing identities"
        );
    }
    identity::people(store, faces(store)?, persist)
}

pub fn feedback(store: &Store, action: &str, body: Value) -> Result<()> {
    let tx = store.edit()?;
    feedback_inner(&tx, action, body)?;
    tx.commit()?;
    Ok(())
}

fn feedback_inner(
    tx: &crate::store::WriteSession<'_>,
    action: &str,
    mut body: Value,
) -> Result<()> {
    let store = tx.store();
    crate::workflow::pipeline::ensure_identity_review_open(store)?;
    ensure!(
        [
            "name",
            "owner",
            "merge",
            "merge_many",
            "review_person",
            "split",
            "reject",
            "hide",
            "auto_group",
            "undo"
        ]
        .contains(&action),
        "Unsupported identity feedback"
    );
    let persons = people_with_base(store, true)?;
    match action {
        "auto_group" => {
            let merges = refinement_plan(store, &persons)?;
            ensure!(
                !merges.is_empty(),
                "No further groups meet the automatic matching safeguards"
            );
            body = regrouping_feedback(&merges);
        }
        "hide" => {
            let ids: Vec<String> = if let Some(ids) = body.get("people") {
                serde_json::from_value(ids.clone())?
            } else {
                vec![body["person"].as_str().context("Missing person")?.into()]
            };
            ensure!(
                !ids.is_empty() && ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
                "Choose distinct groups to ignore"
            );
            for id in ids {
                let person = persons
                    .iter()
                    .find(|p| p.id == id)
                    .context("Unknown person")?;
                // Resolve membership from the same transaction and keep each
                // dismissal as a separate, undoable feedback entry.
                record_feedback(
                    tx,
                    action,
                    json!({"person":id,"faces":person.faces.iter().map(|f| &f.id).collect::<Vec<_>>()}),
                )?;
            }
            return Ok(());
        }
        "owner" if body.get("person").is_some_and(Value::is_null) => {}
        "name" | "owner" => ensure!(
            persons
                .iter()
                .any(|p| Some(p.id.as_str()) == body["person"].as_str()),
            "Unknown person"
        ),
        "merge_many" | "review_person" => {
            let keep = body["keep"].as_str().context("Missing primary group")?;
            let remove: Vec<String> = serde_json::from_value(body["remove"].clone())?;
            if action == "review_person" {
                if let Some(owner) = body.get("owner") {
                    ensure!(owner.is_boolean(), "Invalid owner selection");
                }
                ensure!(
                    !remove.is_empty()
                        || body.get("label").is_some()
                        || body.get("owner").is_some(),
                    "Make a change before saving the review"
                );
            } else {
                ensure!(!remove.is_empty(), "Choose at least one group to merge");
            }
            let ids: BTreeSet<_> = std::iter::once(keep)
                .chain(remove.iter().map(String::as_str))
                .collect();
            ensure!(
                ids.len() == remove.len() + 1,
                "Each merge group must be distinct"
            );
            let selected: Vec<_> = persons
                .iter()
                .filter(|p| ids.contains(p.id.as_str()))
                .collect();
            ensure!(
                selected.len() == ids.len(),
                "A selected group changed; refresh before merging"
            );
            ensure!(
                selected
                    .iter()
                    .all(|p| p.different_from.iter().all(|id| !ids.contains(id.as_str()))),
                "Selected groups were marked as different people; undo that decision before merging"
            );
            if let Some(label) = body.get("label") {
                ensure!(
                    label.is_string() && label.as_str().unwrap().chars().count() <= 120,
                    "The name must be at most 120 characters"
                );
            }
            // Merging a named group into an unnamed one with the name field
            // left blank keeps the merged group's name: a blank field there
            // means no name was typed, not that the name should be removed.
            // With several different names merged, the blank stays blank.
            let blank = body["label"].as_str().is_some_and(|l| l.trim().is_empty());
            let keep_named = selected
                .iter()
                .any(|p| p.id == keep && p.label.as_deref().is_some_and(|l| !l.trim().is_empty()));
            if blank && !remove.is_empty() && !keep_named {
                let names: BTreeSet<&str> = selected
                    .iter()
                    .filter(|p| p.id != keep)
                    .filter_map(|p| p.label.as_deref())
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect();
                if names.len() == 1 {
                    body["label"] = json!(names.first().unwrap());
                }
            }
        }
        "merge" => {
            for key in ["keep", "remove"] {
                ensure!(
                    persons
                        .iter()
                        .any(|p| Some(p.id.as_str()) == body[key].as_str()),
                    "Unknown merge identity"
                );
            }
            ensure!(
                body["keep"] != body["remove"],
                "Cannot merge an identity with itself"
            );
            let left = persons
                .iter()
                .find(|p| Some(p.id.as_str()) == body["keep"].as_str())
                .unwrap();
            ensure!(
                !left.different_from.iter().any(|id| body["remove"] == *id),
                "These faces were marked as different people; undo that decision before merging"
            );
        }
        "reject" => {
            let left = persons
                .iter()
                .find(|p| Some(p.id.as_str()) == body["left"].as_str())
                .context("Unknown left identity")?;
            let right = persons
                .iter()
                .find(|p| Some(p.id.as_str()) == body["right"].as_str())
                .context("Unknown right identity")?;
            ensure!(
                left.id != right.id,
                "Split an incorrect face before marking two groups as different people"
            );
            ensure!(
                !left.different_from.contains(&right.id),
                "These groups are already marked as different people"
            );
            body["left_faces"] = json!(left.faces.iter().map(|f| &f.id).collect::<Vec<_>>());
            body["right_faces"] = json!(right.faces.iter().map(|f| &f.id).collect::<Vec<_>>());
        }
        "split" => ensure!(
            persons.iter().any(|p| p.faces.len() > 1
                && p.faces
                    .iter()
                    .any(|f| Some(f.id.as_str()) == body["face"].as_str())),
            "Face is not in a splittable group"
        ),
        "undo" => {
            let seq = body["seq"].as_i64().context("Missing feedback sequence")?;
            let exists: i64 = store.db.query_row(
                "SELECT count(*) FROM feedback WHERE seq=? AND action<>'undo'",
                [seq],
                |r| r.get(0),
            )?;
            ensure!(exists == 1, "Feedback action cannot be undone");
        }
        _ => {}
    }
    record_feedback(tx, action, body)
}

fn record_feedback(tx: &crate::store::WriteSession<'_>, action: &str, body: Value) -> Result<()> {
    tx.append_feedback(action, &body)
}

pub fn undo_last(store: &Store) -> Result<()> {
    let tx = store.edit()?;
    crate::workflow::pipeline::ensure_identity_review_open(store)?;
    let rows: Vec<_> = store.feedback_rows()?.into_iter().rev().collect();
    let mut undone = BTreeSet::new();
    for (_, action, body) in &rows {
        if action == "undo"
            && let Some(seq) = serde_json::from_str::<Value>(body)?["seq"].as_i64()
        {
            undone.insert(seq);
        }
    }
    let seq = rows
        .iter()
        .find(|(seq, action, _)| action != "undo" && !undone.contains(seq))
        .map(|r| r.0)
        .context("No identity edit is available to undo")?;
    feedback_inner(&tx, "undo", json!({"seq":seq}))?;
    tx.commit()?;
    Ok(())
}
