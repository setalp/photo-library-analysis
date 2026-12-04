use super::{ReadSnapshot, Store, WriteSession};
use crate::model::Inventory;
use anyhow::{Context, Result};
use rusqlite::params;

impl Store {
    pub fn inventory(&self) -> Result<Inventory> {
        self.snapshot()?.inventory()
    }
    pub(crate) fn sample_body(&self, id: &str) -> Result<String> {
        self.snapshot()?.sample_body(id)
    }
}

impl ReadSnapshot<'_> {
    pub fn inventory(&self) -> Result<Inventory> {
        let id = self
            .store
            .get("inventory")?
            .context("Import archives before requesting an inventory")?;
        let body: String =
            self.store
                .db
                .query_row("SELECT body FROM snapshots WHERE id=?", [id], |r| r.get(0))?;
        Ok(serde_json::from_str(&body)?)
    }
    pub(crate) fn sample_body(&self, id: &str) -> Result<String> {
        Ok(self
            .store
            .db
            .query_row("SELECT body FROM samples WHERE id=?", [id], |r| r.get(0))?)
    }
}

impl WriteSession<'_> {
    pub(crate) fn save_inventory(&self, inventory: &Inventory) -> Result<()> {
        let body = serde_json::to_string(inventory)?;
        self.execute(
            "INSERT OR IGNORE INTO snapshots VALUES(?,?)",
            params![inventory.snapshot, body],
        )?;
        self.execute("INSERT INTO state VALUES('inventory',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [&inventory.snapshot])?;
        Ok(())
    }

    pub(crate) fn insert_sample(&self, id: &str, snapshot: &str, body: &str) -> Result<()> {
        self.execute(
            "INSERT OR IGNORE INTO samples VALUES(?,?,?)",
            params![id, snapshot, body],
        )?;
        Ok(())
    }
}
