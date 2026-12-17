//! A separately bounded preparation checkpoint. All network inputs are fixed
//! public grid IDs; source coordinates stay inside the local inventory query.
use super::{REGIONAL_BASE, RegionalBase, selection};
use crate::{
    maps::{self, regional as adapter},
    model::Progress,
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub const POLICY: &str = "regional-preparation-2";
/// Plans saved by the previous build stay resumable: version 2 only raised
/// the region, time and size limits, so an older plan is within them.
const LEGACY_POLICY: &str = "regional-preparation-1";

fn known_policy(policy: &str) -> bool {
    policy == POLICY || policy == LEGACY_POLICY
}
pub const STATE: &str = "regional_asset_preparation_v1";
pub const MAP_ONLY_STATE: &str = "regional_map_preparation_v1";
const MAP_ONLY_BASE: &str = "regional_map_base_v1";

struct RunContext {
    state: &'static str,
    origin: &'static str,
    base: RegionalBase,
}
const MAX_NETWORK: u64 = 512 * 1024 * 1024;
const MAX_INSTALLED: u64 = 2 * 1024 * 1024 * 1024;
const MAX_WALL_MS: u64 = 1_200_000;
const MAX_REGIONS: usize = 24;
const MAX_CACHED_REGIONS: usize = 72;
const DISK_RESERVE: u64 = 1024 * 1024 * 1024;
const MAX_STATE_BYTES: usize = 6 * 1024 * 1024;
const MAX_RECEIPT_BYTES: usize = 32 * 1024;
const VERIFY_MS: u64 = 30_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    network_bytes: u64,
    wall_ms: u64,
    installed_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    spec: adapter::RegionSpec,
    sources: usize,
    status: String,
    reason: Option<String>,
    generation: Option<selection::Generation>,
    receipt: Option<adapter::PreparationReceipt>,
    attempt: Option<Attempt>,
    #[serde(default)]
    installed_bytes: u64,
    #[serde(default)]
    last_elapsed_ms: u64,
    /// Completed from an already installed, hash-verified pack rather than a
    /// fresh download. Progress reports only these as reused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reused: bool,
    // A shared receipt can free a download slot for the next busiest area.
    // If it fails verification, this task must never contact the provider.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cache_only: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    policy: String,
    inventory: String,
    base: selection::Selection,
    tasks: Vec<Task>,
    located_sources: usize,
    existing_sources: usize,
    unsupported_sources: usize,
    deferred_sources: usize,
    deferred_regions: usize,
    charged_network_bytes: u64,
    charged_wall_ms: u64,
    installed_bytes: u64,
    #[serde(default)]
    base_installed_bytes: u64,
    #[serde(default)]
    observed_wall_ms: u64,
    #[serde(default)]
    active_check_ms: Option<u64>,
    #[serde(default)]
    selection_error: Option<String>,
    selection: Option<selection::Selection>,
}

fn identity<T: Serialize>(value: &T) -> Result<String> {
    crate::prediction::fingerprint(value)
}

fn decode_plan(body: &str) -> Result<Plan> {
    ensure!(
        body.len() <= MAX_STATE_BYTES,
        "Regional preparation state exceeds metadata limit"
    );
    let plan: Plan = serde_json::from_str(body)?;
    ensure!(
        known_policy(&plan.policy)
            && plan.tasks.iter().filter(|t| !t.cache_only).count() <= MAX_REGIONS
            && plan.tasks.iter().filter(|t| t.cache_only).count() <= MAX_CACHED_REGIONS,
        "Unsupported regional preparation policy or task count"
    );
    let mut ids = std::collections::BTreeSet::new();
    for task in &plan.tasks {
        ensure!(
            ids.insert(&task.spec.id)
                && serde_json::to_vec(&task.spec)?.len() <= 8 * 1024
                && task.reason.as_ref().is_none_or(|r| r.len() <= 16 * 1024)
                && matches!(
                    task.status.as_str(),
                    "pending" | "running" | "complete" | "unavailable" | "deferred"
                ),
            "Invalid regional task metadata"
        );
        if let Some(receipt) = &task.receipt {
            validate_receipt(receipt)?;
        }
        ensure!(
            task.installed_bytes <= MAX_INSTALLED
                && task
                    .attempt
                    .as_ref()
                    .is_none_or(|a| a.installed_bytes <= MAX_INSTALLED
                        && a.wall_ms <= MAX_WALL_MS
                        && a.network_bytes <= MAX_NETWORK),
            "Invalid regional reservation limits"
        );
    }
    ensure!(
        plan.active_check_ms
            .is_none_or(|n| n <= plan.charged_wall_ms)
            && plan
                .tasks
                .iter()
                .filter_map(|t| t.attempt.as_ref())
                .map(|a| a.installed_bytes)
                .sum::<u64>()
                <= plan.installed_bytes,
        "Regional reservation accounting is inconsistent"
    );
    ensure!(
        plan.base_installed_bytes
            .saturating_add(plan.tasks.iter().map(|t| t.installed_bytes).sum::<u64>())
            <= plan.installed_bytes,
        "Regional installed-byte accounting is inconsistent"
    );
    Ok(plan)
}

fn validate_receipt(receipt: &adapter::PreparationReceipt) -> Result<()> {
    ensure!(
        serde_json::to_vec(receipt)?.len() <= MAX_RECEIPT_BYTES
            && receipt.schema_version.len() <= 80
            && !receipt.schema_version.is_empty()
            && receipt.region_id.len() <= 160
            && receipt.warnings.len() <= 64
            && receipt.warnings.iter().all(|w| w.len() <= 2048)
            && receipt.feature_counts.len() <= 32
            && receipt.tile_count <= adapter::Limits::default().tiles
            && receipt.transferred_bytes <= MAX_NETWORK,
        "Regional receipt exceeds metadata or work limits"
    );
    Ok(())
}

fn elapsed_ms(started: Instant) -> u64 {
    // Preserve observed overruns; the next dispatch uses saturating remaining
    // allowance rather than hiding time beyond the reservation.
    u64::try_from(started.elapsed().as_millis())
        .unwrap_or(u64::MAX)
        .max(1)
}

fn reserve_check(plan: &mut Plan, maximum: u64) -> Result<u64> {
    ensure!(
        plan.active_check_ms.is_none(),
        "Regional check already reserved"
    );
    let reserved = maximum.min(MAX_WALL_MS.saturating_sub(plan.charged_wall_ms));
    ensure!(reserved > 0, "Regional wall allowance exhausted");
    plan.charged_wall_ms += reserved;
    plan.active_check_ms = Some(reserved);
    Ok(reserved)
}

fn settle_check(plan: &mut Plan, reserved: u64, elapsed: u64) -> Result<()> {
    ensure!(
        plan.active_check_ms == Some(reserved),
        "Regional check reservation changed"
    );
    plan.charged_wall_ms = plan
        .charged_wall_ms
        .checked_sub(reserved)
        .context("Invalid regional wall reservation")?
        .saturating_add(elapsed);
    plan.observed_wall_ms = plan.observed_wall_ms.saturating_add(elapsed);
    plan.active_check_ms = None;
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Planning {
    policy: String,
    inventory: String,
    base_id: String,
    charged_wall_ms: u64,
    observed_wall_ms: u64,
    active_ms: Option<u64>,
    terminal: bool,
    reason: Option<String>,
}

fn planning_key(state: &str) -> String {
    format!("{state}_planning")
}

fn read_planning(body: &str) -> Result<Planning> {
    ensure!(
        body.len() <= 16 * 1024,
        "Regional planning receipt exceeds metadata limit"
    );
    let saved: Planning = serde_json::from_str(body)?;
    ensure!(
        known_policy(&saved.policy)
            && saved
                .active_ms
                .is_none_or(|n| n <= VERIFY_MS && n <= saved.charged_wall_ms),
        "Invalid regional planning receipt"
    );
    Ok(saved)
}

fn initialize_plan(store: &Store, context: &RunContext, cancelled: &AtomicBool) -> Result<Plan> {
    initialize_plan_with(store, context, cancelled, create_plan_bounded)
}

fn initialize_plan_with(
    store: &Store,
    context: &RunContext,
    cancelled: &AtomicBool,
    create: impl FnOnce(&Store, &RegionalBase, Instant, &AtomicBool) -> Result<Plan>,
) -> Result<Plan> {
    let inventory = store
        .get("inventory")?
        .context("Import archives before regional preparation")?;
    let key = planning_key(context.state);
    let previous = store.get(&key)?;
    let mut receipt = previous
        .as_deref()
        .map(read_planning)
        .transpose()?
        .unwrap_or(Planning {
            policy: POLICY.into(),
            inventory: inventory.clone(),
            base_id: context.base.maps.id.clone(),
            charged_wall_ms: 0,
            observed_wall_ms: 0,
            active_ms: None,
            terminal: false,
            reason: None,
        });
    ensure!(
        receipt.inventory == inventory && receipt.base_id == context.base.maps.id,
        "Regional planning inputs changed"
    );
    ensure!(
        !receipt.terminal,
        "Regional planning unavailable: {}",
        receipt
            .reason
            .as_deref()
            .unwrap_or("saved terminal outcome")
    );
    // A previous active reservation is already charged. Never refund an
    // interrupted local scan before its successor reservation is persisted.
    let reserved = VERIFY_MS.min(MAX_WALL_MS.saturating_sub(receipt.charged_wall_ms));
    ensure!(reserved > 0, "Regional planning allowance exhausted");
    receipt.charged_wall_ms += reserved;
    receipt.active_ms = Some(reserved);
    receipt.reason = None;
    let before = serde_json::to_string(&receipt)?;
    store.write(|tx| {
        ensure!(
            store.get(&key)? == previous
                && store.get(context.state)?.is_none()
                && store.get("inventory")?.as_deref() == Some(&inventory),
            "Regional planning changed concurrently"
        );
        tx.set(&key, &before)
    })?;
    let started = Instant::now();
    let result = create(
        store,
        &context.base,
        started + Duration::from_millis(reserved),
        cancelled,
    );
    let elapsed = elapsed_ms(started);
    receipt.charged_wall_ms = (receipt.charged_wall_ms - reserved).saturating_add(elapsed);
    receipt.observed_wall_ms = receipt.observed_wall_ms.saturating_add(elapsed);
    receipt.active_ms = None;
    if let Err(error) = &result {
        receipt.reason = Some(format!("{error:#}").chars().take(2048).collect());
        receipt.terminal = !cancelled.load(Ordering::Relaxed);
    }
    store.write(|tx| {
        ensure!(
            store.get(&key)?.as_deref() == Some(&before)
                && store.get(context.state)?.is_none()
                && store.get("inventory")?.as_deref() == Some(&inventory),
            "Regional planning changed before settlement"
        );
        tx.set(&key, &serde_json::to_string(&receipt)?)
    })?;
    let mut plan = result?;
    plan.charged_wall_ms = receipt.charged_wall_ms;
    plan.observed_wall_ms = receipt.observed_wall_ms;
    Ok(plan)
}

fn planning_status(store: &Store, state: &str) -> Result<Option<Value>> {
    store.get(&planning_key(state))?.map(|body| {
        let p=read_planning(&body)?;
        let exhausted=p.charged_wall_ms>=MAX_WALL_MS;
        Ok(json!({"state":if p.terminal || exhausted {"complete_with_gaps"} else {"pending"},
            "policy":POLICY,"ready":false,"planning_complete":false,
            "charged_ms":p.charged_wall_ms,"observed_ms":p.observed_wall_ms,
            "wall_overshoot_ms":p.charged_wall_ms.saturating_sub(MAX_WALL_MS),"wall_limit_ms":MAX_WALL_MS,
            "reason":p.reason.or_else(||exhausted.then(||"Local regional planning allowance exhausted".into()))}))
    }).transpose()
}

fn regional_progress(plan: &Plan) -> Progress {
    Progress {
        stage: format!(
            "Preparing local maps (up to {} MiB download, {} MiB installed)",
            MAX_NETWORK / 1024 / 1024,
            MAX_INSTALLED / 1024 / 1024
        ),
        completed: plan
            .tasks
            .iter()
            .filter(|t| matches!(t.status.as_str(), "complete" | "unavailable" | "deferred"))
            .count(),
        total: plan.tasks.len(),
        reused: plan
            .tasks
            .iter()
            .filter(|t| t.status == "complete" && t.reused)
            .count(),
        failed: plan
            .tasks
            .iter()
            .filter(|t| t.status == "unavailable")
            .count(),
        elapsed_seconds: plan.observed_wall_ms as f64 / 1000.,
    }
}

fn adopt_cached(plan: &mut Plan, i: usize, reused: Cached, size: u64) -> Result<bool> {
    let already_selected = plan
        .base
        .receipt
        .generations
        .iter()
        .chain(
            plan.tasks
                .iter()
                .enumerate()
                .filter(|(n, t)| *n != i && t.status == "complete")
                .filter_map(|(_, t)| t.generation.as_ref()),
        )
        .any(|g| g == &reused.generation);
    let size = if already_selected { 0 } else { size };
    let reserved = plan.tasks[i]
        .attempt
        .as_ref()
        .map_or(0, |a| a.installed_bytes);
    let total = plan
        .installed_bytes
        .checked_sub(reserved)
        .context("Invalid interrupted regional storage reservation")?
        .checked_add(size)
        .context("Regional installed size overflow")?;
    if total > MAX_INSTALLED {
        return Ok(false);
    }
    plan.installed_bytes = total;
    let task = &mut plan.tasks[i];
    // Only the storage reservation for this exact verified region is
    // reconciled. Interrupted network/time reservations remain charged.
    task.attempt = None;
    task.installed_bytes = size;
    task.status = "complete".into();
    task.reason = None;
    task.generation = Some(reused.generation);
    task.receipt = Some(reused.receipt);
    task.reused = true;
    Ok(true)
}

fn grid(point: maps::Coordinate) -> Option<(u16, u16)> {
    if point.validate().is_err() || point.latitude_deg.abs() > maps::MERCATOR_LIMIT {
        return None;
    }
    let n = f64::from(adapter::GRID_SIZE);
    let x = ((point.longitude_deg + 180.) / 360. * n)
        .floor()
        .clamp(0., n - 1.);
    let y = ((1. - point.latitude_deg.to_radians().tan().asinh() / std::f64::consts::PI) / 2. * n)
        .floor()
        .clamp(0., n - 1.);
    Some((x as u16, y as u16))
}

#[cfg(test)]
fn create_plan(store: &Store, base: &RegionalBase) -> Result<Plan> {
    create_plan_bounded(
        store,
        base,
        Instant::now() + Duration::from_millis(MAX_WALL_MS),
        &AtomicBool::new(false),
    )
}

fn create_plan_bounded(
    store: &Store,
    base: &RegionalBase,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<Plan> {
    selection::verify_bounded(&base.maps, deadline, cancelled)?;
    let inventory = store
        .get("inventory")?
        .context("Import archives before regional preparation")?;
    let packs = maps::prepared_catalog(&base.maps.directory)?;
    // A receipt can outlive a removed pack. Resolve generations in the
    // current shared catalog, never using paths supplied by a receipt.
    let installed = maps::prepared_catalog(&base.root.join("MapPacks"))?;
    let mut counts = BTreeMap::<(u16, u16), (usize, Option<maps::GeoBounds>)>::new();
    let (mut located, mut existing, mut unsupported) = (0usize, 0usize, 0usize);
    // SQLite returns only the small local selection inputs, never each asset's
    // large metadata tree or a coordinate in a network-facing request body.
    let snapshot = store.snapshot()?;
    let mut statement = snapshot.prepare("SELECT json_extract(a.value,'$.gps[0]'),json_extract(a.value,'$.gps[1]'),json_extract(a.value,'$.gps_conflict'),json_extract(a.value,'$.origin') FROM snapshots s,json_each(s.body,'$.assets') a WHERE s.id=?")?;
    let mut rows = statement.query([&inventory])?;
    let mut scanned = 0usize;
    while let Some(row) = rows.next()? {
        ensure!(
            !cancelled.load(Ordering::Relaxed) && Instant::now() < deadline,
            "Regional planning cancelled or timed out"
        );
        scanned += 1;
        ensure!(
            scanned <= 1_000_000,
            "Regional inventory exceeds one million sources"
        );
        let (Some(latitude_deg), Some(longitude_deg)) =
            (row.get::<_, Option<f64>>(0)?, row.get::<_, Option<f64>>(1)?)
        else {
            continue;
        };
        if row.get::<_, Option<bool>>(2)?.unwrap_or(false)
            || row.get::<_, Option<String>>(3)?.as_deref() == Some("possible_screenshot")
        {
            continue;
        }
        let point = maps::Coordinate {
            latitude_deg,
            longitude_deg,
        };
        located += 1;
        let Some(cell) = grid(point) else {
            unsupported += 1;
            continue;
        };
        let viewport = maps::Viewport::fit(&maps::SpatialExtent {
            coordinate: Some(point),
            ..Default::default()
        })?;
        if viewport.as_ref().is_some_and(|v| {
            packs.iter().any(|p| {
                v.bounds
                    .corners()
                    .iter()
                    .all(|c| p.manifest.coverage.contains(*c))
            })
        }) {
            existing += 1;
            continue;
        }
        // A padded neighbouring pack may cover every view in this cell.
        // Keep only aggregate bounds in memory. Never send these to a provider.
        let (count, extent) = counts.entry(cell).or_default();
        *count += 1;
        let bounds = viewport.map(|v| v.bounds).filter(|b| b.west <= b.east);
        *extent = match (*count, *extent, bounds) {
            (1, _, bounds) => bounds,
            (_, Some(a), Some(b)) => Some(maps::GeoBounds {
                west: a.west.min(b.west),
                east: a.east.max(b.east),
                south: a.south.min(b.south),
                north: a.north.max(b.north),
            }),
            _ => None,
        };
    }
    let mut ranked: Vec<_> = counts.into_iter().collect();
    ranked.sort_by(|(a, (an, _)), (b, (bn, _))| bn.cmp(an).then(a.cmp(b)));
    let (mut downloads, mut local) = (0, 0);
    let (mut deferred_sources, mut deferred_regions) = (0, 0);
    let mut tasks: Vec<Task> = Vec::new();
    for (rank, ((x, y), (sources, bounds))) in ranked.into_iter().enumerate() {
        if rank >= MAX_REGIONS + MAX_CACHED_REGIONS {
            deferred_sources += sources;
            deferred_regions += 1;
            continue;
        }
        if let Some(bounds) = bounds
            && let Some(covering) = tasks.iter_mut().find(|t| {
                bounds
                    .corners()
                    .into_iter()
                    .all(|point| t.spec.coverage.contains(point))
            })
        {
            covering.sources += sources;
            continue;
        }
        let spec = adapter::grid_region(x, y)?;
        ensure!(
            !cancelled.load(Ordering::Relaxed) && Instant::now() < deadline,
            "Regional planning cancelled or timed out"
        );
        let key = identity(&spec)?;
        let cache_only = local < MAX_CACHED_REGIONS
            && current_receipt(&receipt_path(&base.root, &key), &key, &spec).is_ok_and(|saved| {
                installed.iter().any(|pack| {
                    pack.manifest_hash == saved.generation.manifest_sha256
                        && pack.manifest_hash == saved.receipt.pack_manifest_sha256
                        && pack.index_sha256 == saved.generation.index_sha256
                        && pack.directory.join("index.sqlite3").is_file()
                })
            });
        if cache_only {
            local += 1;
        } else if downloads < MAX_REGIONS {
            downloads += 1;
        } else {
            deferred_sources += sources;
            deferred_regions += 1;
            continue;
        }
        tasks.push(Task {
            spec,
            cache_only,
            sources,
            status: "pending".into(),
            reason: None,
            generation: None,
            receipt: None,
            attempt: None,
            installed_bytes: 0,
            last_elapsed_ms: 0,
            reused: false,
        });
    }
    Ok(Plan {
        policy: POLICY.into(),
        inventory,
        base: base.maps.clone(),
        tasks,
        located_sources: located,
        existing_sources: existing,
        unsupported_sources: unsupported,
        deferred_sources,
        deferred_regions,
        charged_network_bytes: 0,
        charged_wall_ms: 0,
        installed_bytes: packs.iter().map(installed_size).sum::<Result<u64>>()?,
        base_installed_bytes: packs.iter().map(installed_size).sum::<Result<u64>>()?,
        observed_wall_ms: 0,
        active_check_ms: None,
        selection_error: None,
        selection: None,
    })
}

#[cfg(test)]
fn save(store: &Store, previous: Option<&str>, plan: &Plan) -> Result<String> {
    save_at(store, STATE, previous, plan)
}

fn save_at(store: &Store, state: &str, previous: Option<&str>, plan: &Plan) -> Result<String> {
    let body = serde_json::to_string(plan)?;
    ensure!(
        body.len() <= MAX_STATE_BYTES,
        "Regional preparation state exceeds metadata limit"
    );
    store.write(|tx| {
        ensure!(
            store.get(state)?.as_deref() == previous,
            "Regional preparation changed concurrently"
        );
        ensure!(
            store.get("inventory")?.as_deref() == Some(&plan.inventory),
            "Inventory changed during regional preparation"
        );
        tx.set(state, &body)
    })?;
    Ok(body)
}

fn outcome(plan: &Plan, cancelled: bool) -> Value {
    let completed = plan.tasks.iter().filter(|t| t.status == "complete").count();
    let unavailable = plan
        .tasks
        .iter()
        .filter(|t| t.status == "unavailable")
        .count();
    let deferred =
        plan.deferred_regions + plan.tasks.iter().filter(|t| t.status == "deferred").count();
    let uncovered = plan.unsupported_sources
        + plan.deferred_sources
        + plan
            .tasks
            .iter()
            .filter(|t| t.status != "complete")
            .map(|t| t.sources)
            .sum::<usize>();
    let actual_installed =
        plan.base_installed_bytes + plan.tasks.iter().map(|t| t.installed_bytes).sum::<u64>();
    let selected_bytes = plan.selection.as_ref().map(|selected| {
        plan.base_installed_bytes
            + plan
                .tasks
                .iter()
                .filter(|t| {
                    t.generation
                        .as_ref()
                        .is_some_and(|g| selected.receipt.generations.contains(g))
                })
                .map(|t| t.installed_bytes)
                .sum::<u64>()
    });
    json!({"state":if cancelled {"interrupted"} else if plan.selection.is_none() {"pending"} else if uncovered>0 || plan.installed_bytes > MAX_INSTALLED || plan.selection_error.is_some() {"complete_with_gaps"} else {"complete"},"cancelled":cancelled,"policy":POLICY,"ready":plan.selection.is_some() && plan.selection_error.is_none(),"reason":plan.selection_error,"regions":plan.tasks.len(),"completed_regions":completed,"reused_regions":plan.tasks.iter().filter(|t|t.status == "complete" && t.reused).count(),"unavailable_regions":unavailable,"deferred_regions":deferred,"located_sources":plan.located_sources,"existing_coverage_sources":plan.existing_sources,"uncovered_sources":uncovered,"charged_transfer_bytes":plan.charged_network_bytes,"transfer_limit_bytes":MAX_NETWORK,"charged_installed_bytes":plan.installed_bytes,"actual_installed_bytes":actual_installed,"selected_installed_bytes":selected_bytes,"frozen_base_over_limit":plan.base_installed_bytes>MAX_INSTALLED,"outstanding_installed_reservation_bytes":plan.installed_bytes.saturating_sub(actual_installed),"installed_limit_bytes":MAX_INSTALLED,"charged_ms":plan.charged_wall_ms,"observed_ms":plan.observed_wall_ms,"wall_overshoot_ms":plan.charged_wall_ms.saturating_sub(MAX_WALL_MS),"wall_limit_ms":MAX_WALL_MS,"selection_id":plan.selection.as_ref().map(|s|&s.id),"gaps":plan.tasks.iter().filter_map(|t|t.reason.as_ref().map(|reason|json!({"region_id":t.spec.id,"reason":reason}))).collect::<Vec<_>>()})
}

pub fn status(store: &Store) -> Result<Option<Value>> {
    status_at(store, STATE)
}

fn status_at(store: &Store, state: &str) -> Result<Option<Value>> {
    let saved = store.get(state)?;
    if saved.is_none() {
        return planning_status(store, state);
    }
    saved
        .map(|body| {
            let p = decode_plan(&body)?;
            ensure!(
                known_policy(&p.policy),
                "Unsupported regional preparation policy"
            );
            Ok(outcome(&p, false))
        })
        .transpose()
}

fn available_space(path: &Path) -> Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        ensure!(
            unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } == 0,
            "Unable to inspect preparation disk space"
        );
        let info = unsafe { info.assume_init() };
        Ok(
            u64::try_from(u128::from(info.f_bavail) * u128::from(info.f_frsize))
                .unwrap_or(u64::MAX),
        )
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        anyhow::bail!("Regional preparation disk accounting is unavailable on this platform")
    }
}

fn installed_size(pack: &maps::InstalledPack) -> Result<u64> {
    Ok(pack.manifest.files.iter().map(|f| f.bytes).sum::<u64>()
        + fs::metadata(pack.directory.join("index.sqlite3"))?.len()
        + fs::metadata(pack.directory.join("manifest.json"))?.len()
        + fs::metadata(pack.directory.join("installed.json"))?.len())
}

fn preparation_lock(path: &Path) -> Result<fs::File> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        ensure!(
            metadata.file_type().is_file(),
            "Regional preparation lock must be an ordinary file"
        );
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    ensure!(
        file.metadata()?.is_file(),
        "Regional preparation lock must be an ordinary file"
    );
    file.try_lock()
        .context("Another regional preparation is in progress")?;
    Ok(file)
}

/// What a prepared pack's bytes depend on besides its region spec: the
/// producer and the converter revision. Bump `CONVERTER` whenever decoding
/// changes a pack's content (for example which features are kept). Budget and
/// limit changes (`POLICY`) never invalidate an installed pack.
const CONVERTER: &str = "vector-named-buildings-1";
/// Receipts written before content markers existed. That build already used
/// the current converter, so its packs are content-identical.
const UNMARKED_CURRENT_POLICY: &str = "regional-preparation-2";

fn content_version() -> String {
    format!("{};{CONVERTER}", adapter::PRODUCER)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cached {
    policy: String,
    spec_hash: String,
    receipt: adapter::PreparationReceipt,
    generation: selection::Generation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content: Option<String>,
}

impl Cached {
    fn current_content(&self) -> bool {
        match &self.content {
            Some(content) => *content == content_version(),
            None => self.policy == UNMARKED_CURRENT_POLICY,
        }
    }
}

fn receipt_path(root: &Path, key: &str) -> std::path::PathBuf {
    root.join("RegionalMaps/receipts")
        .join(format!("{key}.json"))
}

/// Only current receipts qualify for local-only planning. A stale converter
/// or a malformed receipt leaves the region eligible for normal preparation.
fn current_receipt(path: &Path, key: &str, spec: &adapter::RegionSpec) -> Result<Cached> {
    ensure!(
        fs::symlink_metadata(path)?.file_type().is_file(),
        "Invalid regional receipt file"
    );
    let saved: Cached = super::read_json(path)?;
    validate_receipt(&saved.receipt)?;
    ensure!(
        known_policy(&saved.policy)
            && saved.current_content()
            && saved.spec_hash == key
            && saved.receipt.region_id == spec.id,
        "Regional cache receipt pin mismatch"
    );
    Ok(saved)
}

/// The shared receipt cache lives beside the shared `MapPacks`, so every run
/// (and every workspace) reuses a region prepared once. A receipt is valid
/// only while its content version matches and the installed pack still
/// hashes to the recorded generation.
fn cached(
    root: &Path,
    spec: &adapter::RegionSpec,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<Option<(Cached, u64)>> {
    let key = identity(spec)?;
    let path = receipt_path(root, &key);
    if !path.try_exists()? {
        return installed_without_receipt(root, spec, &key, deadline, cancelled);
    }
    let saved = current_receipt(&path, &key, spec)?;
    let pack = maps::prepared_catalog(&root.join("MapPacks"))?
        .into_iter()
        .find(|p| p.manifest_hash == saved.generation.manifest_sha256)
        .context("Previously prepared region is unavailable")?;
    let _lease = pack.lease()?;
    let verified = maps::verify_pack_bounded(&pack, deadline, cancelled)?;
    ensure!(
        verified.index_sha256 == saved.generation.index_sha256
            && verified.manifest_hash == saved.receipt.pack_manifest_sha256,
        "Regional cache generation changed"
    );
    let size = installed_size(&verified)?;
    Ok(Some((saved, size)))
}

/// A pack installed by an earlier run whose receipt was lost (for example a
/// removed `RegionalMaps` folder). It is adopted only when exactly one
/// installed pack was produced by this producer for exactly this public
/// region and source release, its bytes verify, and its bundled source
/// provenance names the same region, zoom, coverage and upstream pin. With
/// several candidates (older generations) nothing is guessed: the region is
/// prepared again and its receipt then pins the result.
fn installed_without_receipt(
    root: &Path,
    spec: &adapter::RegionSpec,
    key: &str,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<Option<(Cached, u64)>> {
    let packs = root.join("MapPacks");
    if !packs.is_dir() {
        return Ok(None);
    }
    let coverage = maps::stable_json(spec.coverage)?;
    let mut candidates = vec![];
    for pack in maps::prepared_catalog(&packs)? {
        let m = &pack.manifest;
        if m.pack_id == spec.id
            && m.producer == adapter::PRODUCER
            && m.revision == spec.revision
            && maps::stable_json(m.coverage)? == coverage
            && matches!(m.sources.as_slice(), [s] if s.release == spec.source.dataset_version)
        {
            candidates.push(pack);
        }
    }
    let [pack] = candidates.as_slice() else {
        return Ok(None);
    };
    let _lease = pack.lease()?;
    let verified = maps::verify_pack_bounded(pack, deadline, cancelled)?;
    let source = verified.manifest.sources[0].clone();
    let provenance_path = verified.directory.join("source-provenance.json");
    ensure!(
        fs::metadata(&provenance_path)?.len() <= 1024 * 1024,
        "Installed regional provenance exceeds limit"
    );
    ensure!(
        maps::sha256_file(&provenance_path)? == source.sha256,
        "Installed regional provenance changed"
    );
    let provenance: Value = serde_json::from_slice(&fs::read(&provenance_path)?)?;
    let tiles = provenance["tiles"].as_array().map_or(0, Vec::len);
    let provenance_coverage =
        serde_json::from_value::<maps::GeoBounds>(provenance["coverage"].clone())
            .ok()
            .map(maps::stable_json)
            .transpose()?;
    ensure!(
        provenance["region_id"] == json!(spec.id)
            && provenance["zoom"] == json!(spec.zoom)
            && provenance["source"] == serde_json::to_value(&spec.source)?
            && provenance_coverage == Some(coverage),
        "Installed regional provenance belongs to different inputs"
    );
    let saved = Cached {
        policy: POLICY.into(),
        spec_hash: key.into(),
        receipt: adapter::PreparationReceipt {
            schema_version: "atlas-regional-preparation-v1".into(),
            region_id: spec.id.clone(),
            pack_directory: verified.directory.clone(),
            pack_manifest_sha256: verified.manifest_hash.clone(),
            source_receipt_sha256: source.sha256,
            tile_count: tiles,
            feature_counts: BTreeMap::new(),
            transferred_bytes: 0,
            reused_bytes: 0,
            elapsed_ms: 0,
            warnings: vec![
                "Adopted an installed pack whose preparation receipt was missing; its bytes and source provenance were verified.".into(),
            ],
        },
        generation: selection::Generation {
            manifest_sha256: verified.manifest_hash.clone(),
            index_sha256: verified.index_sha256.clone(),
        },
        content: Some(content_version()),
    };
    validate_receipt(&saved.receipt)?;
    let directory = root.join("RegionalMaps/receipts");
    fs::create_dir_all(&directory)?;
    crate::store::atomic_write(&receipt_path(root, key), &serde_json::to_vec(&saved)?)?;
    let size = installed_size(&verified)?;
    Ok(Some((saved, size)))
}

/// Removes superseded generations of regional packs from the shared
/// `MapPacks` folder. A pack is removed only when all of these hold:
/// - this regional producer made it (imported or bundled packs are never touched);
/// - no default seed, preparation receipt or frozen `MapSelections` entry names it;
/// - another installed pack for the same region *is* referenced (so coverage
///   never shrinks: only an older duplicate goes);
/// - nothing holds a lease on it (`remove_pack` refuses packs in use).
///
/// Any unreadable receipt, seed list or selection folder stops the cleanup,
/// because then a reference could be missed. Frozen selections hold their own
/// copies, so removing a pack never changes a saved run's maps. Callers hold
/// the regional preparation lock, so no install is between pack and receipt.
fn prune_superseded_packs(root: &Path) -> Result<Vec<String>> {
    let packs_root = root.join("MapPacks");
    if !packs_root.is_dir() {
        return Ok(vec![]);
    }
    let mut referenced: std::collections::BTreeSet<String> =
        super::default_maps(root)?.into_iter().collect();
    let receipts = root.join("RegionalMaps/receipts");
    if receipts.is_dir() {
        for entry in fs::read_dir(&receipts)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json") {
                let saved: Cached = super::read_json(&path)
                    .with_context(|| format!("Unreadable regional receipt {}", path.display()))?;
                referenced.insert(saved.generation.manifest_sha256);
                referenced.insert(saved.receipt.pack_manifest_sha256);
            }
        }
    }
    let selections = root.join("MapSelections");
    if selections.is_dir() {
        for selection in fs::read_dir(&selections)? {
            let selection = selection?;
            if !selection.file_type()?.is_dir() {
                continue;
            }
            for member in fs::read_dir(selection.path())? {
                let name = member?.file_name();
                if let Some((_, hash)) = name.to_string_lossy().split_once('-') {
                    referenced.insert(hash.to_owned());
                }
            }
        }
    }
    let catalog = maps::prepared_catalog(&packs_root)?;
    let kept_regions: std::collections::BTreeSet<&str> = catalog
        .iter()
        .filter(|p| referenced.contains(&p.manifest_hash))
        .map(|p| p.manifest.pack_id.as_str())
        .collect();
    let mut removed = vec![];
    for pack in &catalog {
        if pack.manifest.producer == adapter::PRODUCER
            && !referenced.contains(&pack.manifest_hash)
            && kept_regions.contains(pack.manifest.pack_id.as_str())
            && maps::remove_pack(&packs_root, &pack.manifest_hash).is_ok()
        {
            removed.push(pack.manifest_hash.clone());
        }
    }
    Ok(removed)
}

fn prepare_one(
    root: &Path,
    task: &Task,
    limits: &adapter::Limits,
    installed_limit: u64,
    cancelled: &AtomicBool,
    committed_bytes: &mut u64,
) -> Result<(Cached, u64)> {
    let key = identity(&task.spec)?;
    let directory = root.join("RegionalMaps");
    fs::create_dir_all(directory.join("outputs"))?;
    fs::create_dir_all(directory.join("receipts"))?;
    let output = directory.join("outputs").join(&key);
    let resources = adapter::resources(
        &std::env::current_exe()?
            .parent()
            .context("Missing engine directory")?
            .join("MapResources"),
    )?;
    let deadline = Instant::now() + Duration::from_secs(limits.wall_seconds);
    let receipt = adapter::prepare_region(
        &task.spec,
        &resources,
        &directory.join("ranges"),
        &output,
        limits,
        cancelled,
    )?;
    validate_receipt(&receipt)?;
    ensure!(
        receipt.region_id == task.spec.id && receipt.transferred_bytes <= limits.network_bytes,
        "Regional preparation receipt mismatch"
    );
    let pack = maps::install_pack_limited(
        &receipt.pack_directory,
        &root.join("MapPacks"),
        installed_limit,
        deadline,
        cancelled,
    )?;
    *committed_bytes = installed_limit;
    ensure!(
        pack.manifest_hash == receipt.pack_manifest_sha256,
        "Prepared regional manifest changed during installation"
    );
    let size = installed_size(&pack)?;
    *committed_bytes = size;
    let saved = Cached {
        policy: POLICY.into(),
        spec_hash: key.clone(),
        receipt,
        generation: selection::Generation {
            manifest_sha256: pack.manifest_hash,
            index_sha256: pack.index_sha256,
        },
        content: Some(content_version()),
    };
    crate::store::atomic_write(
        &directory.join("receipts").join(format!("{key}.json")),
        &serde_json::to_vec(&saved)?,
    )?;
    // Only this coordinator's disposable converted staging is removed. The
    // installed generation and verified range cache remain reusable.
    if output.is_dir() {
        fs::remove_dir_all(output)?;
    }
    Ok((saved, size))
}

fn run(store: &Store, cancelled: &AtomicBool, progress: impl FnMut(Progress)) -> Result<Value> {
    run_with(store, cancelled, progress, prepare_one)
}

fn run_with(
    store: &Store,
    cancelled: &AtomicBool,
    progress: impl FnMut(Progress),
    prepare: impl FnMut(
        &Path,
        &Task,
        &adapter::Limits,
        u64,
        &AtomicBool,
        &mut u64,
    ) -> Result<(Cached, u64)>,
) -> Result<Value> {
    let base = store
        .get_json::<RegionalBase>(REGIONAL_BASE)?
        .context("Missing frozen regional asset base")?;
    let context = RunContext {
        state: STATE,
        origin: "regional_preparation",
        base,
    };
    run_context(store, &context, cancelled, progress, prepare)
}

fn run_context(
    store: &Store,
    context: &RunContext,
    cancelled: &AtomicBool,
    progress: impl FnMut(Progress),
    prepare: impl FnMut(
        &Path,
        &Task,
        &adapter::Limits,
        u64,
        &AtomicBool,
        &mut u64,
    ) -> Result<(Cached, u64)>,
) -> Result<Value> {
    run_context_with_space(
        store,
        context,
        cancelled,
        progress,
        prepare,
        available_space,
    )
}

// Keep the real filesystem measurement in every production entry point while
// allowing fictional preparation/recovery tests to control this external input.
fn run_context_with_space(
    store: &Store,
    context: &RunContext,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(Progress),
    mut prepare: impl FnMut(
        &Path,
        &Task,
        &adapter::Limits,
        u64,
        &AtomicBool,
        &mut u64,
    ) -> Result<(Cached, u64)>,
    free_space: impl Fn(&Path) -> Result<u64>,
) -> Result<Value> {
    let base = &context.base;
    ensure!(
        base.schema_version == "regional-asset-base-1",
        "Unsupported regional asset base"
    );
    let mut saved = store.get(context.state)?;
    let mut plan: Plan = if let Some(body) = &saved {
        decode_plan(body)?
    } else {
        initialize_plan(store, context, cancelled)?
    };
    ensure!(
        plan.policy == POLICY && plan.base == base.maps,
        "Regional preparation differs from frozen selection"
    );
    if let Some(selected) = &plan.selection {
        // Reading a completed immutable selection does not dispatch preparation
        // or alter its ledger. Validation is still bounded and cancellable.
        if let Err(error) = selection::verify_bounded(
            selected,
            Instant::now() + Duration::from_millis(VERIFY_MS),
            cancelled,
        ) {
            let mut payload = outcome(&plan, cancelled.load(Ordering::Relaxed));
            if payload["cancelled"] != true {
                payload["state"] = json!("complete_with_gaps");
            }
            payload["ready"] = json!(false);
            payload["reason"] = json!(
                format!("Prepared map selection is unavailable: {error:#}")
                    .chars()
                    .take(2048)
                    .collect::<String>()
            );
            return Ok(payload);
        }
        return Ok(outcome(&plan, false));
    }
    if saved.is_none() {
        saved = Some(save_at(store, context.state, None, &plan)?);
    }
    let directory = base.root.join("RegionalMaps");
    fs::create_dir_all(&directory)?;
    super::ordinary_directory(&directory)?;
    let _lock = preparation_lock(&directory.join("preparation.lock"))?;
    // Best effort: a cleanup problem never blocks preparation.
    let _ = prune_superseded_packs(&base.root);
    // Reservations were charged before work. A killed process cannot refund
    // unrecorded work or turn a restart into another 600-second allowance.
    plan.active_check_ms = None;
    for task in &mut plan.tasks {
        if task.attempt.is_some() && task.status == "running" {
            task.status = "pending".into();
        }
    }
    saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
    for i in 0..plan.tasks.len() {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(outcome(&plan, true));
        }
        if matches!(
            plan.tasks[i].status.as_str(),
            "complete" | "unavailable" | "deferred"
        ) {
            continue;
        }
        progress(regional_progress(&plan));
        let remaining_wall = MAX_WALL_MS.saturating_sub(plan.charged_wall_ms);
        if remaining_wall > 0 {
            let reserved = reserve_check(&mut plan, VERIFY_MS)?;
            saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
            let started = Instant::now();
            let reused = cached(
                &base.root,
                &plan.tasks[i].spec,
                started + Duration::from_millis(reserved),
                cancelled,
            );
            let elapsed = elapsed_ms(started);
            settle_check(&mut plan, reserved, elapsed)?;
            plan.tasks[i].last_elapsed_ms = elapsed;
            if let Ok(Some((reused, size))) = reused {
                if !adopt_cached(&mut plan, i, reused, size)? {
                    plan.tasks[i].status = "deferred".into();
                    plan.tasks[i].reason = Some(
                        "The verified cached region exceeds the remaining installed map allowance."
                            .into(),
                    );
                }
                saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(outcome(&plan, true));
                }
                continue;
            }
            saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
            if cancelled.load(Ordering::Relaxed) {
                return Ok(outcome(&plan, true));
            }
        }
        let remaining_wall = MAX_WALL_MS.saturating_sub(plan.charged_wall_ms);
        if plan.tasks[i].cache_only {
            plan.tasks[i].status = "deferred".into();
            plan.tasks[i].reason =
                Some("The shared region could not be verified within the local allowance.".into());
            saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
            continue;
        }
        let remaining_network = MAX_NETWORK.saturating_sub(plan.charged_network_bytes);
        let remaining_storage = MAX_INSTALLED.saturating_sub(plan.installed_bytes);
        if remaining_wall < 1000 || remaining_network == 0 || remaining_storage < 16 * 1024 * 1024 {
            plan.tasks[i].status = "deferred".into();
            plan.tasks[i].reason=Some("The frozen regional preparation allowance was exhausted; existing local maps remain available.".into());
            saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
            continue;
        }
        if plan.tasks[i].attempt.is_some() {
            // No verified receipt proves what an interrupted install committed.
            // Keep its charged reservation; never overwrite that proof with a
            // fresh attempt or silently grant new storage on restart.
            plan.tasks[i].status = "deferred".into();
            plan.tasks[i].reason = Some("Interrupted regional work has no verified completion receipt; its reserved allowance remains charged.".into());
            saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
            continue;
        }
        let required = DISK_RESERVE + remaining_storage + remaining_network + 1024 * 1024 * 1024;
        if free_space(&base.root)? < required {
            plan.tasks[i].status = "deferred".into();
            plan.tasks[i].reason = Some(
                "Insufficient disk space for bounded regional preparation and its safety reserve."
                    .into(),
            );
            saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
            continue;
        }
        let mut limits = adapter::Limits::default();
        limits.network_bytes = limits.network_bytes.min(remaining_network);
        limits.wall_seconds = limits.wall_seconds.min(remaining_wall / 1000);
        limits.output_bytes = limits.output_bytes.min(remaining_storage / 2);
        let attempt = Attempt {
            network_bytes: limits.network_bytes,
            wall_ms: limits.wall_seconds * 1000,
            installed_bytes: remaining_storage,
        };
        plan.charged_network_bytes += attempt.network_bytes;
        plan.charged_wall_ms += attempt.wall_ms;
        plan.installed_bytes += attempt.installed_bytes;
        plan.tasks[i].attempt = Some(attempt.clone());
        plan.tasks[i].status = "running".into();
        saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
        let started = Instant::now();
        let mut committed_bytes = 0;
        let prepared = prepare(
            &base.root,
            &plan.tasks[i],
            &limits,
            remaining_storage,
            cancelled,
            &mut committed_bytes,
        );
        let elapsed = elapsed_ms(started);
        plan.charged_wall_ms = (plan.charged_wall_ms - attempt.wall_ms).saturating_add(elapsed);
        plan.observed_wall_ms = plan.observed_wall_ms.saturating_add(elapsed);
        plan.tasks[i].last_elapsed_ms = elapsed;
        plan.tasks[i].attempt = None;
        match prepared {
            Ok((receipt, size)) => {
                validate_receipt(&receipt.receipt)?;
                ensure!(
                    receipt.receipt.transferred_bytes <= attempt.network_bytes
                        && receipt.generation.manifest_sha256
                            == receipt.receipt.pack_manifest_sha256,
                    "Regional completion differs from its reservation or generation"
                );
                plan.charged_network_bytes = plan.charged_network_bytes - attempt.network_bytes
                    + receipt.receipt.transferred_bytes;
                ensure!(
                    size <= attempt.installed_bytes,
                    "Regional installation exceeded its reservation"
                );
                plan.installed_bytes = plan.installed_bytes - attempt.installed_bytes + size;
                plan.tasks[i].installed_bytes = size;
                plan.tasks[i].generation = Some(receipt.generation);
                plan.tasks[i].receipt = Some(receipt.receipt);
                plan.tasks[i].status = "complete".into();
                plan.tasks[i].reason = None;
                plan.tasks[i].reused = false;
            }
            Err(e) => {
                ensure!(
                    committed_bytes <= attempt.installed_bytes,
                    "Failed regional install exceeded reserved storage"
                );
                plan.tasks[i].status = if cancelled.load(Ordering::Relaxed) && committed_bytes == 0
                {
                    "pending"
                } else {
                    "unavailable"
                }
                .into();
                plan.tasks[i].reason = Some(format!("{e:#}").chars().take(2048).collect());
                // Release only storage which the installer did not commit.
                // Crashes conservatively retain the whole reservation.
                // Without a receipt, committed bytes cannot be refunded by a
                // fresh attempt; keep that failure terminal even after Stop.
                plan.installed_bytes =
                    plan.installed_bytes - attempt.installed_bytes + committed_bytes;
                plan.tasks[i].installed_bytes = committed_bytes;
                let output = base
                    .root
                    .join("RegionalMaps/outputs")
                    .join(identity(&plan.tasks[i].spec)?);
                if output.is_dir() {
                    fs::remove_dir_all(output)?;
                }
            }
        }
        saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
        if cancelled.load(Ordering::Relaxed) {
            return Ok(outcome(&plan, true));
        }
    }
    if cancelled.load(Ordering::Relaxed) {
        return Ok(outcome(&plan, true));
    }
    progress(regional_progress(&plan));
    // A fully verified base already is a usable frozen selection. Exhaustion
    // must not trigger an unbudgeted final hashing/copy pass or an endless
    // automatic retry; new unadopted regions remain a precise gap.
    if plan.charged_wall_ms >= MAX_WALL_MS {
        for task in &mut plan.tasks {
            if task.status == "complete" {
                task.status = "deferred".into();
                task.reason = Some(
                    "Regional verification allowance exhausted before final selection adoption."
                        .into(),
                );
            }
        }
        return commit_context(
            store,
            context,
            &mut plan,
            saved.as_deref(),
            base.maps.clone(),
            cancelled,
        );
    }
    let reserved = reserve_check(&mut plan, MAX_WALL_MS)?;
    saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
    let started = Instant::now();
    let frozen = (|| -> Result<selection::Selection> {
        selection::verify_bounded(
            &plan.base,
            started + Duration::from_millis(reserved),
            cancelled,
        )?;
        let mut packs = maps::prepared_catalog(&plan.base.directory)?;
        let installed = maps::prepared_catalog(&base.root.join("MapPacks"))?;
        for task in &plan.tasks {
            if let Some(generation) = &task.generation {
                if packs
                    .iter()
                    .any(|p| p.manifest_hash == generation.manifest_sha256)
                {
                    continue;
                }
                let p = installed
                    .iter()
                    .find(|p| {
                        p.manifest_hash == generation.manifest_sha256
                            && p.index_sha256 == generation.index_sha256
                    })
                    .context("Prepared map generation is unavailable before selection freeze")?;
                packs.push(p.clone());
            }
        }
        selection::freeze_bounded(
            &base.root,
            &packs,
            cancelled,
            started + Duration::from_millis(reserved),
        )
    })();
    settle_check(&mut plan, reserved, elapsed_ms(started))?;
    saved = Some(save_at(store, context.state, saved.as_deref(), &plan)?);
    if cancelled.load(Ordering::Relaxed) {
        return Ok(outcome(&plan, true));
    }
    let selected = match frozen {
        Ok(selected) => selected,
        Err(error) => {
            plan.selection_error = Some(
                format!("Regional selection verification unavailable: {error:#}")
                    .chars()
                    .take(2048)
                    .collect(),
            );
            for task in &mut plan.tasks {
                if task.status == "complete" {
                    task.status = "deferred".into();
                    task.reason = Some(
                        format!("Regional selection verification unavailable: {error:#}")
                            .chars()
                            .take(2048)
                            .collect(),
                    );
                }
            }
            plan.base.clone()
        }
    };
    commit_context(
        store,
        context,
        &mut plan,
        saved.as_deref(),
        selected,
        cancelled,
    )
}

fn commit_context(
    store: &Store,
    context: &RunContext,
    plan: &mut Plan,
    previous: Option<&str>,
    selected: selection::Selection,
    cancelled: &AtomicBool,
) -> Result<Value> {
    if cancelled.load(Ordering::Relaxed) {
        return Ok(outcome(plan, true));
    }
    plan.selection = Some(selected.clone());
    let body = serde_json::to_string(&plan)?;
    ensure!(
        body.len() <= MAX_STATE_BYTES,
        "Regional preparation state exceeds metadata limit"
    );
    let committed = store.write(|tx| {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(false);
        }
        ensure!(
            store.get(context.state)?.as_deref() == previous,
            "Regional preparation changed before selection adoption"
        );
        ensure!(
            store.get("inventory")?.as_deref() == Some(&plan.inventory),
            "Inventory changed before regional selection adoption"
        );
        ensure!(
            store.get("dossier_map_packs")?.as_deref()
                == Some(plan.base.directory.to_string_lossy().as_ref()),
            "Frozen map selection changed before regional adoption"
        );
        tx.set("dossier_map_packs", &selected.directory.to_string_lossy())?;
        tx.set(
            selection::RUN_SELECTION,
            &selection::record(&selected, context.origin)?,
        )?;
        tx.set(context.state, &body)?;
        Ok(true)
    })?;
    if !committed {
        plan.selection = None;
    }
    Ok(outcome(plan, !committed))
}

#[cfg(test)]
fn commit_selection(
    store: &Store,
    plan: &mut Plan,
    previous: Option<&str>,
    selected: selection::Selection,
    cancelled: &AtomicBool,
) -> Result<Value> {
    let context = RunContext {
        state: STATE,
        origin: "regional_preparation",
        base: store.get_json(REGIONAL_BASE)?.context("Missing base")?,
    };
    commit_context(store, &context, plan, previous, selected, cancelled)
}

static CANCELLED: AtomicBool = AtomicBool::new(false);
struct Signals {
    #[cfg(unix)]
    previous: [libc::sighandler_t; 2],
}
impl Signals {
    fn install() -> Self {
        CANCELLED.store(false, Ordering::Relaxed);
        #[cfg(unix)]
        {
            extern "C" fn stop(_: libc::c_int) {
                CANCELLED.store(true, Ordering::Relaxed);
            }
            let handler = stop as *const () as libc::sighandler_t;
            Self {
                previous: unsafe {
                    [
                        libc::signal(libc::SIGTERM, handler),
                        libc::signal(libc::SIGINT, handler),
                    ]
                },
            }
        }
        #[cfg(not(unix))]
        {
            Self {}
        }
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGTERM, self.previous[0]);
            libc::signal(libc::SIGINT, self.previous[1]);
        }
    }
}

pub fn prepare_for_run(store: &Store, progress: impl FnMut(Progress)) -> Result<Value> {
    let _signals = Signals::install();
    let result = run(store, &CANCELLED, progress);
    prepared_result(store, STATE, result, &CANCELLED)
}

fn prepared_result(
    store: &Store,
    state: &str,
    result: Result<Value>,
    cancelled: &AtomicBool,
) -> Result<Value> {
    if cancelled.load(Ordering::Relaxed) {
        // Stop can arrive after a successful selection commit. Keep that
        // receipt, but do not let the controller advance to another phase.
        let mut payload = match result {
            Ok(payload) => payload,
            Err(_) => {
                status_at(store, state)?.unwrap_or_else(|| json!({"policy":POLICY,"ready":false}))
            }
        };
        payload["state"] = json!("interrupted");
        payload["cancelled"] = json!(true);
        return Ok(payload);
    }
    if result.is_err()
        && store.get(state)?.is_none()
        && let Some(payload) = planning_status(store, state)?
        && payload["state"] == "complete_with_gaps"
    {
        return Ok(payload);
    }
    result
}

fn map_only_context(store: &Store, packs: &Path, cancelled: &AtomicBool) -> Result<RunContext> {
    if let Some(base) = store.get_json::<RegionalBase>(MAP_ONLY_BASE)? {
        let saved = store
            .get(MAP_ONLY_STATE)?
            .map(|body| decode_plan(&body))
            .transpose()?;
        let locator = store
            .get("dossier_map_packs")?
            .context("Missing current map selection")?;
        ensure!(
            locator == base.maps.directory.to_string_lossy()
                || saved
                    .as_ref()
                    .and_then(|p| p.selection.as_ref())
                    .is_some_and(|s| locator == s.directory.to_string_lossy()),
            "The explicit regional preparation plan is bound to a different map selection; its saved allowance cannot be reset"
        );
        return Ok(RunContext {
            state: MAP_ONLY_STATE,
            origin: "explicit_map_preparation",
            base,
        });
    }
    let locator = store.get("dossier_map_packs")?;
    let previous_selection = store.get(selection::RUN_SELECTION)?;
    let analytical = store.get(super::SELECTION)?;
    ensure!(
        locator
            .as_deref()
            .map_or(analytical.is_none(), |p| Path::new(p) == packs),
        "Current map selection changed before regional preparation"
    );
    let root = analytical
        .as_deref()
        .map(serde_json::from_str::<super::Selection>)
        .transpose()?
        .map(|s| s.root)
        .unwrap_or_else(|| store.root.join("prepared-assets"));
    let selected = if let Some(saved) = selection::saved_for_run(store)? {
        saved
    } else {
        let packs = maps::prepared_catalog(packs)?;
        selection::freeze_bounded(
            &root,
            &packs,
            cancelled,
            Instant::now() + Duration::from_millis(VERIFY_MS),
        )?
    };
    let base = RegionalBase {
        schema_version: "regional-asset-base-1".into(),
        root,
        maps: selected,
    };
    store.write(|tx| {
        ensure!(
            store.get(MAP_ONLY_BASE)?.is_none()
                && store.get(MAP_ONLY_STATE)?.is_none()
                && store.get("dossier_map_packs")? == locator
                && store.get(selection::RUN_SELECTION)? == previous_selection
                && store.get(super::SELECTION)? == analytical,
            "Map-only preparation base changed concurrently"
        );
        ensure!(
            !cancelled.load(Ordering::Relaxed),
            "Map-only preparation cancelled"
        );
        tx.set(MAP_ONLY_BASE, &serde_json::to_string(&base)?)?;
        tx.set("dossier_map_packs", &base.maps.directory.to_string_lossy())?;
        tx.set(
            selection::RUN_SELECTION,
            &selection::record(&base.maps, "explicit_map_preparation")?,
        )
    })?;
    Ok(RunContext {
        state: MAP_ONLY_STATE,
        origin: "explicit_map_preparation",
        base,
    })
}

/// One explicit map-only allowance, reused across retries. This never changes
/// the original analysis/preparation plan or the existing render allowance.
pub fn prepare_for_map_only(
    store: &Store,
    packs: &Path,
    progress: impl FnMut(Progress),
) -> Result<Value> {
    let _signals = Signals::install();
    let result = map_only_context(store, packs, &CANCELLED)
        .and_then(|context| run_context(store, &context, &CANCELLED, progress, prepare_one));
    prepared_result(store, MAP_ONLY_STATE, result, &CANCELLED)
}

#[cfg(test)]
mod tests;

/// Compiled public preparation inputs for packaging verification. No filesystem,
/// workspace, model, source-coordinate or network access is performed here.
pub fn catalog() -> Value {
    json!({
        "schema_version":"regional-preparation-catalog-1", "policy":POLICY,
        "source":adapter::source_pin(),
        "grid":{"id":"protomaps-grid-v1","zoom":adapter::GRID_ZOOM,"size":adapter::GRID_SIZE,"detail_zoom":15,"padding":"ceil(750m / most-polar-edge z15 tile ground width), clamped to 2..8 tiles; clipped at world boundaries","region_id":"protomaps-grid-v1-11-X-Y"},
        "resources":{"NotoSans-Regular.ttf":"b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5","LICENSE.txt":"0dab92d0544f7b233403f14b84a663bdbfa746982eda629e7f4f9ffe1b036feb","style.json":"a5cb7ef83448156825e3fd350c2703b8ee2ff2c5c3ff86297c18b469e7928f61"},
        "limits":{"transfer_bytes":MAX_NETWORK,"installed_bytes":MAX_INSTALLED,"wall_ms":MAX_WALL_MS,"regions":MAX_REGIONS,"cache_only_regions":MAX_CACHED_REGIONS,"disk_reserve_bytes":DISK_RESERVE,"conversion_output_bytes":adapter::Limits::default().output_bytes},
        "runtime":{"network":"fixed public source ranges during preparation only","external_tool":"/usr/bin/curl","analysis_network":false,"python_required":false,"go_required":false},
        "attribution":"© OpenStreetMap contributors · Protomaps; ODbL-1.0",
        "privacy":"Regional package choices are visible to their public distributor. Private coordinates and addresses are not sent as queries."
    })
}
