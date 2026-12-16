use anyhow::Result;
use library_atlas::store::Store;

/// Write a mock worker executable for Unix runtime integration tests.
#[cfg(unix)]
#[allow(dead_code)] // Not every integration binary uses executable worker fixtures.
pub fn executable(path: &std::path::Path, source: &str) {
    use std::{fs, os::unix::fs::PermissionsExt};
    fs::write(path, source).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

/// Seed exceptional fixture states through the same write boundary as the engine.
pub trait FixtureStore {
    fn seed<P: rusqlite::Params>(&self, sql: &str, parameters: P) -> Result<usize>;
    // Individual integration binaries use different parts of this shared fixture API.
    #[allow(dead_code)]
    fn set(&self, key: &str, value: &str) -> Result<()>;
}

impl FixtureStore for Store {
    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.write(|session| session.set(key, value))
    }

    fn seed<P: rusqlite::Params>(&self, sql: &str, parameters: P) -> Result<usize> {
        let session = self.edit()?;
        let changed = session.execute(sql, parameters)?;
        session.commit()?;
        Ok(changed)
    }
}

/// Marks a source excluded (or restores it), as a participant exclusion
/// would: the engine reads exclusions but has no command that writes them.
#[allow(dead_code)] // Not every integration binary excludes sources.
pub fn exclude(store: &Store, asset: &str, active: bool) {
    store
        .seed(
            "INSERT INTO exclusions(asset,active,reason) VALUES(?,?,'fixture') \
             ON CONFLICT(asset) DO UPDATE SET active=excluded.active",
            rusqlite::params![asset, active],
        )
        .unwrap();
}
