use super::{ReadSnapshot, Store};
use anyhow::Result;
use rusqlite::params;

impl Store {
    pub(crate) fn derived_body(&self, id: &str, kind: Option<&str>) -> Result<String> {
        self.snapshot()?.derived_body(id, kind)
    }
}

impl ReadSnapshot<'_> {
    pub(crate) fn derived_body(&self, id: &str, kind: Option<&str>) -> Result<String> {
        Ok(self.store.db.query_row(
            "SELECT body FROM derived_plans WHERE id=?1 AND (?2 IS NULL OR kind=?2)",
            params![id, kind],
            |r| r.get(0),
        )?)
    }
}
