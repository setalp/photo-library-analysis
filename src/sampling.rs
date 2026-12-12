use crate::{
    model::{Asset, Inventory, digest},
    store::{Store, atomic_write},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod scout_selection;
pub(crate) use scout_selection::{ALWAYS_READ_DOCUMENTS, named_document};
use scout_selection::{Events, FACE_DAY_LIMIT};

const BOOTSTRAP_VERSION: &str = "atlas-native-bootstrap-4";
const ANIMAL_BOOTSTRAP_VERSION: &str = "atlas-native-bootstrap-animals-1";

#[derive(Serialize, Deserialize)]
struct Bootstrap {
    version: String,
    initial: CandidatePlan,
    face_cap: usize,
    ocr_cap: usize,
    face_multiplier: usize,
    ocr_multiplier: usize,
    completed_plan: Option<String>,
    #[serde(default)]
    evidence_revision: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CandidatePlan {
    pub version: String,
    pub snapshot: String,
    pub seed: String,
    pub percent: f64,
    pub eligible: usize,
    #[serde(default)]
    pub eligible_assets: Vec<String>,
    pub target: usize,
    pub reserve: Vec<String>,
    pub faces: Vec<String>,
    pub ocr: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub animals: Vec<String>,
    pub uncovered_strata: Vec<String>,
    pub validation: String,
}

fn key(asset: &Asset) -> String {
    let month = asset
        .capture_day
        .as_deref()
        .and_then(|s| s.get(..7))
        .unwrap_or("undated");
    format!("{month}/{}", asset.origin)
}

pub fn order(assets: &[&Asset], seed: &str) -> Vec<String> {
    ordered(assets, seed, false)
}

pub(crate) fn reviewed_order(assets: &[&Asset], seed: &str) -> Vec<String> {
    ordered(assets, seed, true)
}

fn ordered(assets: &[&Asset], seed: &str, reviewed: bool) -> Vec<String> {
    // Round-robin over month/source strata, then day/place visits within a stratum.
    let mut strata = BTreeMap::<String, BTreeMap<String, Vec<&Asset>>>::new();
    for a in assets {
        // Approximately 5 km cells; longitude width follows latitude. These are
        // coverage buckets, not asserted venues or visit boundaries.
        let place = a
            .gps
            .map(|p| {
                let band = ((p[0] + 90.0) * 111.195 / 5.0).floor();
                let center = ((band + 0.5) * 5.0 / 111.195 - 90.0).clamp(-90.0, 90.0);
                let longitude =
                    ((p[1] + 180.0) * 111.195 * center.to_radians().cos() / 5.0).floor();
                format!("{band}/{longitude}")
            })
            .unwrap_or_else(|| "unknown".into());
        let visit = format!("{}/{place}", a.capture_day.as_deref().unwrap_or("unknown"));
        let stratum = if reviewed {
            format!("{}/{}", key(a), source_family(a))
        } else {
            key(a)
        };
        strata
            .entry(stratum)
            .or_default()
            .entry(visit)
            .or_default()
            .push(a);
    }
    let mut queues = Vec::new();
    for (stratum, visits) in strata {
        let mut visits: Vec<_> = visits
            .into_iter()
            .map(|(visit, mut items)| {
                items.sort_by_cached_key(|a| digest(format!("{seed}/{}", a.id).as_bytes()));
                if reviewed {
                    // Take a representative from each likely burst before
                    // revisiting one. All files remain separate evidence.
                    let mut seen = BTreeSet::new();
                    let (mut first, rest): (Vec<_>, Vec<_>) = items
                        .into_iter()
                        .partition(|a| burst_key(a).is_none_or(|k| seen.insert(k)));
                    first.extend(rest);
                    items = first;
                }
                (
                    digest(format!("{seed}/{visit}").as_bytes()),
                    VecDeque::from(items.iter().map(|a| a.id.clone()).collect::<Vec<_>>()),
                )
            })
            .collect();
        visits.sort_by(|a, b| a.0.cmp(&b.0));
        let mut sequence = VecDeque::new();
        loop {
            let mut changed = false;
            for (_, q) in &mut visits {
                if let Some(id) = q.pop_front() {
                    sequence.push_back(id);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        queues.push((digest(format!("{seed}/{stratum}").as_bytes()), sequence));
    }
    queues.sort_by(|a, b| a.0.cmp(&b.0));
    let mut result = Vec::new();
    loop {
        let mut changed = false;
        for (_, queue) in &mut queues {
            if let Some(id) = queue.pop_front() {
                result.push(id);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    result
}

fn source_family(asset: &Asset) -> String {
    let names: Vec<_> = asset
        .copies
        .iter()
        .map(|c| {
            c.member
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
        })
        .collect();
    for (prefixes, family) in [
        (&["screenshot", "screen_"][..], "screenshot"),
        (&["scan", "scanned_"][..], "scan"),
        (&["whatsapp", "received_", "signal-"][..], "shared"),
    ] {
        if names
            .iter()
            .any(|name| prefixes.iter().any(|p| name.starts_with(p)))
        {
            return family.into();
        }
    }
    asset
        .metadata
        .values
        .iter()
        .filter(|v| v.field == "camera_model")
        .filter_map(|v| v.value.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .min()
        .unwrap_or_else(|| "unknown-device".into())
}

fn burst_key(asset: &Asset) -> Option<(String, i64, u32)> {
    if asset.date_conflict || asset.origin != "possible_camera" {
        return None;
    }
    let utc = chrono::DateTime::parse_from_rfc3339(asset.capture_utc.as_deref()?).ok()?;
    let filename = asset.copies.first()?.member.rsplit('/').next()?;
    let (stem, _) = filename.rsplit_once('.')?;
    let stem = stem.to_ascii_lowercase();
    let (prefix, sequence) = stem.split_once('_')?;
    if !matches!(prefix, "img" | "dsc" | "dscn") || !(3..=6).contains(&sequence.len()) {
        return None;
    }
    let sequence = sequence.parse::<u32>().ok()?;
    Some((
        source_family(asset),
        utc.timestamp().div_euclid(120),
        sequence / 8,
    ))
}

pub fn candidates(
    inventory: &Inventory,
    percent: f64,
    seed: &str,
    face_multiplier: usize,
    ocr_multiplier: usize,
) -> Result<CandidatePlan> {
    ensure!(
        inventory.complete,
        "Finish inventory before freezing candidate pools"
    );
    ensure!(
        percent.is_finite() && percent > 0.0 && percent <= 100.0,
        "Percentage must be in (0,100]"
    );
    ensure!(
        (1..=100).contains(&face_multiplier) && (1..=100).contains(&ocr_multiplier),
        "Candidate multipliers must be 1–100"
    );
    let assets: Vec<_> = inventory
        .assets
        .iter()
        .filter(|a| a.kind == "still")
        .collect();
    let target = ((assets.len() as f64 * percent / 100.0).ceil() as usize).min(assets.len());
    let ordered = order(&assets, seed);
    let reserve: Vec<_> = ordered.iter().take(target.div_ceil(5)).cloned().collect();
    let reserved: BTreeSet<_> = reserve.iter().cloned().collect();
    let mut text_assets = assets.clone();
    text_assets.sort_by_key(|a| a.origin != "possible_screenshot");
    // Text-like and uncertain-origin queues alternate; reserve always included.
    let text: Vec<_> = text_assets
        .iter()
        .copied()
        .filter(|a| a.origin == "possible_screenshot")
        .collect();
    let others: Vec<_> = assets
        .iter()
        .copied()
        .filter(|a| a.origin != "possible_screenshot")
        .collect();
    let mut text_order: VecDeque<_> = order(&text, &format!("{seed}/ocr")).into();
    let mut other_order: VecDeque<_> = order(&others, &format!("{seed}/ocr")).into();
    let mut ocr = reserve.clone();
    while ocr.len() < target.saturating_mul(ocr_multiplier).min(assets.len()) {
        let mut added = false;
        for q in [&mut text_order, &mut other_order] {
            while let Some(id) = q.pop_front() {
                if !reserved.contains(&id) {
                    ocr.push(id);
                    added = true;
                    break;
                }
            }
            if ocr.len() >= target.saturating_mul(ocr_multiplier).min(assets.len()) {
                break;
            }
        }
        if !added {
            break;
        }
    }
    let faces = ordered
        .iter()
        .take(target.saturating_mul(face_multiplier).min(assets.len()))
        .cloned()
        .collect();
    let covered: BTreeSet<_> = assets
        .iter()
        .filter(|a| reserved.contains(&a.id))
        .map(|a| key(a))
        .collect();
    let all: BTreeSet<_> = assets.iter().map(|a| key(a)).collect();
    let mut eligible_assets: Vec<_> = assets.iter().map(|a| a.id.clone()).collect();
    eligible_assets.sort();
    Ok(CandidatePlan {
        version: "atlas-candidates-development-2".into(),
        snapshot: inventory.snapshot.clone(),
        seed: seed.into(),
        percent,
        eligible: assets.len(),
        eligible_assets,
        target,
        reserve,
        faces,
        ocr,
        animals: Vec::new(),
        uncovered_strata: all.difference(&covered).cloned().collect(),
        validation: "Development policy; candidate-width and held-out quality gates remain open"
            .into(),
    })
}

pub(crate) fn interleave(pools: Vec<Vec<String>>) -> Vec<String> {
    let mut queues: Vec<VecDeque<_>> = pools.into_iter().map(VecDeque::from).collect();
    let mut used = BTreeSet::new();
    let mut result = vec![];
    loop {
        let mut added = false;
        for q in &mut queues {
            while let Some(s) = q.pop_front() {
                if used.insert(s.clone()) {
                    result.push(s);
                    added = true;
                    break;
                }
            }
        }
        if !added {
            break;
        }
    }
    result
}
fn fill(retained: &[String], ordered: Vec<String>, cap: usize) -> Vec<String> {
    let mut result = retained.to_vec();
    let mut used: BTreeSet<_> = retained.iter().cloned().collect();
    for s in ordered {
        if result.len() >= cap {
            break;
        }
        if used.insert(s.clone()) {
            result.push(s);
        }
    }
    result
}
fn day_order(ids: &[String], assets: &BTreeMap<&str, &Asset>, seed: &str) -> Vec<String> {
    let mut by_day = BTreeMap::<String, Vec<&Asset>>::new();
    for s in ids {
        if let Some(a) = assets.get(s.as_str()) {
            by_day
                .entry(a.capture_day.clone().unwrap_or_else(|| "undated".into()))
                .or_default()
                .push(a);
        }
    }
    let mut days: Vec<_> = by_day.into_values().map(|a| order(&a, seed)).collect();
    if days.len() > 2 {
        let last = days.pop().unwrap();
        days.insert(1, last);
    }
    interleave(days)
}
/// New-run bootstrap policy. Its initial and final native budgets are frozen
/// before any probe executes; the second tranche may use first-tranche results.
pub fn candidates_for_store(
    store: &Store,
    inv: &Inventory,
    percent: f64,
    seed: &str,
    face_multiplier: usize,
    ocr_multiplier: usize,
) -> Result<CandidatePlan> {
    let automatic = crate::animals::enabled(store)?;
    let bootstrap_version = if automatic {
        ANIMAL_BOOTSTRAP_VERSION
    } else {
        BOOTSTRAP_VERSION
    };
    if let Some(body) = store.get("native_bootstrap_plan")? {
        let frozen: Bootstrap = serde_json::from_str(&body)?;
        ensure!(
            (frozen.version == bootstrap_version || frozen.completed_plan.is_some())
                && frozen.initial.snapshot == inv.snapshot
                && frozen.initial.percent == percent
                && frozen.initial.seed == seed
                && frozen.face_multiplier == face_multiplier
                && frozen.ocr_multiplier == ocr_multiplier,
            "Native discovery policy is already frozen"
        );
        if let Some(id) = store.get("candidates")? {
            let body: String =
                store
                    .db
                    .query_row("SELECT body FROM samples WHERE id=?", [id], |r| r.get(0))?;
            return Ok(serde_json::from_str(&body)?);
        }
        return Ok(frozen.initial);
    }
    let mut plan = candidates(inv, percent, seed, face_multiplier, ocr_multiplier)?;
    let face_cap = plan.faces.len();
    let ocr_cap = plan.ocr.len();
    let assets: Vec<_> = inv.assets.iter().filter(|a| a.kind == "still").collect();
    let events = Events::new(&assets);
    let face_goal = plan.target.min(face_cap);
    plan.faces = events.face_fill(&reviewed_order(&assets, seed), &[], face_goal);
    plan.reserve = plan
        .faces
        .iter()
        .take(plan.target.div_ceil(5))
        .cloned()
        .collect();
    let reserved: BTreeSet<_> = plan.reserve.iter().collect();
    let covered: BTreeSet<_> = assets
        .iter()
        .filter(|a| reserved.contains(&a.id))
        .map(|a| key(a))
        .collect();
    let strata: BTreeSet<_> = assets.iter().map(|a| key(a)).collect();
    plan.uncovered_strata = strata.difference(&covered).cloned().collect();
    plan.ocr = events.ocr(&assets, seed, &plan.reserve, plan.target.min(ocr_cap));
    plan.version = if automatic {
        "atlas-candidates-animals-1"
    } else {
        "atlas-candidates-context-4"
    }
    .into();
    if automatic {
        plan.animals = interleave(vec![plan.faces.clone(), plan.reserve.clone()]);
    }
    plan.validation = "First native tranche spreads face scouting across events and gives OCR a separate text-priority queue.".into();
    store.write(|tx| {
        tx.set(
            "native_bootstrap_plan",
            &serde_json::to_string(&Bootstrap {
                version: bootstrap_version.into(),
                initial: plan.clone(),
                face_cap,
                ocr_cap,
                face_multiplier,
                ocr_multiplier,
                completed_plan: None,
                evidence_revision: None,
            })?,
        )
    })?;
    Ok(plan)
}

/// Called after bounded first-tranche scouting retries and before final scouting.
/// Appends a candidate snapshot; successful native work is reused by scouting.
pub fn complete_bootstrap(store: &Store) -> Result<Value> {
    let Some(body) = store.get("native_bootstrap_plan")? else {
        return Ok(json!({"state":"not_applicable"}));
    };
    let mut frozen: Bootstrap = serde_json::from_str(&body)?;
    if let Some(id) = frozen.completed_plan {
        return Ok(json!({"state":"complete","candidate_plan":id}));
    }
    ensure!(
        frozen.version == BOOTSTRAP_VERSION
            || (frozen.version == ANIMAL_BOOTSTRAP_VERSION && crate::animals::enabled(store)?),
        "This candidate plan needs the app build that started scouting"
    );
    // Read the first tranche and commit the resulting plan in one snapshot.
    let tx = store.edit()?;
    ensure!(
        store.get("visual_sample")?.is_none(),
        "Cannot extend native bootstrap after visual selection freeze"
    );
    for (stage, ids) in [
        ("faces", &frozen.initial.faces),
        ("ocr", &frozen.initial.ocr),
        ("animals", &frozen.initial.animals),
    ] {
        for source in ids {
            let ready:i64=store.db.query_row("SELECT count(*) FROM observations WHERE asset=? AND stage=? AND (status IN ('done','blocked') OR (status='failed' AND attempts>=2))",rusqlite::params![source,stage],|r|r.get(0))?;
            ensure!(
                ready == 1,
                "Finish or exhaust initial native scouting before its adaptive tranche"
            );
        }
    }
    let inv = crate::evidence::active_inventory(store)?;
    ensure!(
        inv.snapshot == frozen.initial.snapshot,
        "Inventory changed during native bootstrap"
    );
    let frame: BTreeSet<_> = frozen.initial.eligible_assets.iter().collect();
    let assets: Vec<_> = inv
        .assets
        .iter()
        .filter(|a| frame.contains(&a.id))
        .collect();
    let events = Events::new(&assets);
    let ranked = reviewed_order(&assets, &frozen.initial.seed);
    let mut plan = frozen.initial.clone();
    let follow_up_allowance = frozen.face_cap.saturating_sub(plan.faces.len()) / 5;
    if follow_up_allowance > 0 {
        let units = crate::evidence_units::build(&inv);
        let people = crate::scouting::people(store)?;
        plan.faces.extend(events.same_day_faces(
            &ranked,
            &plan.faces,
            &people,
            &units,
            follow_up_allowance,
        ));
        plan.faces = events.face_fill(
            &ranked,
            &plan.faces,
            frozen.face_cap.saturating_sub(follow_up_allowance),
        );
        let nearby = events.cross_day_faces(ranked.iter().cloned(), &people, &units);
        plan.faces = fill(
            &plan.faces,
            events.order(nearby, &plan.faces, 1, FACE_DAY_LIMIT),
            frozen.face_cap,
        );
    }
    if plan.faces.len() < frozen.face_cap {
        plan.faces = events.face_fill(&ranked, &plan.faces, frozen.face_cap);
    }
    plan.ocr = events.ocr(&assets, &plan.seed, &plan.ocr, frozen.ocr_cap);
    if frozen.version == ANIMAL_BOOTSTRAP_VERSION {
        plan.animals = interleave(vec![plan.faces.clone(), plan.reserve.clone()]);
        ensure!(
            plan.animals.len() <= frozen.face_cap,
            "Animal scouting exceeded frozen face-source cap"
        );
    }
    plan.validation = "Second native tranche covers new events with bounded same-day and cross-day face follow-up and a separate text-priority queue.".into();
    let body = serde_json::to_string(&plan)?;
    let id = digest(body.as_bytes());
    frozen.completed_plan = Some(id.clone());
    frozen.evidence_revision = Some(crate::profile::revision(store)?);
    tx.execute(
        "INSERT OR IGNORE INTO samples VALUES(?,?,?)",
        rusqlite::params![id, plan.snapshot, body],
    )?;
    tx.set("candidates", &id)?;
    tx.set("native_bootstrap_plan", &serde_json::to_string(&frozen)?)?;
    tx.commit()?;
    atomic_write(&store.root.join("candidates.json"), body.as_bytes())?;
    let mut result = json!({"state":"complete","candidate_plan":id,"faces":plan.faces.len(),"ocr":plan.ocr.len(),"face_cap":frozen.face_cap,"ocr_cap":frozen.ocr_cap});
    if frozen.version == ANIMAL_BOOTSTRAP_VERSION {
        result["animals"] = json!(plan.animals.len());
        result["animal_cap"] = json!(frozen.face_cap);
    }
    Ok(result)
}

/// Within-quota ordering for v2 visual selection. Shared place/episode units,
/// reviewed anonymous membership, and independent dates replace presentation.
pub fn context_order(
    bucket: usize,
    assets: &[&Asset],
    inv: &Inventory,
    people: &[crate::scouting::Person],
    seed: &str,
) -> Vec<String> {
    let index: BTreeMap<_, _> = assets.iter().map(|a| (a.id.as_str(), *a)).collect();
    let units = crate::evidence_units::build(inv);
    let mut groups: Vec<(String, Vec<String>)> = match bucket {
        0 => people
            .iter()
            .map(|p| {
                let mut ids: Vec<_> = p
                    .faces
                    .iter()
                    .map(|f| f.asset.clone())
                    .filter(|s| index.contains_key(s.as_str()))
                    .collect();
                ids.sort();
                ids.dedup();
                (digest(ids.join("/").as_bytes()), ids)
            })
            .filter(|(_, ids)| ids.len() >= 2)
            .collect(),
        1 => units
            .places
            .iter()
            .flat_map(|p| p.periods.iter())
            .filter(|p| p.first != p.last)
            .map(|p| (p.id.clone(), p.source_ids.clone()))
            .collect(),
        2 => units
            .episodes
            .iter()
            .map(|e| {
                (
                    format!("{}/{}", if e.away_candidate { "0" } else { "1" }, e.id),
                    e.source_ids.clone(),
                )
            })
            .collect(),
        _ => return order(assets, seed),
    };
    groups.sort_by_cached_key(|(key, _)| digest(format!("{seed}/{key}").as_bytes()));
    if bucket == 2 {
        // A large recurrent region must not bury the few away episodes. Keep
        // deterministic ordering within each pool, then alternate the pools.
        let (away, recurring): (Vec<_>, Vec<_>) = groups
            .into_iter()
            .partition(|(key, _)| key.starts_with("0/"));
        let mut queues = [VecDeque::from(away), VecDeque::from(recurring)];
        groups = vec![];
        loop {
            let mut added = false;
            for queue in &mut queues {
                if let Some(group) = queue.pop_front() {
                    groups.push(group);
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
    }
    let mut queues: Vec<VecDeque<_>> = groups
        .into_iter()
        .map(|(_, ids)| VecDeque::from(day_order(&ids, &index, seed)))
        .collect();
    let mut result = vec![];
    let mut used = BTreeSet::new();
    loop {
        let mut added = false;
        for q in &mut queues {
            for _ in 0..if bucket == 1 { 2 } else { 1 } {
                while let Some(s) = q.pop_front() {
                    if used.insert(s.clone()) {
                        result.push(s);
                        added = true;
                        break;
                    }
                }
            }
        }
        if !added {
            break;
        }
    }
    result.extend(
        order(assets, seed)
            .into_iter()
            .filter(|s| used.insert(s.clone())),
    );
    result
}
