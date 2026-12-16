use crate::model::FORMAT;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

pub struct Store {
    pub(crate) db: ReadConnection,
    pub root: PathBuf,
    pub run_id: String,
    _lock: Option<fs::File>,
    session: RefCell<Weak<SessionState>>,
    /// Unique per opened Store in this process; keys process-local memos.
    instance: u64,
}

// A lease keeps an owned transaction open until its last reader leaves. The
// connection stays in Store; all guards borrow Store, so it outlives every lease.
struct SessionState {
    owned: bool,
    writable: bool,
    readers: AtomicUsize,
    finished: AtomicBool,
    restore_query_only: Option<bool>,
}

/// Internal query access without exposing connection settings or mutations.
pub(crate) struct ReadConnection {
    connection: Connection,
}

impl ReadConnection {
    pub(crate) fn prepare(&self, sql: &str) -> rusqlite::Result<rusqlite::Statement<'_>> {
        if !starts_read_query(sql) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let statement = self.connection.prepare(sql)?;
        if !statement.readonly() {
            return Err(rusqlite::Error::InvalidQuery);
        }
        Ok(statement)
    }

    pub(crate) fn query_row<T, P, F>(&self, sql: &str, params: P, f: F) -> rusqlite::Result<T>
    where
        P: rusqlite::Params,
        F: FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    {
        self.prepare(sql)?.query_row(params, f)
    }
}

/// A coherent read view. Nested readers share the owning transaction's lifetime.
pub struct ReadSnapshot<'a> {
    store: &'a Store,
    session: Arc<SessionState>,
}

impl ReadSnapshot<'_> {
    pub fn store(&self) -> &Store {
        self.store
    }

    pub fn query_row<T, P, F>(&self, sql: &str, params: P, f: F) -> rusqlite::Result<T>
    where
        P: rusqlite::Params,
        F: FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    {
        self.prepare(sql)?.query_row(params, f)
    }

    /// Prepare a SELECT or WITH query. Connection settings and transaction
    /// commands are excluded even when SQLite classifies them as read-only.
    pub fn prepare(&self, sql: &str) -> rusqlite::Result<rusqlite::Statement<'_>> {
        self.store.db.prepare(sql)
    }
}

fn sql_keyword(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start();
        if let Some(comment) = sql.strip_prefix("--") {
            let Some((_, rest)) = comment.split_once('\n') else {
                return "";
            };
            sql = rest;
        } else if let Some(comment) = sql.strip_prefix("/*") {
            let Some((_, rest)) = comment.split_once("*/") else {
                return "";
            };
            sql = rest;
        } else {
            return sql
                .split(|c: char| !c.is_ascii_alphabetic())
                .next()
                .unwrap_or("");
        }
    }
}

fn starts_read_query(sql: &str) -> bool {
    matches!(
        sql_keyword(sql).to_ascii_lowercase().as_str(),
        "select" | "with"
    )
}

impl Drop for ReadSnapshot<'_> {
    fn drop(&mut self) {
        self.session.readers.fetch_sub(1, Ordering::Relaxed);
        self.store.release_session(&self.session);
    }
}

/// A caller-owned write transaction. Completion requires all nested readers to
/// finish; dropping a writer defers rollback until its last reader is gone.
pub struct WriteSession<'a> {
    store: &'a Store,
    session: Arc<SessionState>,
}

impl WriteSession<'_> {
    pub fn store(&self) -> &Store {
        self.store
    }

    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        self.execute(
            "INSERT INTO state VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Prepare a query within this session. Transaction control and connection
    /// settings belong to Store and cannot escape the owning guard.
    pub fn prepare(&self, sql: &str) -> rusqlite::Result<rusqlite::Statement<'_>> {
        if self.session.finished.load(Ordering::Relaxed)
            || self.store.db.connection.is_autocommit()
            || !matches!(
                sql_keyword(sql).to_ascii_lowercase().as_str(),
                "select"
                    | "with"
                    | "insert"
                    | "update"
                    | "delete"
                    | "replace"
                    | "create"
                    | "drop"
                    | "alter"
            )
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        self.store.db.connection.prepare(sql)
    }

    pub fn execute<P: rusqlite::Params>(&self, sql: &str, params: P) -> rusqlite::Result<usize> {
        self.prepare(sql)?.execute(params)
    }

    pub fn query_row<T, P, F>(&self, sql: &str, params: P, f: F) -> rusqlite::Result<T>
    where
        P: rusqlite::Params,
        F: FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    {
        self.prepare(sql)?.query_row(params, f)
    }

    pub fn last_insert_rowid(&self) -> i64 {
        self.store.db.connection.last_insert_rowid()
    }

    pub fn commit(self) -> Result<()> {
        self.finish("COMMIT")
    }

    pub fn rollback(self) -> Result<()> {
        self.finish("ROLLBACK")
    }

    fn finish(&self, command: &str) -> Result<()> {
        ensure!(
            self.session.readers.load(Ordering::Relaxed) == 0,
            "Finish nested read snapshots before completing the write session"
        );
        self.store.db.connection.execute_batch(command)?;
        self.session.finished.store(true, Ordering::Relaxed);
        Ok(())
    }
}

impl Drop for WriteSession<'_> {
    fn drop(&mut self) {
        self.store.release_session(&self.session);
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // Concurrent child spawning can briefly inherit an open file description
        // before exec closes it. Release ownership now, not on its last copy.
        if let Some(lock) = &self._lock {
            let _ = lock.unlock();
        }
    }
}
impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        let marker = root.join("atlas.json");
        if !marker.exists() {
            ensure!(
                !root.exists() || fs::read_dir(root)?.next().is_none(),
                "Refusing a nonempty directory without an Atlas identity; choose a fresh workspace"
            );
            fs::create_dir_all(root)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
            }
            let mut random = [0u8; 16];
            fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
            let run_id = random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            create_identity(
                &marker,
                &serde_json::to_vec_pretty(&json!({"format":FORMAT,"run_id":run_id}))?,
            )?;
        }
        let run_id = read_run_id(root)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("atlas.lock"))?;
        lock.try_lock().context("This workspace is busy in another Atlas process; its active job must finish or stop first")?;
        let db = Connection::open(root.join("atlas.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(10))?;
        let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(
            version == 0 || version == 3,
            "Unsupported workspace schema. Use a fresh workspace"
        );
        db.execute_batch(include_str!("store/schema.sql"))?;
        let stored: Option<String> = db
            .query_row("SELECT value FROM state WHERE key='run_id'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(stored) = stored {
            ensure!(
                stored == run_id,
                "Database and workspace identities disagree"
            );
        } else {
            db.execute("INSERT INTO state VALUES('run_id',?)", [&run_id])?;
        }
        Ok(Self {
            db: ReadConnection { connection: db },
            root: root.to_path_buf(),
            run_id,
            _lock: Some(lock),
            instance: next_instance(),
            session: RefCell::new(Weak::new()),
        })
    }

    /// Connect to an initialized run for snapshot reads or short review edits.
    /// The pipeline lock still excludes a second import/scout/inference/export.
    pub fn open_live(root: &Path) -> Result<Self> {
        Self::open_existing(root, OpenFlags::SQLITE_OPEN_READ_WRITE)
    }

    /// Open one read-only WAL snapshot for the lifetime of a CLI read command.
    /// Even legacy raw SQL callers cannot mutate this connection.
    pub fn open_read_snapshot(root: &Path) -> Result<Self> {
        let store = Self::open_existing(root, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        store
            .db
            .connection
            .execute_batch("PRAGMA query_only=ON; BEGIN DEFERRED;")?;
        Ok(store)
    }

    fn open_existing(root: &Path, flags: OpenFlags) -> Result<Self> {
        let run_id = read_run_id(root)?;
        let db = Connection::open_with_flags(root.join("atlas.sqlite3"), flags)?;
        db.busy_timeout(Duration::from_secs(10))?;
        db.execute_batch("PRAGMA foreign_keys=ON;")?;
        let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(
            version == 3,
            "Unsupported or uninitialized workspace schema"
        );
        let stored: String =
            db.query_row("SELECT value FROM state WHERE key='run_id'", [], |r| {
                r.get(0)
            })?;
        ensure!(
            stored == run_id,
            "Database and workspace identities disagree"
        );
        Ok(Self {
            db: ReadConnection { connection: db },
            root: root.to_path_buf(),
            run_id,
            _lock: None,
            instance: next_instance(),
            session: RefCell::new(Weak::new()),
        })
    }

    /// Readers share an existing transaction. A read transaction remains alive
    /// until the last reader drops, independent of the order guards are released.
    pub fn snapshot(&self) -> Result<ReadSnapshot<'_>> {
        let active = self.session.borrow().upgrade();
        let session = if let Some(session) = active {
            ensure!(
                !session.finished.load(Ordering::Relaxed) && !self.db.connection.is_autocommit(),
                "Transaction ended outside its owning session"
            );
            session
        } else {
            let owned = self.db.connection.is_autocommit();
            let restore_query_only = if owned {
                let previous = self
                    .db
                    .connection
                    .pragma_query_value(None, "query_only", |r| r.get(0))?;
                self.db.connection.execute_batch("BEGIN DEFERRED")?;
                if let Err(error) = self.db.connection.pragma_update(None, "query_only", true) {
                    let _ = self.db.connection.execute_batch("ROLLBACK");
                    return Err(error.into());
                }
                Some(previous)
            } else {
                // A CLI read connection owns its snapshot for its entire lifetime.
                None
            };
            let session = Arc::new(SessionState {
                owned,
                writable: false,
                readers: AtomicUsize::new(0),
                finished: AtomicBool::new(false),
                restore_query_only,
            });
            *self.session.borrow_mut() = Arc::downgrade(&session);
            session
        };
        session.readers.fetch_add(1, Ordering::Relaxed);
        Ok(ReadSnapshot {
            store: self,
            session,
        })
    }

    pub fn edit(&self) -> Result<WriteSession<'_>> {
        ensure!(
            self.db.connection.is_autocommit(),
            "Cannot open a write session inside an active transaction"
        );
        self.db.connection.execute_batch("BEGIN IMMEDIATE")?;
        let session = Arc::new(SessionState {
            owned: true,
            writable: true,
            readers: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            restore_query_only: None,
        });
        *self.session.borrow_mut() = Arc::downgrade(&session);
        Ok(WriteSession {
            store: self,
            session,
        })
    }

    fn release_session(&self, session: &Arc<SessionState>) {
        if Arc::strong_count(session) != 1 {
            return;
        }
        if session.owned && !session.finished.load(Ordering::Relaxed) {
            let _ = self.db.connection.execute_batch("ROLLBACK");
        }
        if let Some(value) = session.restore_query_only {
            let _ = self.db.connection.pragma_update(None, "query_only", value);
        }
    }

    /// Perform a short mutation through an explicit write session. Nested calls
    /// join the current writer; only its owner can commit or roll back. A read
    /// snapshot cannot be upgraded, including one nested inside a writer.
    ///
    /// ```compile_fail
    /// # use library_atlas::store::Store;
    /// # fn forbidden(store: &Store) {
    /// store.set("key", "value"); // State writes require a WriteSession.
    /// # }
    /// ```
    pub fn write<T>(&self, operation: impl FnOnce(&WriteSession<'_>) -> Result<T>) -> Result<T> {
        let active = self.session.borrow().upgrade();
        if let Some(session) = active {
            ensure!(
                session.writable
                    && !session.finished.load(Ordering::Relaxed)
                    && session.readers.load(Ordering::Relaxed) == 0
                    && !self.db.connection.is_autocommit(),
                "Cannot mutate through an active read snapshot"
            );
            let writer = WriteSession {
                store: self,
                session,
            };
            operation(&writer)
        } else {
            let writer = self.edit()?;
            let result = operation(&writer)?;
            writer.commit()?;
            Ok(result)
        }
    }

    /// Names this connection's committed database state for process-local
    /// memos of derived results. None while any transaction or snapshot is
    /// open: uncommitted or pinned reads are never memoized or served.
    pub(crate) fn memo_token(&self) -> Result<Option<(u64, i64, u64)>> {
        if !self.db.connection.is_autocommit() {
            return Ok(None);
        }
        let (version, changes) = self.revision_token()?;
        Ok(Some((self.instance, version, changes)))
    }

    /// Change detector for optimistic publication/review. Capture before opening
    /// a read snapshot and compare after acquiring a writer on this connection.
    pub fn revision_token(&self) -> Result<(i64, u64)> {
        Ok((
            self.db
                .connection
                .pragma_query_value(None, "data_version", |r| r.get(0))?,
            self.db.connection.total_changes(),
        ))
    }

    /// Fixed read-only schema counters. SQLite's table-valued schema_version
    /// query cannot select the temporary schema on every supported build.
    pub(crate) fn schema_versions(&self) -> Result<(i64, i64)> {
        let version = |schema| {
            self.db
                .connection
                .pragma_query_value(Some(schema), "schema_version", |row| row.get(0))
        };
        Ok((version("main")?, version("temp")?))
    }

    /// Customize lock-contention waiting without exposing the connection. This
    /// replaces the default ten-second busy timeout; the callback must not make
    /// database calls or try to change the active transaction.
    pub fn set_busy_handler(&self, callback: Option<fn(i32) -> bool>) -> rusqlite::Result<()> {
        self.db.connection.busy_handler(callback)
    }

    pub fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT value FROM state WHERE key=?", [key], |r| r.get(0))
            .optional()?)
    }

    pub(crate) fn get_json<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.get(key)?
            .map(|body| serde_json::from_str(&body).map_err(Into::into))
            .transpose()
    }
}

fn read_run_id(root: &Path) -> Result<String> {
    let identity: Value = serde_json::from_slice(&fs::read(root.join("atlas.json"))?)?;
    ensure!(
        identity["format"] == FORMAT,
        "Unsupported workspace format. Use a fresh workspace"
    );
    Ok(identity["run_id"]
        .as_str()
        .context("Missing run ID")?
        .into())
}

// Concurrent first opens may both see an empty directory. Publish the complete
// identity without replacing the winner's marker; the database lock follows.
fn create_identity(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path.parent().context("Identity has no parent")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => fs::File::open(parent)?.sync_all()?,
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.error.into()),
    }
    Ok(())
}

fn next_instance() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path.parent().context("Output has no parent")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

mod feedback;
mod inventory;
mod jobs;

#[cfg(test)]
mod tests;
