//! Shared completion accounting. Historical/excluded work is not an active error.
use crate::{evidence, model::digest, store::Store, verification};
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Serialize)]
struct Counts {
    required: usize,
    done: usize,
    failed: usize,
    pending: usize,
    unchecked: usize,
    excluded: usize,
    #[serde(skip_serializing_if = "is_zero")]
    unavailable: usize,
    #[serde(skip_serializing_if = "is_zero")]
    successful_zero: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Include both planned probes and preparation added for selected/context images.
/// An absent required row is pending, never a successful empty face/OCR result.
pub fn native(store: &Store) -> Result<Value> {
    let excluded = evidence::excluded(store)?;
    let automatic = crate::animals::enabled(store)?;
    let mut required = BTreeSet::<(String, String, String)>::new();
    for (key, fields) in [
        (
            "candidates",
            if automatic {
                vec![("faces", "faces"), ("ocr", "ocr"), ("animals", "animals")]
            } else {
                vec![("faces", "faces"), ("ocr", "ocr")]
            },
        ),
        (
            "visual_sample",
            if automatic {
                vec![
                    ("selected", "faces"),
                    ("selected", "ocr"),
                    ("selected", "animals"),
                ]
            } else {
                vec![("selected", "faces"), ("selected", "ocr")]
            },
        ),
    ] {
        if let Some(id) = store.get(key)? {
            let body: String =
                store
                    .db
                    .query_row("SELECT body FROM samples WHERE id=?", [id], |r| r.get(0))?;
            let plan: Value = serde_json::from_str(&body)?;
            for (field, stage) in fields {
                for source in plan[field].as_array().into_iter().flatten() {
                    if let Some(source) = source.as_str().or_else(|| source["asset"].as_str()) {
                        required.insert((source.into(), stage.into(), String::new()));
                    }
                }
            }
        }
    }
    if let Some(body) = store.get("context_discovery_plan_v2")? {
        let plan: Value = serde_json::from_str(&body)?;
        for source in plan["probe_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            for stage in if automatic {
                vec!["faces", "ocr", "animals"]
            } else {
                vec!["faces", "ocr"]
            } {
                required.insert((source.into(), stage.into(), String::new()));
            }
        }
    }
    let native_version = store.get("scout_version")?;
    let mut rows = BTreeMap::new();
    let mut q = store.db.prepare("SELECT asset,stage,status,body,version FROM observations WHERE stage IN ('faces','ocr','animals') ORDER BY rowid")?;
    for row in q.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, String>(4)?,
        ))
    })? {
        let (source, stage, status, body, version) = row?;
        if stage == "animals" && !automatic {
            continue;
        }
        if native_version.as_ref().is_some_and(|v| *v != version) {
            continue;
        }
        let key = (source, stage, String::new());
        required.insert(key.clone());
        rows.insert(key, (status, body));
    }
    for ((source, request), row) in verification::observations(store)? {
        let key = (source, "ocr-verify".into(), request);
        required.insert(key.clone());
        if let Some(row) = row {
            rows.insert(key, (row.status, None));
        }
    }
    let crop_pass_finished = store.get("text_verification_result")?.is_some();
    let mut counts: BTreeMap<String, Counts> = ["faces", "ocr", "ocr-verify"]
        .into_iter()
        .map(|s| (s.into(), Counts::default()))
        .collect();
    if automatic {
        counts.insert("animals".into(), Counts::default());
    }
    let mut errors = vec![];
    let mut rejected_regions = 0;
    let mut text_only_regions = 0;
    let mut text_only_sources = 0;
    let mut affected_sources = 0;
    let mut unusable_sources = 0;
    for (source, stage, request) in required {
        let c = counts.get_mut(&stage).unwrap();
        if excluded.contains(&source) {
            c.excluded += 1;
            continue;
        }
        c.required += 1;
        let row = rows.get(&(source.clone(), stage.clone(), request.clone()));
        match row.map(|r| r.0.as_str()) {
            Some("done") => {
                c.done += 1;
                if stage == "animals"
                    && let Some(body) = row.and_then(|r| r.1.as_ref())
                {
                    let body: Value = serde_json::from_str(body)?;
                    if body["animals"].as_array().is_some_and(Vec::is_empty) {
                        c.successful_zero += 1;
                    }
                }
                if stage == "ocr"
                    && let Some(body) = row.and_then(|r| r.1.as_ref())
                {
                    let body: Value = serde_json::from_str(body)?;
                    let unlocated = body["ocr"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|r| crate::scouting::text_only(r))
                        .count();
                    text_only_regions += unlocated;
                    text_only_sources += usize::from(unlocated > 0);
                    let rejected = body["rejected_regions"].as_array().map_or(0, Vec::len);
                    rejected_regions += rejected;
                    if rejected > 0 {
                        affected_sources += 1;
                        if !body["ocr"].as_array().is_some_and(|rows| {
                            rows.iter()
                                .any(|r| r["text"].as_str().is_some_and(|s| !s.trim().is_empty()))
                        }) {
                            unusable_sources += 1;
                            errors.push(json!({"source":source,"stage":stage,"request":request,"status":"all_text_rejected"}));
                        }
                    }
                }
            }
            Some("blocked")
                if stage == "animals"
                    && row
                        .and_then(|r| r.1.as_deref())
                        .and_then(|b| serde_json::from_str::<Value>(b).ok())
                        .is_some_and(|b| b["status"] == "unavailable") =>
            {
                c.unavailable += 1
            }
            Some("failed" | "blocked" | "invalid_input") => c.failed += 1,
            _ if stage == "ocr-verify" && crop_pass_finished => c.unchecked += 1,
            _ => c.pending += 1,
        }
        if row.is_none_or(|r| r.0 != "done") {
            let status = row.map_or("missing", |r| r.0.as_str());
            let status = if stage == "ocr-verify"
                && crop_pass_finished
                && matches!(status, "missing" | "queued")
            {
                "unchecked"
            } else {
                status
            };
            errors.push(json!({"source":source,"stage":stage,"request":request,"status":status}));
        }
    }
    Ok(json!({
        "complete": counts.values().all(|c| c.failed+c.pending+c.unchecked+c.unavailable==0) && unusable_sources==0,
        "stages":counts,
        "text_only_ocr_regions":text_only_regions,
        "ocr_sources_with_text_only_regions":text_only_sources,
        "rejected_ocr_regions":rejected_regions,
        "ocr_sources_with_rejections":affected_sources,
        "unusable_ocr_sources":unusable_sources,
        "errors":errors
    }))
}

/// Same final contract used by the controller and the external rehearsal audit.
pub fn final_audit(store: &Store, outcomes: &BTreeMap<String, Value>) -> Result<Value> {
    let native = native(store)?;
    let inv = store.inventory()?;
    let mut checks = BTreeMap::new();
    checks.insert(
        "import_complete",
        inv.complete
            && inv.coverage.failed_entries == 0
            && inv.coverage.queued_entries == 0
            && outcomes
                .get("import")
                .and_then(|value| value["unreadable_archives"].as_u64())
                .unwrap_or(0)
                == 0,
    );
    checks.insert("native_complete", native["complete"] == true);
    for stage in ["observe", "context", "documents", "reconcile"] {
        checks.insert(
            stage,
            outcomes
                .get(stage)
                .is_some_and(|v| v["state"] == "complete"),
        );
    }
    let export = &outcomes["export"];
    checks.insert(
        "report_current",
        store
            .get("connected_latest")?
            .is_some_and(|r| export.get("publication_id").unwrap_or(&export["revision"]) == &r),
    );
    for (check, field, hash) in [
        ("reader_hash", None, "sha256"),
        (
            "complete_report_hash",
            Some("complete_file"),
            "complete_sha256",
        ),
        (
            "source_index_hash",
            Some("source_index_file"),
            "source_index_sha256",
        ),
    ] {
        let path = field.map_or_else(
            || {
                export["reader_file"]
                    .as_str()
                    .or(Some("connected-profile.md"))
            },
            |f| export[f].as_str(),
        );
        let valid = path
            .filter(|p| std::path::Path::new(p).components().count() == 1)
            .and_then(|p| std::fs::read(store.root.join(p)).ok())
            .is_some_and(|bytes| export[hash] == digest(&bytes));
        checks.insert(check, valid);
    }
    checks.insert(
        "image_preview",
        outcomes
            .get("preview")
            .is_some_and(|r| r["state"] == "complete"),
    );
    checks.insert(
        "focused_synthesis_current",
        outcomes
            .get("reconcile")
            .is_some_and(|r| r["stale"] != true && r["state"] == "complete"),
    );
    Ok(
        json!({"version":"atlas-completion-audit-1","complete":checks.values().all(|v|*v),"checks":checks,"native":native}),
    )
}
