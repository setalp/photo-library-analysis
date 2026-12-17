//! The desktop reads both domains in one WAL snapshot. Every command carries
//! its domain revision, while Continue binds the two shown together.
use crate::{animals::feedback, scouting, store::Store, workflow::pipeline};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub fn snapshot(store: &Store) -> Result<Value> {
    let _read = store.snapshot()?;
    let people = scouting::review_snapshot(store, true, true)?;
    let animals = feedback::compact_review(store)?;
    let no_faces_found = scouting::no_faces_found(store)?;
    let token =
        crate::prediction::fingerprint(&(&people["revision"], &animals.revision, no_faces_found))?;
    Ok(json!({"people":people,"animals":animals,"no_faces_found":no_faces_found,"token":token}))
}

/// A lost reply can be retried with the same request ID. Never run a second
/// Undo, or manufacture an acknowledgement for someone else's newer edit.
pub fn change(store: &Store, request: Value) -> Result<Value> {
    let id = request["id"]
        .as_str()
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        .context("Invalid review action ID")?;
    let key = format!("review-action:{id}");
    let digest = crate::prediction::fingerprint(&request)?;
    let body = &request["body"];
    ensure!(
        body["expected_revision"].is_string(),
        "Missing review revision"
    );
    store.write(|tx| {
        if let Some(receipt) = store.get_json::<Value>(&key)? {
            ensure!(receipt["digest"] == digest, "Review action ID already used");
            return Ok(receipt);
        }
        pipeline::ensure_identity_review_open(store)?;
        let (sequence, revision) = match request["domain"].as_str() {
            Some("person") => {
                let action = request["action"].as_str().context("Missing action")?;
                ensure!(
                    matches!(action, "review_person" | "undo" | "restore" | "hide"),
                    "Invalid review action"
                );
                let r = scouting::feedback_in(tx, action, body.clone())?;
                (json!(r.sequence), json!(r.revision))
            }
            Some("animal") => {
                let r = feedback::apply_mode(store, &serde_json::from_value(body.clone())?, true)?;
                (json!(r.sequence), json!(r.revision))
            }
            _ => anyhow::bail!("Invalid review domain"),
        };
        let receipt = json!({"sequence":sequence,"revision":revision,"digest":digest});
        tx.set(&key, &receipt.to_string())?;
        Ok(receipt)
    })
}
