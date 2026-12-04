use super::Store;
use serde_json::json;

trait FixtureState {
    fn set(&self, key: &str, value: &str) -> anyhow::Result<()>;
}

impl FixtureState for Store {
    fn set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.write(|session| session.set(key, value))
    }
}

#[test]
fn retired_preview_tables_are_not_created_and_existing_data_is_preserved() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let retired_tables: i64 = store
        .db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('exports','attachments')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retired_tables, 0);
    store
        .write(|session| {
            session.execute(
                "CREATE TABLE exports(id TEXT PRIMARY KEY,revision TEXT NOT NULL,body TEXT NOT NULL,manifest TEXT NOT NULL)",
                [],
            )?;
            session.execute(
                "CREATE TABLE attachments(id TEXT PRIMARY KEY,revision TEXT NOT NULL,body TEXT NOT NULL,request TEXT NOT NULL,manifest TEXT NOT NULL)",
                [],
            )?;
            session.execute("INSERT INTO exports VALUES('legacy','revision','export body','manifest')", [])?;
            session.execute("INSERT INTO attachments VALUES('legacy','revision','attachment body','request','manifest')", [])?;
            Ok(())
        })
        .unwrap();
    drop(store);

    let reopened = Store::open(root.path()).unwrap();
    for (table, expected) in [
        ("exports", "export body"),
        ("attachments", "attachment body"),
    ] {
        let body: String = reopened
            .db
            .query_row(
                &format!("SELECT body FROM {table} WHERE id='legacy'"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(body, expected);
    }
}

#[test]
fn query_access_cannot_mutate_or_change_connection_settings_inside_a_writer() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let tx = store.edit().unwrap();
    tx.set("value", "pending").unwrap();
    for sql in [
        "INSERT INTO state VALUES('injected','value') RETURNING value",
        "WITH input AS (SELECT 'changed') UPDATE state SET value=(SELECT * FROM input) RETURNING value",
        "/* connection setting */ PRAGMA query_only=OFF",
        "COMMIT",
        "ROLLBACK",
    ] {
        assert!(store.db.prepare(sql).is_err(), "accepted {sql}");
    }
    let reader = store.snapshot().unwrap();
    assert!(
        reader
            .store()
            .write(|nested| nested.set("value", "escaped"))
            .is_err()
    );
    drop(reader);
    assert_eq!(store.get("value").unwrap().as_deref(), Some("pending"));
    tx.rollback().unwrap();
    assert!(store.get("value").unwrap().is_none());
}

#[test]
fn write_sessions_keep_transaction_control_private_and_nested_writes_atomic() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let observer = Store::open_live(root.path()).unwrap();
    let tx = store.edit().unwrap();
    for sql in [
        "COMMIT",
        "END",
        "ROLLBACK",
        "BEGIN",
        "SAVEPOINT escape",
        "RELEASE escape",
        "PRAGMA query_only=OFF",
        "ATTACH ':memory:' AS escape",
    ] {
        assert!(tx.prepare(sql).is_err(), "accepted {sql}");
    }
    tx.set("outer", "pending").unwrap();
    store
        .write(|nested| nested.set("inner", "pending"))
        .unwrap();
    assert!(observer.get("inner").unwrap().is_none());
    tx.rollback().unwrap();
    assert!(store.get("outer").unwrap().is_none());
    assert!(store.get("inner").unwrap().is_none());
    let result: anyhow::Result<()> = store.write(|session| {
        session.set("failed", "pending")?;
        anyhow::bail!("fixture failure")
    });
    assert!(result.is_err());
    assert!(store.get("failed").unwrap().is_none());
    store
        .write(|session| session.set("success", "committed"))
        .unwrap();
    assert_eq!(
        observer.get("success").unwrap().as_deref(),
        Some("committed")
    );
}

#[test]
fn revision_tokens_detect_other_commits_and_own_writes_but_not_reads() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let other = Store::open_live(root.path()).unwrap();
    let initial = store.revision_token().unwrap();
    {
        let reader = store.snapshot().unwrap();
        assert!(reader.store().get("value").unwrap().is_none());
    }
    assert_eq!(store.revision_token().unwrap(), initial);
    other
        .write(|session| session.set("value", "external"))
        .unwrap();
    let external = store.revision_token().unwrap();
    assert_ne!(external.0, initial.0);
    assert_eq!(external.1, initial.1);
    let tx = store.edit().unwrap();
    assert_eq!(store.revision_token().unwrap(), external);
    tx.set("value", "own").unwrap();
    tx.commit().unwrap();
    let own = store.revision_token().unwrap();
    assert_eq!(own.0, external.0);
    assert_ne!(own.1, external.1);
    let snapshot = store.snapshot().unwrap();
    assert_eq!(store.get("value").unwrap().as_deref(), Some("own"));
    other
        .write(|session| session.set("value", "during snapshot"))
        .unwrap();
    assert_eq!(store.get("value").unwrap().as_deref(), Some("own"));
    drop(snapshot);
    let tx = store.edit().unwrap();
    assert_ne!(store.revision_token().unwrap(), own);
    assert_eq!(
        store.get("value").unwrap().as_deref(),
        Some("during snapshot")
    );
    tx.rollback().unwrap();
}

#[test]
fn nested_readers_keep_the_snapshot_when_the_first_guard_drops() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    store.set("value", "before").unwrap();
    let writer = Store::open_live(root.path()).unwrap();
    let outer = store.snapshot().unwrap();
    let inner = store.snapshot().unwrap();
    let read = || {
        inner
            .query_row("SELECT value FROM state WHERE key='value'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    };
    assert_eq!(read(), "before");
    drop(outer);
    writer.set("value", "after").unwrap();
    assert_eq!(read(), "before");
    assert!(store.set("value", "forbidden").is_err());
    drop(inner);
    assert_eq!(store.get("value").unwrap().as_deref(), Some("after"));
    store.set("value", "usable again").unwrap();
}

#[test]
fn writer_cannot_finish_under_a_nested_reader_and_rollback_is_deferred() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    store.set("value", "committed").unwrap();
    let other = Store::open_live(root.path()).unwrap();
    for commit in [true, false] {
        let writer = store.edit().unwrap();
        writer.set("value", "pending").unwrap();
        let reader = store.snapshot().unwrap();
        let result = if commit {
            writer.commit()
        } else {
            writer.rollback()
        };
        assert!(result.is_err());
        assert_eq!(
            reader
                .query_row("SELECT value FROM state WHERE key='value'", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "pending"
        );
        assert_eq!(other.get("value").unwrap().as_deref(), Some("committed"));
        assert!(store.edit().is_err());
        drop(reader);
        assert_eq!(store.get("value").unwrap().as_deref(), Some("committed"));
    }
    let writer = store.edit().unwrap();
    writer.set("value", "after").unwrap();
    writer.commit().unwrap();
    assert_eq!(other.get("value").unwrap().as_deref(), Some("after"));
}

#[test]
fn feedback_changes_follow_the_callers_transaction() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    {
        let tx = store.edit().unwrap();
        tx.append_feedback("name", &json!({"person":"fixture", "name":"Example"}))
            .unwrap();
        tx.save_profile_reviews(&[json!({"seq":1, "action":"confirm"})])
            .unwrap();
        assert_eq!(store.feedback_rows().unwrap().len(), 1);
        assert_eq!(store.profile_reviews().unwrap().len(), 1);
        // Dropping a session rolls back every repository mutation together.
    }
    assert!(store.feedback_rows().unwrap().is_empty());
    assert!(store.profile_reviews().unwrap().is_empty());
    let tx = store.edit().unwrap();
    tx.append_feedback("name", &json!({"person":"fixture", "name":"Example"}))
        .unwrap();
    tx.save_profile_reviews(&[json!({"seq":1, "action":"confirm"})])
        .unwrap();
    tx.commit().unwrap();
    assert_eq!(store.feedback_rows().unwrap().len(), 1);
    assert_eq!(store.profile_reviews().unwrap().len(), 1);
}

#[test]
fn inference_repositories_compose_without_nested_transactions() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let tx = store.edit().unwrap();
    tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context) VALUES('job','asset','observe','version','running',1,'{}')", []).unwrap();
    tx.commit().unwrap();
    {
        let tx = store.edit().unwrap();
        tx.save_inference_response("job", &json!({"body":{"value":"kept"}}))
            .unwrap();
        tx.save_inference_result("job", Ok(json!({"value":"kept"})))
            .unwrap();
        assert_eq!(
            store.completed_jobs("observe", None, false).unwrap().len(),
            1
        );
        tx.rollback().unwrap();
    }
    assert!(
        store
            .completed_jobs("observe", None, false)
            .unwrap()
            .is_empty()
    );
    let attempts: i64 = store
        .snapshot()
        .unwrap()
        .query_row("SELECT count(*) FROM inference_attempts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(attempts, 0);
    let tx = store.edit().unwrap();
    tx.save_inference_response("job", &json!({"body":{"value":"kept"}}))
        .unwrap();
    tx.save_inference_result("job", Ok(json!({"value":"kept"})))
        .unwrap();
    tx.commit().unwrap();
    assert_eq!(
        store.completed_jobs("observe", None, true).unwrap()[0]
            .raw
            .as_deref(),
        Some(r#"{"body":{"value":"kept"}}"#)
    );
}

#[test]
fn owned_read_snapshots_reject_writes_and_restore_the_connection_after_drop() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    store.set("value", "before").unwrap();
    let reader = store.snapshot().unwrap();
    assert_eq!(
        reader.store().get("value").unwrap().as_deref(),
        Some("before")
    );
    assert!(reader.store().set("value", "forbidden").is_err());
    assert!(
        reader
            .prepare("/* connection escape */ PRAGMA query_only=OFF")
            .is_err()
    );
    assert!(reader.store().set("value", "still forbidden").is_err());
    let nested = store.snapshot().unwrap();
    drop(nested);
    assert!(store.set("value", "still forbidden").is_err());
    drop(reader);
    let tx = store.edit().unwrap();
    tx.set("value", "after").unwrap();
    let nested = store.snapshot().unwrap();
    assert_eq!(
        nested.store().get("value").unwrap().as_deref(),
        Some("after")
    );
    drop(nested);
    tx.set("second", "writer remains usable").unwrap();
    tx.commit().unwrap();
    assert_eq!(store.get("value").unwrap().as_deref(), Some("after"));
}

#[test]
fn nested_read_api_rejects_writes_without_disabling_the_outer_writer() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let tx = store.edit().unwrap();
    tx.set("value", "before").unwrap();
    let reader = store.snapshot().unwrap();
    assert!(
        reader
            .prepare("INSERT INTO state VALUES('injected','value') RETURNING value")
            .is_err()
    );
    let result: rusqlite::Result<String> = reader.query_row(
        "WITH input AS (SELECT 'injected') UPDATE state SET value=(SELECT * FROM input) WHERE key='value' RETURNING value",
        [], |r| r.get(0),
    );
    assert!(result.is_err());
    assert!(
        reader
            .prepare("-- connection escape\nPRAGMA query_only=ON")
            .is_err()
    );
    assert!(reader.prepare("COMMIT").is_err());
    let before: String = reader.query_row("/* valid query */ -- still read-only\n WITH input AS (SELECT value FROM state WHERE key='value') SELECT * FROM input", [], |r| r.get(0)).unwrap();
    assert_eq!(before, "before");
    drop(reader);
    tx.set("value", "after").unwrap();
    tx.commit().unwrap();
    assert_eq!(store.get("value").unwrap().as_deref(), Some("after"));
    assert!(store.get("injected").unwrap().is_none());
}

#[test]
fn command_read_session_stays_consistent_during_committed_edits() {
    let root = tempfile::tempdir().unwrap();
    let writer = Store::open(root.path()).unwrap();
    writer.set("value", "before").unwrap();
    let reader = Store::open_read_snapshot(root.path()).unwrap();
    assert_eq!(reader.get("value").unwrap().as_deref(), Some("before"));
    let tx = writer.edit().unwrap();
    tx.set("value", "after").unwrap();
    tx.commit().unwrap();
    assert_eq!(reader.get("value").unwrap().as_deref(), Some("before"));
    assert!(reader.set("value", "forbidden").is_err());
    drop(reader);
    assert_eq!(
        Store::open_read_snapshot(root.path())
            .unwrap()
            .get("value")
            .unwrap()
            .as_deref(),
        Some("after")
    );
}
