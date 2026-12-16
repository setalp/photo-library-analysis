//! Explicit exclusions and source lineage, independent of model text.
use crate::{
    model::{Inventory, digest},
    store::Store,
};
use anyhow::{Result, ensure};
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
