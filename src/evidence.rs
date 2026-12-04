//! Explicit exclusions and source lineage, independent of model text.
use crate::{
    model::{Inventory, digest},
    store::Store,
};
use anyhow::{Result, ensure};
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub fn excluded(store: &Store) -> Result<BTreeSet<String>> {
    let mut q = store
        .db
        .prepare("SELECT asset FROM exclusions WHERE active=1 ORDER BY asset")?;
    Ok(q.query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
pub fn active_inventory(store: &Store) -> Result<Inventory> {
    let mut inv = store.inventory()?;
    let excluded = excluded(store)?;
    inv.assets.retain(|a| !excluded.contains(&a.id));
    Ok(inv)
}
pub fn exclude(store: &Store, asset: &str, active: bool, reason: &str) -> Result<()> {
    let tx = store.edit()?;
    ensure!(
        store.inventory()?.assets.iter().any(|a| a.id == asset),
        "Unknown source asset"
    );
    ensure!(reason.chars().count() <= 500, "Exclusion note too long");
    tx.execute(
        "INSERT INTO exclusion_log(asset,active,reason) VALUES(?,?,?)",
        params![asset, active, reason],
    )?;
    tx.execute("INSERT INTO exclusions(asset,active,reason) VALUES(?,?,?) ON CONFLICT(asset) DO UPDATE SET active=excluded.active,reason=excluded.reason",params![asset,active,reason])?;
    tx.commit()?;
    Ok(())
}
pub fn link(
    store: &Store,
    left: &str,
    right: &str,
    kind: &str,
    basis: &str,
    confirmed: bool,
) -> Result<()> {
    let tx = store.edit()?;
    ensure!(
        ["capture", "document"].contains(&kind),
        "Lineage kind must be capture or document"
    );
    ensure!(
        left != right && !basis.trim().is_empty() && basis.chars().count() <= 500,
        "Distinct sources and a grouping basis are required"
    );
    let inv = store.inventory()?;
    ensure!(
        [left, right]
            .iter()
            .all(|id| inv.assets.iter().any(|a| a.id == *id)),
        "Unknown lineage source"
    );
    let (left, right) = if left < right {
        (left, right)
    } else {
        (right, left)
    };
    tx.execute("INSERT INTO lineage(left_asset,right_asset,kind,basis,confirmed) VALUES(?,?,?,?,?) ON CONFLICT(left_asset,right_asset,kind) DO UPDATE SET basis=excluded.basis,confirmed=excluded.confirmed",params![left,right,kind,basis,confirmed])?;
    tx.commit()?;
    Ok(())
}
pub fn revision(store: &Store) -> Result<String> {
    let _snapshot = store.snapshot()?;
    let mut values = Vec::new();
    for sql in [
        "SELECT asset,active,reason FROM exclusions ORDER BY asset",
        "SELECT left_asset,right_asset,kind,basis,confirmed FROM lineage ORDER BY kind,left_asset,right_asset",
    ] {
        let mut q = store.db.prepare(sql)?;
        let count = q.column_count();
        for row in q.query_map([], |row| {
            (0..count)
                .map(|i| row.get_ref(i).map(|v| format!("{v:?}")))
                .collect::<rusqlite::Result<Vec<_>>>()
        })? {
            values.push(row?);
        }
    }
    Ok(digest(&serde_json::to_vec(&values)?))
}
pub fn support(store: &Store, assets: &[String], kind: &str) -> Result<Value> {
    ensure!(
        ["capture", "document"].contains(&kind),
        "Unknown lineage kind"
    );
    let excluded = excluded(store)?;
    let active: BTreeSet<_> = assets
        .iter()
        .filter(|id| !excluded.contains(*id))
        .cloned()
        .collect();
    let mut graph = BTreeMap::<String, BTreeSet<String>>::new();
    let mut uncertain = Vec::new();
    let mut q=store.db.prepare("SELECT left_asset,right_asset,basis,confirmed FROM lineage WHERE kind=? ORDER BY left_asset,right_asset")?;
    for row in q.query_map([kind], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, bool>(3)?,
        ))
    })? {
        let (a, b, basis, confirmed) = row?;
        if confirmed {
            graph.entry(a.clone()).or_default().insert(b.clone());
            graph.entry(b).or_default().insert(a);
        } else if active.contains(&a) && active.contains(&b) {
            uncertain.push(json!({"left":a,"right":b,"basis":basis}));
        }
    }
    let mut groups = Vec::new();
    let mut seen = BTreeSet::new();
    for asset in &active {
        if seen.contains(asset) {
            continue;
        }
        let mut pending = vec![asset.clone()];
        let mut members = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            members.insert(id.clone());
            pending.extend(
                graph
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .filter(|x| !seen.contains(*x))
                    .cloned(),
            );
        }
        let represented: Vec<_> = members.intersection(&active).cloned().collect();
        groups.push(json!({"id":format!("{}-{}",kind,&digest(members.iter().cloned().collect::<Vec<_>>().join("/").as_bytes())[..24]),"assets":represented,"grouping":"explicit source link or singleton; independence between groups unverified"}));
    }
    Ok(
        json!({"observed_sources":active.len(),"source_groups_after_known_copy_links":groups.len(),"groups":groups,"uncertain_links":uncertain,"independence":"not established merely by distinct files"}),
    )
}

/// Most inventories have no confirmed copy links. Avoid allocating a singleton
/// JSON group for every photo when building the synthesis index in that case.
pub fn capture_copies(
    store: &Store,
    inv: &crate::model::Inventory,
) -> Result<std::collections::BTreeMap<String, String>> {
    let mut copies = std::collections::BTreeMap::new();
    if !store.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM lineage WHERE kind='capture' AND confirmed)",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(copies);
    }
    let ids = inv.assets.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
    for g in support(store, &ids, "capture")?["groups"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some(ids) = g["assets"].as_array().filter(|a| a.len() > 1) {
            for id in ids.iter().filter_map(serde_json::Value::as_str) {
                copies.insert(id.into(), g["id"].as_str().unwrap().to_owned());
            }
        }
    }
    Ok(copies)
}
