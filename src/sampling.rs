use crate::{
    model::{Asset, Inventory, digest},
    store::{Store, atomic_write},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod scout_selection;
use scout_selection::{Events, FACE_DAY_LIMIT};

const BOOTSTRAP_VERSION: &str = "atlas-native-bootstrap-5";
const ANIMAL_BOOTSTRAP_VERSION: &str = "atlas-native-bootstrap-animals-3";
/// Bootstraps saved by the previous build stay resumable: the saved format
/// is unchanged, and completing one applies the current scan sizes.
const LEGACY_BOOTSTRAP_VERSION: &str = "atlas-native-bootstrap-4";
const LEGACY_ANIMAL_BOOTSTRAP_VERSIONS: [&str; 2] = [
    "atlas-native-bootstrap-animals-2",
    "atlas-native-bootstrap-animals-1",
];

fn plain_bootstrap(version: &str) -> bool {
    version == BOOTSTRAP_VERSION || version == LEGACY_BOOTSTRAP_VERSION
}

fn animal_bootstrap(version: &str) -> bool {
    version == ANIMAL_BOOTSTRAP_VERSION || LEGACY_ANIMAL_BOOTSTRAP_VERSIONS.contains(&version)
}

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
    let reserve: Vec<_> = ordered.iter().take(reserve_size(target)).cloned().collect();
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
    let ocr_goal = scan_size(target, ocr_multiplier, assets.len(), OCR_SCAN);
    while ocr.len() < ocr_goal {
        let mut added = false;
        for q in [&mut text_order, &mut other_order] {
            while let Some(id) = q.pop_front() {
                if !reserved.contains(&id) {
                    ocr.push(id);
                    added = true;
                    break;
                }
            }
            if ocr.len() >= ocr_goal {
                break;
            }
        }
        if !added {
            break;
        }
    }
    let faces = ordered
        .iter()
        .take(face_scan_size(target, assets.len()))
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

/// The on-device face and text scan costs about 0.2 s a photo, some 300 times
/// less than a model analysis, so it covers far more of the library than the
/// model sample does: who appears with whom, across which years, is counted
/// from it, and documents are found by it.
///
/// Faces: ten times the sample the person chose, at least 5,000 photos or
/// half the library, whichever is smaller, and at most 20,000 (about 70
/// minutes). A 1% sample scans faces on a tenth of the library, a 5% sample
/// on half of it, always within the floor and the ceiling.
const FACE_SCAN_PER_SAMPLE: usize = 10;
const FACE_SCAN_FLOOR: usize = 5_000;
const FACE_SCAN_CEILING: usize = 20_000;

/// Photos the face and text scans will cover, for the time estimate before
/// the scan lists exist. The pipeline scans text at twice the sample.
pub fn planned_scan_sizes(target: usize, eligible: usize) -> (usize, usize) {
    (
        face_scan_size(target, eligible),
        scan_size(target, 2, eligible, OCR_SCAN),
    )
}

fn face_scan_size(target: usize, eligible: usize) -> usize {
    target
        .saturating_mul(FACE_SCAN_PER_SAMPLE)
        .max(FACE_SCAN_FLOOR.min(eligible.div_ceil(2)))
        .min(FACE_SCAN_CEILING)
        .min(eligible)
}

/// Text: a share of the library up to about 40,000 photos; beyond that it
/// grows with the square root of the size, so a very large library still
/// gets more coverage while the scan time grows slowly.
/// (share, photos per square-root photo, most photos)
const OCR_SCAN: (f64, f64, usize) = (0.05, 10.0, 7_000);

/// Text photos scanned: the larger of the sample-based count and the library
/// part, at most 7,000.
fn scan_size(
    target: usize,
    multiplier: usize,
    eligible: usize,
    (share, per_root, most): (f64, f64, usize),
) -> usize {
    let n = eligible as f64;
    let library = (n * share).min(n.sqrt() * per_root).ceil() as usize;
    target
        .saturating_mul(multiplier)
        .max(library.min(most))
        .min(eligible)
}

/// Photos picked at random for the model sample. Kept small: random picks
/// rarely support a finding; the rest of the sample is chosen for what it can
/// show.
pub fn reserve_size(target: usize) -> usize {
    target.div_ceil(20)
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
            (frozen.version == bootstrap_version
                || (automatic && animal_bootstrap(&frozen.version))
                || (!automatic && plain_bootstrap(&frozen.version))
                || frozen.completed_plan.is_some())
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
        .take(reserve_size(plan.target))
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
        "atlas-candidates-animals-2"
    } else {
        "atlas-candidates-context-5"
    }
    .into();
    if automatic {
        plan.animals = animal_probes(&plan, face_multiplier);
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

/// The first tranche probes animals at the sample's scale.
fn animal_probes(plan: &CandidatePlan, face_multiplier: usize) -> Vec<String> {
    let mut probes = interleave(vec![plan.faces.clone(), plan.reserve.clone()]);
    probes.truncate(
        plan.target
            .saturating_mul(face_multiplier)
            .max(plan.reserve.len()),
    );
    probes
}

/// The second tranche probes animals on every photo of the face scan, which
/// grows with the chosen sample size. Animal detection rides on the same
/// on-device request as the face scan, so it adds little time, and pets are
/// rarer than people: in testing, a smaller probe found too few animals for
/// appearance grouping to link one pet's sightings.
fn final_animal_probes(plan: &CandidatePlan, face_cap: usize) -> Vec<String> {
    let mut probes = interleave(vec![plan.faces.clone(), plan.reserve.clone()]);
    probes.truncate(face_cap.max(plan.reserve.len()));
    probes
}

/// Share of the face scan added as animal follow-up probes: one in twenty,
/// so a 5,000-photo face scan probes at most 250 more photos (about a minute).
const ANIMAL_FOLLOW_UP_SHARE: usize = 20;

fn animal_follow_up_allowance(face_cap: usize) -> usize {
    face_cap / ANIMAL_FOLLOW_UP_SHARE
}

/// Sources where the first tranche saw at least one animal.
fn first_tranche_sightings(store: &Store, probed: &[String]) -> Result<BTreeSet<String>> {
    let probed: BTreeSet<_> = probed.iter().collect();
    Ok(crate::animals::detections(store)?
        .into_iter()
        .filter(|d| probed.contains(&d.source_id))
        .map(|d| d.source_id)
        .collect())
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
        plain_bootstrap(&frozen.version)
            || (animal_bootstrap(&frozen.version) && crate::animals::enabled(store)?),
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
    if animal_bootstrap(&frozen.version) {
        plan.animals = final_animal_probes(&plan, frozen.face_cap);
        // Pets are rare and their appearance varies between days: probe more
        // photos from the dates and events where the first tranche saw one.
        let allowance = animal_follow_up_allowance(frozen.face_cap);
        let sightings = first_tranche_sightings(store, &frozen.initial.animals)?;
        let follow_up = events.animal_days(&ranked, &plan.animals, &sightings, allowance);
        plan.animals.extend(follow_up);
        ensure!(
            plan.animals.len() <= frozen.face_cap + allowance,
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
    if animal_bootstrap(&frozen.version) {
        result["animals"] = json!(plan.animals.len());
        result["animal_cap"] = json!(frozen.face_cap + animal_follow_up_allowance(frozen.face_cap));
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
    if bucket == 0 {
        return person_order(assets, people, seed);
    }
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

/// How well one photo shows one reviewed person, best first: with the owner
/// (for anyone else), then a frame with fewer people (two is the clearest
/// pair, one the clearest portrait, a crowd says least), then a larger and
/// sharper face.
type PhotoRank = (bool, u8, std::cmp::Reverse<i64>, std::cmp::Reverse<i64>);

struct FaceIndex<'a> {
    per_photo: BTreeMap<&'a str, usize>,
    owner: BTreeSet<&'a str>,
}

impl<'a> FaceIndex<'a> {
    fn new(people: &'a [crate::scouting::Person]) -> Self {
        let mut per_photo = BTreeMap::<&str, usize>::new();
        for face in people.iter().flat_map(|p| &p.faces) {
            *per_photo.entry(face.asset.as_str()).or_default() += 1;
        }
        let owner = people
            .iter()
            .filter(|p| p.owner)
            .flat_map(|p| p.faces.iter().map(|f| f.asset.as_str()))
            .collect();
        Self { per_photo, owner }
    }

    fn rank(&self, person: &crate::scouting::Person, face: &crate::scouting::Face) -> PhotoRank {
        let crowd = match self
            .per_photo
            .get(face.asset.as_str())
            .copied()
            .unwrap_or(1)
        {
            2 => 0,
            1 => 1,
            3 | 4 => 2,
            _ => 3,
        };
        let side = face.pixels.unwrap_or_else(|| {
            face.box_normalized
                .get(2..4)
                .map_or(0., |wh| wh[0].min(wh[1]) * 1000.)
        });
        (
            !person.owner && !self.owner.contains(face.asset.as_str()),
            crowd,
            std::cmp::Reverse(side.round() as i64),
            std::cmp::Reverse(face.sharpness.unwrap_or(0.).round() as i64),
        )
    }
}

fn named(person: &crate::scouting::Person) -> bool {
    person.owner
        || person
            .label
            .as_deref()
            .is_some_and(|l| !l.trim().is_empty())
}

/// One person's photos best first, one per year before a second from the
/// same year, so a role guess sees the relationship over time.
fn spread_by_year(
    person: &crate::scouting::Person,
    faces: &FaceIndex,
    index: &BTreeMap<&str, &Asset>,
    seed: &str,
) -> Vec<String> {
    let mut ranked: Vec<(PhotoRank, String, &str, &str)> = person
        .faces
        .iter()
        .filter_map(|f| {
            let asset = index.get(f.asset.as_str())?;
            let year = asset
                .capture_day
                .as_deref()
                .and_then(|d| d.get(..4))
                .unwrap_or("undated");
            let tie = digest(format!("{seed}/{}", f.asset).as_bytes());
            Some((faces.rank(person, f), tie, f.asset.as_str(), year))
        })
        .collect();
    ranked.sort();
    by_year(ranked.into_iter().map(|(_, _, asset, year)| (asset, year)))
}

/// Photos in the given order, the best of each year before a second from
/// any year.
fn by_year<'a>(ranked: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<String> {
    let mut years = BTreeMap::<&str, VecDeque<String>>::new();
    let mut first_seen = vec![];
    for (asset, year) in ranked {
        if !years.contains_key(year) {
            first_seen.push(year);
        }
        years.entry(year).or_default().push_back(asset.to_owned());
    }
    let mut queues: Vec<_> = first_seen
        .into_iter()
        .filter_map(|y| years.remove(y))
        .collect();
    let mut out = vec![];
    let mut used = BTreeSet::new();
    loop {
        let mut added = false;
        for queue in &mut queues {
            while let Some(asset) = queue.pop_front() {
                if used.insert(asset.clone()) {
                    out.push(asset);
                    added = true;
                    break;
                }
            }
        }
        if !added {
            return out;
        }
    }
}

/// Recurring-person order: the people the owner named (and the owner) take
/// turns, each contributing their best photo not yet chosen; unnamed groups
/// follow. Replaces a random photo per group with the clearest one.
fn person_order(assets: &[&Asset], people: &[crate::scouting::Person], seed: &str) -> Vec<String> {
    let index: BTreeMap<_, _> = assets.iter().map(|a| (a.id.as_str(), *a)).collect();
    let faces = FaceIndex::new(people);
    let mut groups: Vec<(bool, String, Vec<String>)> = people
        .iter()
        .filter(|p| named(p) || p.faces.len() >= 2)
        .map(|p| {
            (
                !named(p),
                digest(format!("{seed}/{}", p.id).as_bytes()),
                spread_by_year(p, &faces, &index, seed),
            )
        })
        .filter(|(_, _, photos)| !photos.is_empty())
        .collect();
    groups.sort();
    let (named_groups, others): (Vec<_>, Vec<_>) = groups.into_iter().partition(|g| !g.0);
    let mut result = vec![];
    let mut used = BTreeSet::new();
    for tier in [named_groups, others] {
        let mut queues: Vec<VecDeque<String>> = tier
            .into_iter()
            .map(|(_, _, photos)| photos.into())
            .collect();
        loop {
            let mut added = false;
            for queue in &mut queues {
                while let Some(asset) = queue.pop_front() {
                    if used.insert(asset.clone()) {
                        result.push(asset);
                        added = true;
                        break;
                    }
                }
            }
            if !added {
                break;
            }
        }
    }
    result.extend(
        order(assets, seed)
            .into_iter()
            .filter(|s| used.insert(s.clone())),
    );
    result
}

/// Photos of the owner with each named person that a focused first pass
/// analyses, by the person's rank in photos shared with the owner across the
/// scanned library: (people, photos each). The twelve most photographed get
/// four, room for the pair-photo guess's two answers with a failed or
/// unreadable photo to spare; the next eighteen get two, the fewest that
/// guess decides from. Everyone after them gets one, so each named person
/// with a photo with the owner is seen, and follow-up rounds rarely need to
/// fetch more.
pub const PAIR_TIERS: [(usize, usize); 2] = [(12, 4), (18, 2)];
/// Pair photos for everyone ranked after the tiers.
pub const PAIR_TAIL: usize = 1;
/// The most pair photos the tiers take: 12 × 4 + 18 × 2 = 84; later people
/// add one each, within the third of the share.
pub const PAIR_PHOTOS: usize =
    PAIR_TIERS[0].0 * PAIR_TIERS[0].1 + PAIR_TIERS[1].0 * PAIR_TIERS[1].1;

/// Pair photos for the named person at `rank` (0 is the person who shares
/// the most photos with the owner).
pub fn pair_quota(rank: usize) -> usize {
    let mut first = 0;
    for (people, photos) in PAIR_TIERS {
        if rank < first + people {
            return photos;
        }
        first += people;
    }
    PAIR_TAIL
}

/// Whether two face boxes are complete and far enough apart that a crop of
/// both shows who is left and who is right, as the pair-photo guess needs.
fn side_by_side(a: &crate::scouting::Face, b: &crate::scouting::Face) -> bool {
    let complete = |f: &crate::scouting::Face| {
        let b = &f.box_normalized;
        b.len() == 4 && b.iter().all(|n| n.is_finite()) && b[2] > 0.0 && b[3] > 0.0
    };
    if !complete(a) || !complete(b) {
        return false;
    }
    let (a, b) = (&a.box_normalized, &b.box_normalized);
    ((a[0] + a[2] / 2.0) - (b[0] + b[2] / 2.0)).abs() >= 0.6 * a[2].max(b[2])
}

/// One named person's photos with the owner, best first: photos where both
/// faces sit side by side, then the clearest (fewest people, largest and
/// sharpest face); one per year, and one per day before a second from the
/// same day, so a single occasion cannot fill a person's share.
fn pair_order(
    person: &crate::scouting::Person,
    owner_faces: &BTreeMap<&str, Vec<&crate::scouting::Face>>,
    faces: &FaceIndex,
    index: &BTreeMap<&str, &Asset>,
    seed: &str,
) -> Vec<String> {
    let mut ranked: Vec<(bool, PhotoRank, String, &str, &str)> = person
        .faces
        .iter()
        .filter_map(|f| {
            let asset = index.get(f.asset.as_str())?;
            let mine = owner_faces.get(f.asset.as_str())?;
            let apart = mine.iter().any(|o| side_by_side(o, f));
            let year = asset
                .capture_day
                .as_deref()
                .and_then(|d| d.get(..4))
                .unwrap_or("undated");
            let tie = digest(format!("{seed}/{}", f.asset).as_bytes());
            Some((!apart, faces.rank(person, f), tie, f.asset.as_str(), year))
        })
        .collect();
    ranked.sort();
    let spread = by_year(
        ranked
            .into_iter()
            .map(|(_, _, _, asset, year)| (asset, year)),
    );
    let mut days = BTreeSet::new();
    let (first, rest): (Vec<_>, Vec<_>) = spread.into_iter().partition(|asset| {
        index
            .get(asset.as_str())
            .and_then(|a| a.capture_day.as_deref())
            .is_none_or(|day| days.insert(day))
    });
    first.into_iter().chain(rest).collect()
}

/// Photos of the owner with a person the owner named: the evidence a
/// relationship guess needs most, and rarely taken because the owner usually
/// holds the camera. Named people take turns, most photographed with the
/// owner across the scanned library first and each person's best photo
/// first, until each has `quota(rank)` photos with the owner (a photo with the owner and two
/// named people side by side counts for both) or none left, up to `cap` in all. Taking
/// turns gives everyone with such a photo at least one before anyone gets a
/// second, so people with few photos are not crowded out.
pub fn owner_pairs(
    assets: &[&Asset],
    people: &[crate::scouting::Person],
    cap: usize,
    quota: impl Fn(usize) -> usize,
    seed: &str,
) -> Vec<String> {
    let index: BTreeMap<_, _> = assets.iter().map(|a| (a.id.as_str(), *a)).collect();
    let faces = FaceIndex::new(people);
    let mut owner_faces = BTreeMap::<&str, Vec<&crate::scouting::Face>>::new();
    for face in people.iter().filter(|p| p.owner).flat_map(|p| &p.faces) {
        owner_faces
            .entry(face.asset.as_str())
            .or_default()
            .push(face);
    }
    let named_people: Vec<_> = people.iter().filter(|p| !p.owner && named(p)).collect();
    // Who else each photo also counts for: named people whose face sits side
    // by side with the owner's, so the photo gives their pair a usable crop.
    let mut members = BTreeMap::<&str, BTreeSet<&str>>::new();
    for person in &named_people {
        for face in &person.faces {
            if owner_faces
                .get(face.asset.as_str())
                .is_some_and(|mine| mine.iter().any(|o| side_by_side(o, face)))
            {
                members
                    .entry(face.asset.as_str())
                    .or_default()
                    .insert(person.id.as_str());
            }
        }
    }
    // Ranked as the pair-photo guess ranks them: photos shared with the
    // owner across the scanned library, then a seeded tie-break.
    let mut ranked: Vec<_> = named_people
        .iter()
        .map(|p| {
            let shared: BTreeSet<_> = p
                .faces
                .iter()
                .map(|f| f.asset.as_str())
                .filter(|a| owner_faces.contains_key(a))
                .collect();
            (
                std::cmp::Reverse(shared.len()),
                digest(format!("{seed}/{}", p.id).as_bytes()),
                p.id.as_str(),
                VecDeque::from(pair_order(p, &owner_faces, &faces, &index, seed)),
            )
        })
        .filter(|(_, _, _, photos)| !photos.is_empty())
        .collect();
    ranked.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut queues: Vec<(usize, &str, VecDeque<String>)> = ranked
        .into_iter()
        .enumerate()
        .map(|(rank, (_, _, id, photos))| (quota(rank), id, photos))
        .collect();
    let mut out = vec![];
    let mut used = BTreeSet::new();
    let mut taken = BTreeMap::<&str, usize>::new();
    while out.len() < cap {
        let mut added = false;
        for (limit, id, queue) in &mut queues {
            if taken.get(id).copied().unwrap_or(0) >= *limit {
                continue;
            }
            while let Some(asset) = queue.pop_front() {
                if used.insert(asset.clone()) {
                    let mut counts: BTreeSet<&str> = BTreeSet::from([*id]);
                    counts.extend(members.get(asset.as_str()).into_iter().flatten());
                    for member in counts {
                        *taken.entry(member).or_default() += 1;
                    }
                    out.push(asset);
                    added = true;
                    break;
                }
            }
            if out.len() >= cap {
                break;
            }
        }
        if !added {
            break;
        }
    }
    out
}

#[cfg(test)]
mod scan_tests {
    use super::face_scan_size;

    #[test]
    fn the_face_scan_is_ten_times_the_chosen_sample_within_its_bounds() {
        // 1% of 30,000 photos (300): ten times is 3,000, under the floor.
        assert_eq!(face_scan_size(300, 30_000), 5_000);
        // 2% and 5% of the same library.
        assert_eq!(face_scan_size(600, 30_000), 6_000);
        assert_eq!(face_scan_size(1_500, 30_000), 15_000);
        // 10%: at the ceiling.
        assert_eq!(face_scan_size(3_000, 30_000), 20_000);
        // A small library: at least half of it, never more than all of it.
        assert_eq!(face_scan_size(10, 1_000), 500);
        assert_eq!(face_scan_size(200, 1_000), 1_000);
        // A very large library at 1%: the ceiling.
        assert_eq!(face_scan_size(3_000, 300_000), 20_000);
    }
}
