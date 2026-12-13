use super::{ReadSnapshot, Store, WriteSession};
use crate::model::Inventory;
use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};

const PEOPLE_TAGS: &str = "people-tags/";

fn people_tags(inventory: &Inventory) -> BTreeMap<String, Vec<String>> {
    inventory
        .assets
        .iter()
        .filter_map(|asset| {
            let names: BTreeSet<String> = asset
                .metadata
                .values
                .iter()
                .filter(|value| value.field == "people_tag")
                .filter_map(|value| value.value.as_str())
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect();
            (!names.is_empty()).then(|| (asset.id.clone(), names.into_iter().collect()))
        })
        .collect()
}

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
    /// Google Photos people tags per photo of the current inventory, saved
    /// beside it at import so review screens need not parse the inventory.
    /// None before any import.
    pub fn people_tags(&self) -> Result<Option<BTreeMap<String, Vec<String>>>> {
        let Some(id) = self.store.get("inventory")? else {
            return Ok(None);
        };
        let body: Option<String> = self
            .store
            .db
            .query_row(
                "SELECT body FROM snapshots WHERE id=?",
                [format!("{PEOPLE_TAGS}{id}")],
                |r| r.get(0),
            )
            .optional()?;
        Ok(Some(match body {
            Some(body) => serde_json::from_str(&body)?,
            None => people_tags(&self.inventory()?),
        }))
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
        self.execute(
            "INSERT OR IGNORE INTO snapshots VALUES(?,?)",
            params![
                format!("{PEOPLE_TAGS}{}", inventory.snapshot),
                serde_json::to_string(&people_tags(inventory))?
            ],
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
