//! One oriented decode per source; each requested stage has its own retry history.
use super::{NATIVE, PROTOCOL, SCHEMA};
use crate::{
    inventory,
    model::{Progress, digest},
    scouting,
    store::Store,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// D1 owns its shared job/runtime budget; these helpers own only stage contracts.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct PendingStage {
    pub stage: String,
    pub request_id: String,
    pub attempt: i64,
}

pub(crate) fn unfinished(
    store: &Store,
    source: &str,
    version: &str,
    stages: &[&str],
) -> Result<Vec<PendingStage>> {
    ensure!(
        version == NATIVE && !stages.is_empty() && stages.len() <= 3,
        "Unsupported native capability"
    );
    ensure!(
        stages
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == stages.len(),
        "Repeated native stage"
    );
    if let Some(pinned) = store.get("scout_version")? {
        ensure!(pinned == version, "Scouting worker changed; use a new run");
    }
    let mut out = Vec::new();
    for stage in stages {
        stage_schema(stage)?;
        let id = digest(format!("{source}/{stage}/{version}").as_bytes());
        let previous: Option<(String, i64)> = store
            .db
            .query_row(
                "SELECT status,attempts FROM observations WHERE request_id=?",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if previous
            .as_ref()
            .is_some_and(|(s, a)| s == "done" || s == "blocked" || *a >= 2)
        {
            continue;
        }
        ensure!(
            !previous.as_ref().is_some_and(|p| p.0 == "running"),
            "Recover interrupted native stage before reserving it"
        );
        out.push(PendingStage {
            stage: (*stage).into(),
            request_id: id,
            attempt: previous.map_or(1, |p| p.1 + 1),
        });
    }
    Ok(out)
}

pub(crate) fn reserve_stages(
    tx: &crate::store::WriteSession<'_>,
    source: &str,
    version: &str,
    stages: &[PendingStage],
) -> Result<()> {
    ensure!(version == NATIVE, "Unsupported native capability");
    if let Some(pinned) = tx.store().get("scout_version")? {
        ensure!(pinned == version, "Scouting worker changed; use a new run");
    } else {
        tx.set("scout_version", version)?;
    }
    for stage in stages {
        stage_schema(&stage.stage)?;
        ensure!(
            (1..=2).contains(&stage.attempt)
                && stage.request_id
                    == digest(format!("{source}/{}/{version}", stage.stage).as_bytes()),
            "Invalid native stage reservation"
        );
        let count=tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts) VALUES(?,?,?,?,'running',?) ON CONFLICT(request_id) DO UPDATE SET status='running',attempts=excluded.attempts WHERE observations.status IN ('queued','failed') AND observations.attempts=?",params![stage.request_id,source,stage.stage,version,stage.attempt,stage.attempt-1])?;
        ensure!(count == 1, "Native stage changed before reservation");
    }
    Ok(())
}

pub(crate) fn validate_envelope(source: &str, body: &Value) -> Result<()> {
    ensure!(
        body["protocol"] == PROTOCOL
            && body["source_hash"] == source.strip_prefix('A').unwrap_or(source)
            && body["orientation_policy"] == "exif-once"
            && body["coordinate_space"] == "normalized-oriented-top-left",
        "Mismatched multi-stage native envelope"
    );
    Ok(())
}

/// Adopt all independently valid outputs in the caller's settlement transaction.
/// Does not reserve runtime, restart workers, repeat completed stages or change attempts.
pub(crate) fn adopt_response(
    tx: &crate::store::WriteSession<'_>,
    source: &str,
    version: &str,
    stages: &[PendingStage],
    response: &Result<Value>,
) -> Result<Value> {
    let envelope = response
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e:#}"))
        .and_then(|body| {
            validate_envelope(source, body)?;
            Ok(body)
        });
    let mut outcomes = serde_json::Map::new();
    for stage in stages {
        ensure!(
            stage.request_id == digest(format!("{source}/{}/{version}", stage.stage).as_bytes()),
            "Mismatched native stage response key"
        );
        let result = envelope
            .as_ref()
            .map_err(|e| anyhow::anyhow!("{e:#}"))
            .and_then(|body| checked_stage(tx.store(), body, &stage.stage));
        let (status,body,error)=match result {
            Ok(Some(body))=>("done",Some(body.to_string()),None),
            Ok(None)=>("blocked",Some(json!({"schema_version":stage_schema(&stage.stage)?,"status":"unavailable","reason":response.as_ref().ok().map(|b|&b["stages"][&stage.stage]["reason"])}).to_string()),Some("Native stage unavailable".into())),
            Err(e)=>("failed",None,Some(format!("{e:#}"))),
        };
        let previous:Option<(String,Option<String>)>=tx.query_row("SELECT status,body FROM observations WHERE request_id=? AND asset=? AND stage=? AND version=? AND attempts=?",params![stage.request_id,source,stage.stage,version,stage.attempt],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((previous_status, previous_body)) = &previous
            && ["done", "blocked"].contains(&previous_status.as_str())
        {
            ensure!(
                previous_status == status
                    && previous_body
                        .as_deref()
                        .map(serde_json::from_str::<Value>)
                        .transpose()?
                        == body
                            .as_deref()
                            .map(serde_json::from_str::<Value>)
                            .transpose()?,
                "Cached native replay disagrees with completed stage"
            );
            outcomes.insert(stage.stage.clone(), json!(status));
            continue;
        }
        let count=tx.execute("UPDATE observations SET status=?,body=?,error=? WHERE request_id=? AND asset=? AND stage=? AND version=? AND status IN ('running','failed') AND attempts=?",params![status,body,error,stage.request_id,source,stage.stage,version,stage.attempt])?;
        ensure!(count == 1, "Native stage changed before response adoption");
        outcomes.insert(stage.stage.clone(), json!(status));
    }
    Ok(Value::Object(outcomes))
}

pub(crate) fn unavailable(store: &Store, ids: &[String], version: &str) -> Result<()> {
    for source in ids {
        let request = digest(format!("{source}/animals/{version}").as_bytes());
        store.write(|tx| Ok(tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,error) VALUES(?,?,'animals',?,'blocked',?,'Worker has no animal capability') ON CONFLICT(request_id) DO NOTHING",params![request,source,version,json!({"schema_version":SCHEMA,"status":"unavailable","reason":"worker_has_no_animal_capability"}).to_string()])?))?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    store: &Store,
    worker: &mut Worker,
    face_ids: &[String],
    ocr_ids: &[String],
    animal_ids: &[String],
    visual_limit: Option<u64>,
    phase: &str,
    progress: &mut impl FnMut(Progress),
) -> Result<Value> {
    ensure!(
        worker.version == NATIVE,
        "Unsupported multi-stage native worker"
    );
    if let Some(version) = store.get("scout_version")? {
        ensure!(
            version == worker.version,
            "Scouting worker changed; use a new run"
        );
    } else {
        store.write(|tx| tx.set("scout_version", &worker.version))?;
    }
    store.write(|tx| Ok(tx.execute("UPDATE observations SET status='failed',error='Interrupted before a durable response' WHERE status='running' AND version=? AND stage IN ('faces','ocr','animals')",[&worker.version])?))?;
    store.write(|tx| Ok(tx.execute("UPDATE runtime_ledger SET status='interrupted_upper_bound' WHERE status='running' AND detail LIKE 'native-envelope-v1:%'",[])?))?;
    let inv = store.inventory()?;
    let plan = scouting::plan(store)?;
    ensure!(
        inv.snapshot == plan.snapshot,
        "Inventory changed after candidate freeze"
    );
    let assets: BTreeMap<_, _> = inv.assets.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut sources = BTreeMap::<&str, Vec<&str>>::new();
    for (stage, ids) in [
        ("faces", face_ids),
        ("ocr", ocr_ids),
        ("animals", animal_ids),
    ] {
        for id in ids {
            sources.entry(id).or_default().push(stage);
        }
    }
    let total = face_ids.len() + ocr_ids.len() + animal_ids.len();
    let (mut completed, mut reused, mut failed) = (0, 0, 0);
    let mut attempted = 0;
    let started = Instant::now();
    // As in single-stage scouting: after the OCR backend fails on two different
    // consecutive sources, an unattended run stops requesting OCR for the rest.
    let unattended = crate::execution::unattended(store)?;
    let mut last_ocr_outage: Option<&str> = None;
    let mut ocr_unavailable = false;
    for (source, stages) in sources {
        let mut pending = Vec::new();
        for stage in stages {
            let id = digest(format!("{source}/{stage}/{}", worker.version).as_bytes());
            let previous: Option<(String, i64)> = store
                .db
                .query_row(
                    "SELECT status,attempts FROM observations WHERE request_id=?",
                    [&id],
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
            if unattended && stage == "ocr" && ocr_unavailable {
                scouting::block_request(
                    store,
                    source,
                    stage,
                    &worker.version,
                    "OCR backend was unavailable on consecutive photos",
                )?;
                failed += 1;
                completed += 1;
                continue;
            }
            pending.push((stage, id, previous.map_or(1, |p| p.1 + 1)));
        }
        if pending.is_empty() {
            continue;
        }
        let remaining = match visual_limit {
            Some(limit) => (limit as f64 - crate::visual::elapsed_seconds(store)?)
                .max(0.0)
                .floor() as u64,
            None => 90,
        };
        let deadline = remaining.min(90);
        if deadline == 0 {
            break;
        }
        attempted += pending.len();
        let asset = assets.get(source).context("Candidate asset missing")?;
        // Reserve every stage and the shared envelope deadline atomically. A crash
        // retains the full reservation, including startup/extraction time.
        let envelope_id = format!(
            "native-envelope-v1:{}",
            digest(format!("{source}/{:?}", pending).as_bytes())
        );
        let phase = if visual_limit.is_some() {
            phase
        } else {
            "native-scout"
        };
        let ledger_id = store.write(|tx| {
            for (stage,id,attempt) in &pending {
                tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts) VALUES(?,?,?,?,'running',?) ON CONFLICT(request_id) DO UPDATE SET status='running',attempts=excluded.attempts",params![id,source,stage,worker.version,attempt])?;
            }
            tx.execute("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES(?,?,?,'running',?)",params![phase,SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64,deadline as i64 * 1000,envelope_id])?;
            Ok(tx.last_insert_rowid())
        })?;
        let dispatched = Instant::now();
        let mut request = || -> Result<Value> {
            if !worker.is_alive()? {
                worker.restart(Duration::from_secs(deadline.min(10)))?;
            }
            // SourceFile lease must outlive the request, including all native stages.
            let original = inventory::extract(store, asset)?;
            let left = deadline.saturating_sub(dispatched.elapsed().as_secs());
            ensure!(
                left > 0,
                "Native envelope allowance exhausted during preparation"
            );
            let result = worker.request(&json!({"operation":"scout-multistage","protocol":PROTOCOL,"path":original.path(),"source_hash":source.strip_prefix('A').unwrap_or(source),"orientation_policy":"exif-once","stages":pending.iter().map(|p|p.0).collect::<Vec<_>>()}),left)?;
            validate_envelope(source, &result)?;
            Ok(result)
        };
        let response = request();
        store.write(|tx| {
            Ok(tx.execute(
                "UPDATE runtime_ledger SET elapsed_ms=?,status=? WHERE id=?",
                params![
                    dispatched.elapsed().as_millis() as i64,
                    if response.is_ok() {
                        "complete"
                    } else {
                        "failed"
                    },
                    ledger_id
                ],
            )?)
        })?;
        let stages: Vec<_> = pending
            .iter()
            .map(|(stage, id, attempt)| PendingStage {
                stage: (*stage).into(),
                request_id: id.clone(),
                attempt: *attempt,
            })
            .collect();
        let outcomes =
            store.write(|tx| adopt_response(tx, source, &worker.version, &stages, &response))?;
        if unattended && stages.iter().any(|s| s.stage == "ocr") {
            let outage = match &response {
                Ok(body) => crate::worker::vision_reader_failed(&body["stages"]["ocr"]),
                Err(error) => error.is::<crate::worker::TransportFailure>(),
            };
            if outage {
                ocr_unavailable = last_ocr_outage.is_some_and(|previous| previous != source);
                last_ocr_outage = Some(source);
            } else {
                last_ocr_outage = None;
            }
        }
        failed += outcomes
            .as_object()
            .unwrap()
            .values()
            .filter(|s| **s != "done")
            .count();
        completed += stages.len();
        progress(Progress {
            stage: "native discovery".into(),
            completed,
            total,
            reused,
            failed,
            elapsed_seconds: started.elapsed().as_secs_f64(),
        });
    }
    let ready = plan.faces.iter().map(|id| store.db.query_row("SELECT count(*) FROM observations WHERE asset=? AND stage='faces' AND (status IN ('done','blocked') OR (status='failed' AND attempts>=2))",[id],|r|r.get::<_,i64>(0))).collect::<rusqlite::Result<Vec<_>>>()?.into_iter().all(|n|n == 1);
    if ready {
        scouting::freeze_identity_base(store)?;
    }
    Ok(
        json!({"protocol":PROTOCOL,"completed":completed,"total":total,"attempted":attempted,"reused":reused,"failed":failed,"elapsed_seconds":started.elapsed().as_secs_f64(),"animals":super::coverage(store)?}),
    )
}

fn stage_schema(stage: &str) -> Result<&'static str> {
    Ok(match stage {
        "faces" => "faces-1",
        "ocr" => "ocr-1",
        "animals" => SCHEMA,
        _ => anyhow::bail!("Unknown native stage"),
    })
}

pub(crate) fn checked_stage(store: &Store, body: &Value, stage: &str) -> Result<Option<Value>> {
    let result = &body["stages"][stage];
    if result["status"] == "unavailable" {
        ensure!(
            result["reason"].as_str().is_some_and(|s| !s.is_empty()),
            "Unavailable native stage needs a reason"
        );
        return Ok(None);
    }
    ensure!(
        result["status"] == "complete",
        "Native {stage} failed: {}",
        result["error"]
    );
    let expected = stage_schema(stage)?;
    ensure!(
        result["schema_version"] == expected,
        "Unsupported native {stage} payload"
    );
    let mut payload = result["payload"].clone();
    ensure!(payload.is_object(), "Missing native stage payload");
    for key in [
        "width",
        "height",
        "coordinate_space",
        "orientation_policy",
        "source_hash",
    ] {
        payload[key] = body[key].clone();
    }
    if stage == "animals" {
        payload["schema_version"] = json!(SCHEMA);
    }
    let payload = scouting::checked_native(store, payload, stage)?;
    for field in ["width", "height"] {
        ensure!(
            payload[field].as_u64().is_some_and(|n| n > 0 && n <= 3000),
            "Invalid oriented native dimensions"
        );
    }
    for row in payload[stage]
        .as_array()
        .context("Missing native stage rows")?
    {
        if stage == "ocr" && scouting::text_only(row) {
            continue;
        }
        let b: Vec<f64> = serde_json::from_value(row["box"].clone())?;
        ensure!(super::valid_box(&b), "Invalid native region extents");
    }
    Ok(Some(payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multistage_keeps_text_only_rows_while_requiring_geometry_for_faces() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        crate::execution::initialize(&store, None).unwrap();
        let body = json!({"width":120, "height":90, "stages":{
            "ocr":{"status":"complete","schema_version":"ocr-1","payload":{"ocr":[
                {"text":"First","box":[0.1,0.1,0.2,0.2]},
                {"text":"Edge","box":[0.65,-0.03,0.15,0.14],"confidence":0.3},
                {"text":"Last","box":[0.2,0.5,0.3,0.1]}
            ]}},
            "faces":{"status":"complete","schema_version":"faces-1","payload":{"faces":[
                {"text":"Edge","geometry_warning":"unusable_box","embedding":vec![0.;128]}
            ]}}
        }});
        let result = checked_stage(&store, &body, "ocr").unwrap().unwrap();
        assert_eq!(result["ocr"].as_array().unwrap().len(), 3);
        assert!(scouting::text_only(&result["ocr"][1]));
        assert_eq!(result["ocr"][2]["text"], "Last");
        assert!(checked_stage(&store, &body, "faces").is_err());
    }

    #[test]
    fn adoption_is_independent_and_cached_success_replays_without_spending_attempts() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        let source = format!("A{}", digest(b"fictional-source"));
        let pending = unfinished(&store, &source, NATIVE, &["faces", "ocr", "animals"]).unwrap();
        store
            .write(|tx| reserve_stages(tx, &source, NATIVE, &pending))
            .unwrap();
        let mut response = json!({"protocol":PROTOCOL,"source_hash":source.trim_start_matches('A'),"orientation_policy":"exif-once","coordinate_space":"normalized-oriented-top-left","width":100,"height":100,"stages":{"faces":{"status":"complete","schema_version":"faces-1","payload":{"faces":[]}},"ocr":{"status":"complete","schema_version":"ocr-1","payload":{"ocr":[]}},"animals":{"status":"failed","error":"fixture detector error"}}});
        let outcome = store
            .write(|tx| adopt_response(tx, &source, NATIVE, &pending, &Ok(response.clone())))
            .unwrap();
        assert_eq!(
            outcome,
            json!({"faces":"done","ocr":"done","animals":"failed"})
        );
        let next = unfinished(&store, &source, NATIVE, &["faces", "ocr", "animals"]).unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].stage, "animals");
        assert_eq!(next[0].attempt, 2);
        // Job response is durable, but adoption was interrupted: replay the
        // completed peers and unfinished stage under the exact original attempt.
        store
            .write(|tx| adopt_response(tx, &source, NATIVE, &pending, &Ok(response.clone())))
            .unwrap();
        let attempts: i64 = store
            .db
            .query_row("SELECT sum(attempts) FROM observations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(attempts, 3);
        response["stages"]["faces"]["payload"]["faces"] = json!([{"malformed":true}]);
        assert!(
            store
                .write(|tx| adopt_response(tx, &source, NATIVE, &pending, &Ok(response)))
                .is_err()
        );
        let done: i64 = store
            .db
            .query_row(
                "SELECT count(*) FROM observations WHERE status='done'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(done, 2);
    }
}
