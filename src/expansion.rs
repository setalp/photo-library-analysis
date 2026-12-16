//! Monotone, source-preserving expansion of a frozen visual sample.
use crate::{
    evidence,
    model::digest,
    profile::{self, VisualSample},
    sampling, scouting,
    store::{Store, atomic_write},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub fn load(store: &Store, id: &str) -> Result<VisualSample> {
    let body: String = store
        .db
        .query_row("SELECT body FROM samples WHERE id=?", [id], |r| r.get(0))?;
    ensure!(
        digest(body.as_bytes()) == id,
        "Saved sample manifest changed"
    );
    Ok(serde_json::from_str(&body)?)
}

pub fn history(store: &Store) -> Result<Vec<(String, VisualSample)>> {
    let mut next = store.get("visual_sample")?;
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    while let Some(id) = next {
        ensure!(seen.insert(id.clone()), "Cycle in sample history");
        let sample = load(store, &id)?;
        next = sample.parent.clone();
        rows.push((id, sample));
    }
    rows.reverse();
    for pair in rows.windows(2) {
        let before = &pair[0].1;
        let after = &pair[1].1;
        let ids: BTreeSet<_> = after.selected.iter().map(|s| &s.asset).collect();
        ensure!(
            after.snapshot == before.snapshot
                && after.candidate_plan == before.candidate_plan
                && after.target > before.target
                && before.selected.iter().all(|s| ids.contains(&s.asset)),
            "Invalid expansion lineage"
        );
    }
    Ok(rows)
}

pub fn plan(store: &Store, percent: f64) -> Result<VisualSample> {
    let _snapshot = store.snapshot()?;
    ensure!(
        percent.is_finite() && percent > 0.0 && percent <= 100.0,
        "Percentage must be in (0,100]"
    );
    let parent = store
        .get("visual_sample")?
        .context("Freeze the initial sample before expanding it")?;
    let previous = load(store, &parent)?;
    let candidate = scouting::plan(store)?;
    let inv = store.inventory()?;
    ensure!(
        inv.snapshot == previous.snapshot
            && previous.candidate_plan == store.get("candidates")?.unwrap_or_default(),
        "Inventory or discovery policy changed"
    );
    let old_percent = previous
        .percent
        .context("Missing frozen sample percentage")?;
    ensure!(
        percent >= old_percent,
        "Expansion cannot shrink a frozen sample; start a fresh run for a smaller sample"
    );
    if percent == old_percent {
        return Ok(previous);
    }
    // Always-analysed documents sit on top of the percentage share, so they
    // must not use up the sources an expansion adds.
    let documents = previous
        .selected
        .iter()
        .filter(|s| s.reason == "document-always")
        .count();
    let share = (candidate.eligible as f64 * percent / 100.0).ceil() as usize + documents;
    // A focused sample analysed fewer photos than its percentage share. An
    // expansion adds the difference between the two shares to what was
    // analysed, so a small step stays small instead of filling the old gap.
    let requested = previous.allocation["requested_target"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(previous.target)
        .max(previous.target);
    let target = (previous.target + share.saturating_sub(requested)).min(candidate.eligible);
    ensure!(
        target > previous.target,
        "This percentage does not add a source; choose a larger percentage"
    );
    let basis = previous.selection_basis.clone();
    let frame: BTreeSet<_> = candidate.eligible_assets.iter().collect();
    let assets: Vec<_> = inv
        .assets
        .iter()
        .filter(|a| a.kind == "still" && frame.contains(&a.id))
        .collect();
    ensure!(
        assets.len() == candidate.eligible,
        "Eligible frame no longer matches discovery"
    );
    let retained: BTreeSet<_> = previous.selected.iter().map(|s| s.asset.clone()).collect();
    let excluded = evidence::excluded(store)?;
    let available = assets
        .iter()
        .filter(|a| retained.contains(&a.id) || !excluded.contains(&a.id))
        .count();
    ensure!(
        target <= available,
        "The requested target is {target}, but only {available} retained or non-excluded sources are available; restore sources or choose a smaller expansion"
    );
    // The reserve follows the percentage share, as at freeze; documents are extra.
    let reserve_target = sampling::reserve_size(target - documents).max(previous.reserve.len());
    let mut reserve = previous.reserve.clone();
    for id in sampling::order(&assets, &candidate.seed) {
        if reserve.len() >= reserve_target {
            break;
        }
        if !reserve.contains(&id) && (!excluded.contains(&id) || retained.contains(&id)) {
            reserve.push(id);
        }
    }
    ensure!(
        reserve.len() == reserve_target,
        "Unable to meet expanded reserve target"
    );
    let (selected, quota, relaxed, mut allocation) = profile::allocate(
        &inv,
        &candidate,
        &basis,
        target,
        &previous.selected,
        &reserve,
        &excluded,
        false,
    )?;
    allocation["expansion_policy"] = json!("atlas-expansion-2");
    allocation["requested_target"] = json!(share.min(candidate.eligible));
    allocation["parent_target"] = json!(previous.target);
    allocation["added_count"] = json!(target - previous.target);
    allocation["excluded_retained"] = json!(retained.intersection(&excluded).count());
    allocation["discovery_pools_changed"] = json!(false);
    allocation["time_budgets_reset"] = json!(false);
    allocation["constraint"] = json!(
        "Earlier selections and reserve are retained. Recompute coverage deficits against the larger target using frozen discovery categories; new reserve and metadata fallback may add unscouted sources. Excluded prior choices remain in selection history and reduce active coverage."
    );
    Ok(VisualSample {
        version: "atlas-visual-development-4".into(),
        snapshot: previous.snapshot,
        candidate_plan: previous.candidate_plan,
        evidence_revision: profile::revision(store)?,
        target,
        selected,
        quota,
        cap_relaxed: previous.cap_relaxed || relaxed,
        allocation,
        parent: Some(parent),
        percent: Some(percent),
        reserve,
        selection_basis: basis,
        validation: previous.validation,
    })
}

pub fn apply(store: &Store, percent: f64) -> Result<VisualSample> {
    // A live review connection may change exclusions while this process owns
    // the pipeline lock. Select and publish against the same write snapshot.
    let tx = store.edit()?;
    let sample = plan(store, percent)?;
    let current = load(
        store,
        &store.get("visual_sample")?.context("Missing sample")?,
    )?;
    if sample.target == current.target {
        tx.commit()?;
        return Ok(sample);
    }
    if sample.parent.is_some() && store.get("text_verification_plan")?.is_some() {
        ensure!(
            store.get("text_verification_result")?.is_some(),
            "Resume current crop preparation before expanding the sample"
        );
    }
    // The sample and current pointer commit together. Old manifests and all
    // source/job records are retained; no inference budget is reset here.
    let (_, body) = profile::save_rows(&tx, &sample)?;
    tx.commit()?;
    atomic_write(&store.root.join("visual-sample.json"), body.as_bytes())?;
    Ok(sample)
}

pub fn status(store: &Store) -> Result<Value> {
    let rows = history(store)?;
    let Some((id, current)) = rows.last() else {
        return Ok(json!({"frozen":false}));
    };
    let candidate = scouting::plan(store)?;
    let excluded = evidence::excluded(store)?;
    let history:Vec<_>=rows.iter().map(|(id,s)|json!({"id":id,"parent":s.parent,"target":s.target,"percent":s.percent.unwrap_or(candidate.percent),"added":s.allocation["added_count"].as_u64().unwrap_or(s.target as u64)})).collect();
    Ok(
        json!({"frozen":true,"revision":id,"percent":current.percent.unwrap_or(candidate.percent),"target":current.target,"eligible":candidate.eligible,"active":current.selected.iter().filter(|s|!excluded.contains(&s.asset)).count(),"reserve":if current.reserve.is_empty(){candidate.reserve.len()}else{current.reserve.len()},"expansions":rows.len()-1,"history":history,"discovery_face_count":candidate.faces.len(),"discovery_ocr_count":candidate.ocr.len(),"discovery_animal_count":candidate.animals.len(),"observation_repair_limit":current.target.div_ceil(10).max(1),"time_budgets_reset":false}),
    )
}
