//! One typed producer/reader for dossier records in derived_plans.
use crate::store::{Store, WriteSession};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

#[derive(Clone, Copy, Debug)]
pub enum RecordKind {
    Loop,
    Index,
    Evidence,
    Prediction,
    Job,
    Ledger,
    Followup,
    Entities,
    Publication,
    Periods,
}
impl RecordKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loop => "dossier-loop-v1",
            Self::Index => "dossier-evidence-index-v1",
            Self::Evidence => "dossier-evidence-v1",
            Self::Prediction => "dossier-prediction-v1",
            Self::Job => "dossier-job-v1",
            Self::Ledger => "dossier-ledger-v1",
            Self::Followup => "dossier-followup-v1",
            Self::Entities => "dossier-entities-v1",
            Self::Publication => "dossier-publication-v1",
            Self::Periods => "dossier-periods-v1",
        }
    }
}
pub fn read<T: DeserializeOwned>(store: &Store, kind: RecordKind, id: &str) -> Result<Option<T>> {
    let body: Option<String> = store
        .snapshot()?
        .query_row(
            "SELECT body FROM derived_plans WHERE id=? AND kind=?",
            params![id, kind.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    body.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
}
pub fn list<T: DeserializeOwned>(store: &Store, kind: RecordKind) -> Result<Vec<T>> {
    let snapshot = store.snapshot()?;
    let mut stmt = snapshot.prepare("SELECT body FROM derived_plans WHERE kind=? ORDER BY id")?;
    let rows = stmt.query_map([kind.as_str()], |r| r.get::<_, String>(0))?;
    rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}
pub fn immutable(
    tx: &WriteSession<'_>,
    kind: RecordKind,
    id: &str,
    revision: &str,
    value: &impl Serialize,
) -> Result<()> {
    let body = serde_json::to_string(value)?;
    let existing: Option<(String, String, String)> = tx
        .query_row(
            "SELECT kind,revision,body FROM derived_plans WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((old_kind, old_revision, old_body)) = existing {
        ensure!(
            old_kind == kind.as_str() && old_revision == revision && old_body == body,
            "Immutable dossier record collision: {id}"
        );
    } else {
        tx.execute(
            "INSERT INTO derived_plans(id,kind,revision,body) VALUES(?,?,?,?)",
            params![id, kind.as_str(), revision, body],
        )?;
    }
    Ok(())
}
/// Only runtime ledgers, jobs, and retrieval checkpoints may be updated in place.
pub fn runtime(
    tx: &WriteSession<'_>,
    kind: RecordKind,
    id: &str,
    value: &impl Serialize,
) -> Result<()> {
    ensure!(
        matches!(
            kind,
            RecordKind::Job | RecordKind::Ledger | RecordKind::Followup | RecordKind::Loop
        ),
        "Analytical results are immutable"
    );
    let old_kind: Option<String> = tx
        .query_row("SELECT kind FROM derived_plans WHERE id=?", [id], |r| {
            r.get(0)
        })
        .optional()?;
    ensure!(
        old_kind.as_deref().is_none_or(|k| k == kind.as_str()),
        "Runtime record kind collision"
    );
    let body = serde_json::to_string(value)?;
    tx.execute("INSERT INTO derived_plans(id,kind,revision,body) VALUES(?,?,?,?) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,body=excluded.body", params![id,kind.as_str(),super::fingerprint(value)?,body])?;
    Ok(())
}
