//! Frozen execution policy for bounded requests and automatic pilots.
use crate::store::{Store, WriteSession};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const VERSION: &str = "atlas-completion-first-1";
pub const OCR_GEOMETRY: &str = "atlas-ocr-visible-edge-1";
pub const UNLIMITED_SECONDS: u64 = i64::MAX as u64 / 1000;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Policy {
    pub version: String,
    pub visual_hard_limit: Option<u64>,
    pub unattended: bool,
}
pub fn initialize(store: &Store, visual_hard_limit: Option<u64>) -> Result<()> {
    initialize_pilot(store, visual_hard_limit, false)
}

pub(crate) fn initialize_pilot(
    store: &Store,
    visual_hard_limit: Option<u64>,
    unattended: bool,
) -> Result<()> {
    ensure!(
        store.get("inventory")?.is_none() && store.get("candidates")?.is_none(),
        "Execution policy must precede import"
    );
    let policy = Policy {
        version: VERSION.into(),
        visual_hard_limit,
        unattended,
    };
    let body = serde_json::to_string(&policy)?;
    if let Some(old) = store.get("execution_policy")? {
        ensure!(old == body, "Execution policy is frozen");
    }
    store.write(|tx| tx.set("execution_policy", &body))?;
    crate::inventory::enable_photo_only(store)
}
pub fn saved(store: &Store) -> Result<Option<Policy>> {
    let p: Option<Policy> = store.get_json("execution_policy")?;
    ensure!(
        p.as_ref().is_none_or(|p| p.version == VERSION),
        "Unsupported frozen execution policy"
    );
    Ok(p)
}
pub fn enabled(store: &Store) -> Result<bool> {
    Ok(saved(store)?.is_some())
}
pub(crate) fn unattended(store: &Store) -> Result<bool> {
    Ok(saved(store)?.is_some_and(|p| p.unattended))
}
pub fn visual_limit(store: &Store, old: u64) -> Result<u64> {
    Ok(saved(store)?.map_or(old, |p| p.visual_hard_limit.unwrap_or(UNLIMITED_SECONDS)))
}
pub fn phase_limit(store: &Store, old: u64) -> Result<u64> {
    Ok(if enabled(store)? {
        UNLIMITED_SECONDS
    } else {
        old
    })
}

/// Durable retry semantics, independent of the wording shown to the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Transport,
    Interrupted,
    Content,
}

impl FailureKind {
    fn of(error: &anyhow::Error) -> Self {
        if error.is::<crate::worker::TransportFailure>() {
            Self::Transport
        } else if let Some(saved) = error.downcast_ref::<ClassifiedFailure>() {
            saved.kind
        } else {
            Self::Content
        }
    }
}

#[derive(Debug)]
struct ClassifiedFailure {
    kind: FailureKind,
    message: String,
}

impl std::fmt::Display for ClassifiedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ClassifiedFailure {}

/// A batch failure is shared by several jobs. Preserve its category when copying
/// the diagnostic into each independent result.
pub(crate) fn copy_failure(error: &anyhow::Error) -> anyhow::Error {
    ClassifiedFailure {
        kind: FailureKind::of(error),
        message: format!("{error:#}"),
    }
    .into()
}

fn failure_key(job: &str, attempt: i64) -> String {
    format!("inference-failure-kind:{job}:{attempt}")
}

/// A regenerated plan may reuse a failed job under a new ID. Copy its current
/// attempt category with the row, while leaving untyped historical jobs untyped.
pub(crate) fn copy_failure_category(
    session: &WriteSession<'_>,
    source: &str,
    destination: &str,
    attempt: i64,
) -> Result<()> {
    if let Some(kind) = session.store().get(&failure_key(source, attempt))? {
        session.set(&failure_key(destination, attempt), &kind)?;
    }
    Ok(())
}

pub(crate) fn record_failure(
    session: &WriteSession<'_>,
    job: &str,
    error: &anyhow::Error,
) -> Result<()> {
    let attempt: i64 =
        session.query_row("SELECT attempts FROM visual_jobs WHERE id=?", [job], |r| {
            r.get(0)
        })?;
    session.set(
        &failure_key(job, attempt),
        &serde_json::to_string(&FailureKind::of(error))?,
    )
}

/// Recover exactly the jobs selected by the caller's existing phase policy.
/// The status update and its retry category must become durable together.
pub(crate) fn recover_interrupted_jobs(
    store: &Store,
    update: &str,
    params: impl rusqlite::Params,
) -> Result<()> {
    let tx = store.edit()?;
    let jobs = {
        let mut query = tx.prepare(&format!("{update} RETURNING id,attempts"))?;
        query
            .query_map(params, |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let kind = serde_json::to_string(&FailureKind::Interrupted)?;
    for (job, attempt) in jobs {
        tx.set(&failure_key(&job, attempt), &kind)?;
    }
    tx.commit()
}

/// Transport interruptions produced no usable record. Repeat the original request
/// rather than treating a worker restart as a semantic/formatting failure.
pub(crate) fn repair_content(store: &Store, job: &str, attempts: i64) -> Result<bool> {
    if attempts == 0 {
        return Ok(false);
    }
    if !enabled(store)? {
        return Ok(true);
    }
    if let Some(kind) = store.get_json::<FailureKind>(&failure_key(job, attempts))? {
        return Ok(kind == FailureKind::Content);
    }
    // Legacy results retain their original retry policy. New completed failures
    // and recovered interruptions never derive their category from diagnostics.
    let error: Option<String> =
        store
            .db
            .query_row("SELECT error FROM visual_jobs WHERE id=?", [job], |r| {
                r.get(0)
            })?;
    let error = error.unwrap_or_default().to_ascii_lowercase();
    Ok(![
        "interrupted",
        "worker exited or exceeded deadline",
        "worker transport failed",
        "worker read failed",
        "worker sent an invalid protocol response",
    ]
    .iter()
    .any(|pattern| error.contains(pattern)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(store: &Store, job: &str, error: &str) {
        let tx = store.edit().unwrap();
        tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,error) VALUES(?,'asset','observe','version','failed',1,'{}',?)", rusqlite::params![job,error]).unwrap();
        tx.commit().unwrap();
    }

    #[test]
    fn typed_failure_categories_override_diagnostic_wording_and_survive_reopen() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        initialize(&store, None).unwrap();
        seed(&store, "transport", "");
        seed(&store, "content", "");
        seed(&store, "batch", "");
        let transport: anyhow::Error =
            crate::worker::TransportFailure("New diagnostic with no legacy keywords".into()).into();
        crate::visual::save_result(&store, "batch", Err(copy_failure(&transport))).unwrap();
        crate::visual::save_result(&store, "transport", Err(transport)).unwrap();
        crate::visual::save_result(
            &store,
            "content",
            Err(anyhow::anyhow!("The output describes an interrupted event")),
        )
        .unwrap();
        drop(store);
        let store = Store::open(root.path()).unwrap();
        assert!(!repair_content(&store, "transport", 1).unwrap());
        assert!(!repair_content(&store, "batch", 1).unwrap());
        assert!(repair_content(&store, "content", 1).unwrap());
        // A later, interrupted attempt must not inherit the earlier content error.
        let tx = store.edit().unwrap();
        tx.execute(
            "UPDATE visual_jobs SET attempts=2,error='Interrupted worker' WHERE id='content'",
            [],
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(!repair_content(&store, "content", 2).unwrap());
    }

    #[test]
    fn legacy_attempts_and_non_completion_runs_keep_their_existing_policy() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        seed(&store, "old-transport", "Worker read failed: fixture");
        seed(&store, "old-content", "Missing required property");
        assert!(repair_content(&store, "old-transport", 1).unwrap());
        initialize(&store, None).unwrap();
        assert!(!repair_content(&store, "old-transport", 1).unwrap());
        assert!(repair_content(&store, "old-content", 1).unwrap());
        assert!(!repair_content(&store, "old-content", 0).unwrap());
    }

    #[test]
    fn recovery_persists_interruption_atomically_without_matching_diagnostic_text() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        initialize(&store, None).unwrap();
        seed(&store, "recover", "old content error");
        seed(&store, "unrelated", "old content error");
        let tx = store.edit().unwrap();
        tx.execute(
            "UPDATE visual_jobs SET status='running' WHERE id='recover'",
            [],
        )
        .unwrap();
        tx.execute("CREATE TRIGGER reject_failure_kind BEFORE INSERT ON state WHEN NEW.key LIKE 'inference-failure-kind:%' BEGIN SELECT RAISE(ABORT,'fixture failure'); END;", []).unwrap();
        tx.commit().unwrap();
        let update = "UPDATE visual_jobs SET status='failed',error=? WHERE status='running'";
        assert!(
            recover_interrupted_jobs(&store, update, ["No durable result is available"]).is_err()
        );
        let status: String = store
            .snapshot()
            .unwrap()
            .query_row(
                "SELECT status FROM visual_jobs WHERE id='recover'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "running", "status escaped the metadata transaction");
        let tx = store.edit().unwrap();
        tx.execute("DROP TRIGGER reject_failure_kind", []).unwrap();
        tx.commit().unwrap();
        recover_interrupted_jobs(&store, update, ["No durable result is available"]).unwrap();
        drop(store);
        let store = Store::open(root.path()).unwrap();
        assert!(!repair_content(&store, "recover", 1).unwrap());
        assert_eq!(
            store
                .get_json::<FailureKind>(&failure_key("recover", 1))
                .unwrap(),
            Some(FailureKind::Interrupted)
        );
        assert!(store.get(&failure_key("unrelated", 1)).unwrap().is_none());
        let attempts: i64 = store
            .snapshot()
            .unwrap()
            .query_row(
                "SELECT attempts FROM visual_jobs WHERE id='recover'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            attempts, 1,
            "recovery changed the consumed attempt allowance"
        );
    }

    #[test]
    fn reused_failed_jobs_keep_typed_retry_semantics_in_the_row_copy_transaction() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        initialize(&store, None).unwrap();
        for (source, error, repairs) in [
            (
                "transport",
                crate::worker::TransportFailure("A newly worded transport diagnostic".into())
                    .into(),
                false,
            ),
            (
                "content",
                anyhow::anyhow!("The output describes an interrupted event"),
                true,
            ),
        ] {
            seed(&store, source, "");
            crate::visual::save_result(&store, source, Err(error)).unwrap();
            let destination = format!("new-{source}");
            for commit in [false, true] {
                let tx = store.edit().unwrap();
                tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,error) SELECT ?,asset,phase,'regenerated',status,attempts,context,error FROM visual_jobs WHERE id=?", rusqlite::params![destination,source]).unwrap();
                copy_failure_category(&tx, source, &destination, 1).unwrap();
                assert_eq!(repair_content(&store, &destination, 1).unwrap(), repairs);
                if commit {
                    tx.commit().unwrap();
                } else {
                    tx.rollback().unwrap();
                    assert!(store.get(&failure_key(&destination, 1)).unwrap().is_none());
                }
            }
            assert_eq!(repair_content(&store, &destination, 1).unwrap(), repairs);
            let attempts: i64 = store
                .snapshot()
                .unwrap()
                .query_row(
                    "SELECT attempts FROM visual_jobs WHERE id=?",
                    [&destination],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(attempts, 1);
        }
    }
}
