//! Immutable directory views of exact installed map generations. Global asset
//! additions/removal cannot expand a run's saved selection.
use crate::{maps, model::digest};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

const VERSION: &str = "atlas-map-selection-1";
const MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const LOCAL_PREFLIGHT_SECONDS: u64 = 30;
#[cfg(test)]
mod tests;
pub(crate) const RUN_SELECTION: &str = "dossier_map_selection_v1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Generation {
    pub manifest_sha256: String,
    pub index_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub schema_version: String,
    pub generations: Vec<Generation>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub id: String,
    pub directory: PathBuf,
    pub receipt: Receipt,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunSelection {
    schema_version: String,
    origin: String,
    /// Older analysis receipts did not pin the index. This is deliberately an
    /// adoption-time verification receipt, never a retrospective historical pin.
    index_pin_timing: String,
    selection: Selection,
}

pub(crate) fn record(selected: &Selection, origin: &str) -> Result<String> {
    ensure!(
        matches!(
            origin,
            "analysis_setup"
                | "analysis_adoption"
                | "regional_preparation"
                | "explicit_map_preparation"
        ),
        "Unknown map selection origin"
    );
    Ok(serde_json::to_string(&RunSelection {
        schema_version: "run-map-selection-1".into(),
        origin: origin.into(),
        index_pin_timing: "adoption".into(),
        selection: selected.clone(),
    })?)
}

/// Read the selected identity and locator without uncharged full-pack hashing.
/// Preparation callers must perform bounded byte verification before use.
pub(crate) fn saved_for_run(store: &crate::store::Store) -> Result<Option<Selection>> {
    let Some(body) = store.get(RUN_SELECTION)? else {
        return Ok(None);
    };
    ensure!(
        body.len() <= 64 * 1024,
        "Saved map selection exceeds its metadata limit"
    );
    let saved: RunSelection = serde_json::from_str(&body)?;
    ensure!(
        saved.schema_version == "run-map-selection-1"
            && saved.index_pin_timing == "adoption"
            && matches!(
                saved.origin.as_str(),
                "analysis_setup"
                    | "analysis_adoption"
                    | "regional_preparation"
                    | "explicit_map_preparation"
            ),
        "Unsupported saved map selection"
    );
    ensure!(
        saved.selection.receipt.schema_version == VERSION
            && saved.selection.id == digest(&serde_json::to_vec(&saved.selection.receipt)?),
        "Saved map selection identity changed"
    );
    ensure!(
        store.get("dossier_map_packs")?.as_deref()
            == Some(saved.selection.directory.to_string_lossy().as_ref()),
        "Current map locator differs from its immutable selection"
    );
    Ok(Some(saved.selection))
}

pub(super) fn selected_generations(
    root: &Path,
    wanted: &[String],
) -> Result<Vec<maps::InstalledPack>> {
    selected_generations_bounded(
        root,
        wanted,
        Instant::now() + std::time::Duration::from_secs(LOCAL_PREFLIGHT_SECONDS),
        &AtomicBool::new(false),
    )
}

fn selected_generations_bounded(
    root: &Path,
    wanted: &[String],
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<Vec<maps::InstalledPack>> {
    let catalog = maps::prepared_catalog(root)?;
    let mut selected = Vec::new();
    for hash in wanted {
        let candidates: Vec<_> = catalog
            .iter()
            .filter(|p| &p.manifest_hash == hash)
            .collect();
        ensure!(
            candidates.len() == 1,
            "Frozen map generation is missing or ambiguous: {hash}"
        );
        selected.push(maps::verify_pack_bounded(
            candidates[0],
            deadline,
            cancelled,
        )?);
    }
    Ok(selected)
}

/// Mutating preparation/export entry point only. Publication loading never
/// invokes this function. Explicit packs adopt a separate derived selection;
/// ordinary exports remain bound to the previously selected ordered generations.
pub fn resolve_for_maps(store: &crate::store::Store, explicit: Option<&Path>) -> Result<PathBuf> {
    // Separate pure-local preflight; it never replenishes transfer/render work.
    let deadline = Instant::now() + std::time::Duration::from_secs(LOCAL_PREFLIGHT_SECONDS);
    let cancelled = AtomicBool::new(false);
    let previous = store.get(RUN_SELECTION)?;
    let locator = store.get("dossier_map_packs")?;
    if explicit.is_none()
        && let Some(saved) = saved_for_run(store)?
    {
        verify_bounded(&saved, deadline, &cancelled)?;
        return Ok(saved.directory);
    }
    let analytical = store.get(super::SELECTION)?;
    let initial = analytical
        .as_deref()
        .map(serde_json::from_str::<super::Selection>)
        .transpose()?;
    let current = locator
        .as_ref()
        .map(PathBuf::from)
        .map(Ok)
        .unwrap_or_else(maps::cli::default_packs_root)?;
    let (root, packs, origin) = if let Some(source) = explicit {
        let catalog = maps::prepared_catalog(source)?;
        let packs = catalog
            .iter()
            .map(|p| maps::verify_pack_bounded(p, deadline, &cancelled))
            .collect::<Result<Vec<_>>>()?;
        let root = initial
            .as_ref()
            .map(|s| s.root.clone())
            .unwrap_or_else(|| store.root.join("prepared-assets"));
        (root, packs, "explicit_map_preparation")
    } else if let Some(initial) = &initial {
        ensure!(
            initial.schema_version == super::VERSION,
            "Frozen analysis map selection is invalid"
        );
        // A prior explicit local relocation can hold the same pinned manifests.
        // It cannot introduce extra generations merely by changing this path.
        let packs =
            selected_generations_bounded(&current, &initial.map_manifests, deadline, &cancelled)?;
        (initial.root.clone(), packs, "analysis_adoption")
    } else {
        // Pre-asset-selection legacy workspaces have no saved set to enforce.
        // Their existing behavior is retained until an explicit map preparation.
        return Ok(current);
    };
    let selected = freeze_bounded(&root, &packs, &cancelled, deadline)?;
    let receipt = record(&selected, origin)?;
    store.write(|tx| {
        check_limits(&cancelled, Some(deadline))?;
        ensure!(
            store.get(RUN_SELECTION)? == previous
                && store.get("dossier_map_packs")? == locator
                && store.get(super::SELECTION)? == analytical,
            "Map selection changed during preparation"
        );
        tx.set(RUN_SELECTION, &receipt)?;
        tx.set("dossier_map_packs", &selected.directory.to_string_lossy())
    })?;
    Ok(selected.directory)
}

fn ordinary_directory(path: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(path)?.file_type().is_dir(),
        "Map selection requires an ordinary directory"
    );
    Ok(())
}

fn checked_file(root: &Path, relative: &Path) -> Result<PathBuf> {
    ensure!(
        !relative.as_os_str().is_empty()
            && relative
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "Invalid selected map resource path"
    );
    let mut path = root.to_path_buf();
    for part in relative.components() {
        path.push(part);
        ensure!(
            !fs::symlink_metadata(&path)?.file_type().is_symlink(),
            "Map selection symlink rejected"
        );
    }
    ensure!(
        fs::metadata(&path)?.is_file(),
        "Selected map resource is not a file"
    );
    Ok(path)
}

fn check_cancel(cancelled: &AtomicBool) -> Result<()> {
    ensure!(
        !cancelled.load(Ordering::Relaxed),
        "Map selection preparation cancelled"
    );
    Ok(())
}

fn check_limits(cancelled: &AtomicBool, deadline: Option<Instant>) -> Result<()> {
    check_cancel(cancelled)?;
    ensure!(
        deadline.is_none_or(|d| Instant::now() < d),
        "Map selection preparation deadline exceeded"
    );
    Ok(())
}

fn lock_file(path: &Path) -> Result<File> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        ensure!(
            metadata.file_type().is_file(),
            "Map selection lock must be an ordinary file"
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
        "Map selection lock must be an ordinary file"
    );
    Ok(file)
}

fn copy_exact(
    source: &Path,
    output: &Path,
    expected: u64,
    deadline: Option<Instant>,
    cancelled: &AtomicBool,
) -> Result<()> {
    let mut input = File::open(source)?;
    let mut copied = File::create(output)?;
    let mut buffer = [0u8; 128 * 1024];
    let mut total = 0u64;
    loop {
        check_limits(cancelled, deadline)?;
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .context("Selected map resource size overflow")?;
        ensure!(
            total <= expected,
            "Selected map resource grew during copying"
        );
        copied.write_all(&buffer[..n])?;
    }
    ensure!(
        total == expected,
        "Selected map resource shrank during copying"
    );
    copied.sync_all()?;
    Ok(())
}

fn verify_pack(
    pack: &maps::InstalledPack,
    deadline: Option<Instant>,
    cancelled: &AtomicBool,
) -> Result<maps::InstalledPack> {
    check_limits(cancelled, deadline)?;
    if let Some(deadline) = deadline {
        maps::verify_pack_bounded(pack, deadline, cancelled)
    } else {
        maps::open_pack(&pack.directory)
    }
}

pub fn verify(selection: &Selection) -> Result<()> {
    verify_checked(selection, None, &AtomicBool::new(false))
}

pub fn verify_bounded(
    selection: &Selection,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<()> {
    verify_checked(selection, Some(deadline), cancelled)
}

fn verify_checked(
    selection: &Selection,
    deadline: Option<Instant>,
    cancelled: &AtomicBool,
) -> Result<()> {
    check_limits(cancelled, deadline)?;
    ordinary_directory(&selection.directory)?;
    ensure!(
        selection.receipt.schema_version == VERSION
            && selection.id == digest(&serde_json::to_vec(&selection.receipt)?),
        "Map selection receipt identity changed"
    );
    let path = checked_file(&selection.directory, Path::new("selection.json"))?;
    ensure!(
        fs::metadata(&path)?.len() <= 64 * 1024,
        "Map selection receipt is too large"
    );
    let saved: Receipt = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(saved == selection.receipt, "Map selection receipt changed");
    let catalog = maps::prepared_catalog(&selection.directory)?;
    let entries = fs::read_dir(&selection.directory)?.collect::<std::io::Result<Vec<_>>>()?;
    let count = entries
        .iter()
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir()) && e.path().join("installed.json").is_file()
        })
        .count();
    ensure!(
        count == catalog.len(),
        "Frozen map selection contains an invalid generation"
    );
    let actual: Vec<_> = catalog
        .iter()
        .map(|p| {
            let p = verify_pack(p, deadline, cancelled)?;
            Ok(Generation {
                manifest_sha256: p.manifest_hash,
                index_sha256: p.index_sha256,
            })
        })
        .collect::<Result<_>>()?;
    ensure!(
        actual == selection.receipt.generations,
        "Frozen map selection membership changed"
    );
    Ok(())
}

/// Source generations have already been selected explicitly; this never follows
/// a mutable selected pointer or includes other global installed packages.
/// Empty selections preserve explicit/legacy missing-pack recovery. Fresh setup
/// readiness separately requires its declared seed generations.
pub fn freeze(
    root: &Path,
    packs: &[maps::InstalledPack],
    cancelled: &AtomicBool,
) -> Result<Selection> {
    freeze_checked(root, packs, cancelled, None, || Ok(()))
}

pub fn freeze_bounded(
    root: &Path,
    packs: &[maps::InstalledPack],
    cancelled: &AtomicBool,
    deadline: Instant,
) -> Result<Selection> {
    freeze_checked(root, packs, cancelled, Some(deadline), || Ok(()))
}

fn freeze_checked(
    root: &Path,
    packs: &[maps::InstalledPack],
    cancelled: &AtomicBool,
    deadline: Option<Instant>,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<Selection> {
    ensure!(
        packs.len() <= 128,
        "Map selection must contain 0..128 generations"
    );
    check_limits(cancelled, deadline)?;
    // Order is analytical input: lookup/raster selection prefer earlier packs.
    // Preserve the original catalog order rather than sorting content hashes.
    let packs: Vec<_> = packs.iter().collect();
    let hashes: BTreeSet<_> = packs.iter().map(|p| &p.manifest_hash).collect();
    ensure!(
        hashes.len() == packs.len(),
        "Duplicate selected map generation"
    );
    let receipt = Receipt {
        schema_version: VERSION.into(),
        generations: packs
            .iter()
            .map(|p| Generation {
                manifest_sha256: p.manifest_hash.clone(),
                index_sha256: p.index_sha256.clone(),
            })
            .collect(),
    };
    let id = digest(&serde_json::to_vec(&receipt)?);
    let selections = root.join("MapSelections");
    fs::create_dir_all(&selections)?;
    ordinary_directory(&selections)?;
    let lock = lock_file(&selections.join("install.lock"))?;
    lock.try_lock().context("Map selection installation busy")?;
    let selection = Selection {
        directory: selections.join(&id),
        id,
        receipt,
    };
    if selection.directory.try_exists()? {
        verify_checked(&selection, deadline, cancelled)?;
        return Ok(selection);
    }
    let staging = selections.join(".staging");
    fs::create_dir_all(&staging)?;
    ordinary_directory(&staging)?;
    let stage = tempfile::Builder::new()
        .prefix("selection-")
        .tempdir_in(&staging)?;
    File::create(stage.path().join("install.lock"))?.sync_all()?;
    let mut bytes = 0u64;
    let mut leases = Vec::new();
    for (ordinal, p) in packs.into_iter().enumerate() {
        check_limits(cancelled, deadline)?;
        leases.push(p.lease()?);
        let checked = verify_pack(p, deadline, cancelled)?;
        ensure!(
            checked.manifest_hash == p.manifest_hash && checked.index_sha256 == p.index_sha256,
            "Selected map generation changed"
        );
        let destination = stage
            .path()
            .join(format!("{ordinal:03}-{}", p.manifest_hash));
        fs::create_dir(&destination)?;
        let files = p.manifest.files.iter().map(|f| f.path.as_str()).chain([
            "manifest.json",
            "installed.json",
            "index.sqlite3",
        ]);
        for relative in files {
            check_limits(cancelled, deadline)?;
            let relative = Path::new(relative);
            let source = checked_file(&p.directory, relative)?;
            let expected = fs::metadata(&source)?.len();
            bytes = bytes
                .checked_add(expected)
                .context("Map selection size overflow")?;
            ensure!(bytes <= MAX_BYTES, "Selected map generations exceed 8 GiB");
            let output = destination.join(relative);
            fs::create_dir_all(output.parent().context("Missing map resource parent")?)?;
            match fs::hard_link(&source, &output) {
                Ok(()) => {}
                Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                    copy_exact(&source, &output, expected, deadline, cancelled)?;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
    fs::write(
        stage.path().join("selection.json"),
        serde_json::to_vec(&selection.receipt)?,
    )?;
    File::open(stage.path().join("selection.json"))?.sync_all()?;
    let staged = Selection {
        directory: stage.path().to_path_buf(),
        ..selection.clone()
    };
    verify_checked(&staged, deadline, cancelled)?;
    sync_directories(stage.path(), deadline, cancelled)?;
    before_commit()?;
    check_limits(cancelled, deadline)?;
    fs::rename(stage.path(), &selection.directory)?;
    File::open(&selections)?.sync_all()?;
    drop(leases);
    Ok(selection)
}

fn sync_directories(root: &Path, deadline: Option<Instant>, cancelled: &AtomicBool) -> Result<()> {
    for entry in fs::read_dir(root)? {
        check_limits(cancelled, deadline)?;
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_directories(&entry.path(), deadline, cancelled)?;
        }
    }
    File::open(root)?.sync_all()?;
    Ok(())
}
