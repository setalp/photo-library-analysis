//! Shared, explicitly prepared assets. Installation never touches a run. A fresh
//! run snapshots the selection once; resume never follows the global pointer.
pub mod regional;
pub mod selection;
use crate::{
    animals::{
        cli::{self, Configuration},
        identity::{Acceptance, EvaluationScope, Policy},
        provider::{self, Crop},
    },
    maps,
    model::digest,
    store::{Store, atomic_write},
};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

pub const VERSION: &str = "analysis-assets-1";
const SELECTION: &str = "analysis_assets_selection_v1";
const REGIONAL_BASE: &str = "analysis_assets_regional_base_v1";
const DEFAULT_POLICY: &str = "animal-public-transform-policy-2";
pub const SUPPORTED_ANIMAL_GENERATION: &str =
    "a3b81b1d88202585e27ded9ea51c87ee5a3e0199d29c2583bcb44cc6cde779c6";
const SUPPORTED_ANIMAL_MODEL: &str = "BVRA/MegaDescriptor-T-224";
const SUPPORTED_ANIMAL_REVISION: &str = "3ea58ff6c6195bc748bb86c111ff40c32bdddcba";
const SUPPORTED_ANIMAL_WEIGHT: &str =
    "62f53e6335d5f8ea4d764c91b442f8daa5ce7f316d388cc890e06c943218190c";

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Describe the pinned public regional preparation recipe, without network or workspace access.
    RegionalAssetsCatalog,
    /// Verify shared local assets without creating or opening a workspace.
    AnalysisAssetsStatus {
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Install explicitly prepared local assets for use by future runs.
    InstallAnalysisAssets {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        animal_manifest: Option<PathBuf>,
        #[arg(long)]
        animal_policy: Option<PathBuf>,
        #[arg(long)]
        map_pack: Vec<PathBuf>,
    },
    /// Build one fixed public grid cell into a local map pack for build-time seeds.
    PrepareRegionalPack {
        /// Column of the public z11 grid, 0..2048.
        #[arg(long)]
        grid_x: u16,
        /// Row of the public z11 grid, 0..2048.
        #[arg(long)]
        grid_y: u16,
        /// Directory holding the pinned font, its license and style.json.
        #[arg(long)]
        resources: PathBuf,
        /// Reusable verified byte-range cache.
        #[arg(long)]
        cache: PathBuf,
        /// Fresh directory for the produced pack.
        #[arg(long)]
        output: PathBuf,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectedAnimal {
    schema_version: String,
    configuration: Configuration,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    schema_version: String,
    root: PathBuf,
    ready: bool,
    reason: Option<String>,
    animal: Option<Configuration>,
    map_manifests: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegionalBase {
    schema_version: String,
    root: PathBuf,
    maps: selection::Selection,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultMaps {
    schema_version: String,
    manifests: Vec<String>,
}

fn default_maps(root: &Path) -> Result<Vec<String>> {
    let path = root.join("MapPacks/defaults.json");
    let manifests = if path.try_exists()? {
        ensure!(
            fs::symlink_metadata(&path)?.file_type().is_file(),
            "Default map seed pointer must be an ordinary file"
        );
        let saved: DefaultMaps = read_json(&path)?;
        ensure!(
            saved.schema_version == "analysis-default-map-seeds-1",
            "Unsupported default map seeds"
        );
        saved.manifests
    } else {
        // Older installations have no default pointer. The complete signed app
        // declares its bundled seeds independently of the growing shared cache.
        #[derive(Deserialize)]
        struct Seeds {
            schema_version: String,
            map_packs: Vec<Seed>,
        }
        #[derive(Deserialize)]
        struct Seed {
            path: String,
            manifest_sha256: String,
        }
        let executable = std::env::current_exe()?;
        let directory = executable
            .parent()
            .and_then(Path::parent)
            .context("Missing app resources")?
            .join("AnalysisAssets");
        let catalog: Seeds = read_json(&directory.join("catalog.json")).context(
            "Default map seed catalog unavailable; install the complete Library Atlas resources",
        )?;
        ensure!(
            catalog.schema_version == "analysis-asset-seeds-1" && catalog.map_packs.len() <= 64,
            "Invalid bundled map seeds"
        );
        catalog
            .map_packs
            .into_iter()
            .map(|seed| {
                let path = source_file(&directory, &format!("{}/manifest.json", seed.path))?;
                ensure!(
                    fs::metadata(&path)?.len() <= 256 * 1024,
                    "Bundled map manifest too large"
                );
                let bytes = fs::read(path)?;
                ensure!(
                    digest(&bytes) == seed.manifest_sha256,
                    "Bundled map seed changed"
                );
                let manifest: maps::PackManifest = serde_json::from_slice(&bytes)?;
                Ok(digest(&serde_json::to_vec(&manifest)?))
            })
            .collect::<Result<Vec<_>>>()?
    };
    ensure!(
        !manifests.is_empty()
            && manifests.len() <= 64
            && manifests
                .iter()
                .all(|s| s.len() == 64 && s.bytes().all(|v| v.is_ascii_hexdigit()))
            && manifests.iter().collect::<BTreeSet<_>>().len() == manifests.len(),
        "Invalid default map seed identities"
    );
    Ok(manifests)
}

pub fn default_root() -> Result<PathBuf> {
    Ok(maps::cli::default_packs_root()?
        .parent()
        .context("Missing asset root")?
        .to_path_buf())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut file = fs::File::open(path)?;
    ensure!(
        file.metadata()?.len() <= 256 * 1024,
        "Asset receipt exceeds size limit"
    );
    let mut bytes = Vec::new();
    file.by_ref().take(256 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 256 * 1024,
        "Asset receipt changed beyond size limit"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

fn ordinary_directory(path: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(path)?.file_type().is_dir(),
        "Asset directory must be an ordinary directory"
    );
    Ok(())
}

fn relative(path: &str) -> Result<&Path> {
    let path = Path::new(path);
    ensure!(
        !path.as_os_str().is_empty()
            && path.components().all(|c| matches!(c, Component::Normal(_))),
        "Asset path must remain inside its package"
    );
    Ok(path)
}

fn source_file(root: &Path, name: &str) -> Result<PathBuf> {
    let relative = relative(name)?;
    let mut full = root.to_path_buf();
    for part in relative.components() {
        full.push(part);
        ensure!(
            !fs::symlink_metadata(&full)?.file_type().is_symlink(),
            "Asset symlinks are unsupported"
        );
    }
    ensure!(full.is_file(), "Asset resource is not a file");
    Ok(full)
}

/// This policy supplies engineering defaults, not measurements or a quality gate.
pub fn provisional_policy(generation: &str, dimensions: usize) -> Result<Policy> {
    ensure!(
        generation == SUPPORTED_ANIMAL_GENERATION,
        "This animal generation has no built-in matching policy. Supply its explicit policy or prepare the supported MegaDescriptor-T-224 body model."
    );
    default_policy(generation, dimensions)
}

/// Core ML conversion is not byte-reproducible, so a locally converted package
/// has its own generation. Any body-crop conversion of the pinned published
/// weight gets the same engineering defaults as the reference generation.
fn supported_source(manifest: &provider::Manifest) -> bool {
    manifest.model_id == SUPPORTED_ANIMAL_MODEL
        && manifest.revision == SUPPORTED_ANIMAL_REVISION
        && manifest.source_weight_sha256 == SUPPORTED_ANIMAL_WEIGHT
        && manifest.crop == Crop::Body
        && manifest.preprocessing == "rgb-224-scale-fill-imagenet-model-normalization-1"
        && manifest.dimensions == 768
}

fn default_policy(generation: &str, dimensions: usize) -> Result<Policy> {
    let mut p = Policy {
        generation: generation.into(),
        dimensions,
        merge_cosine: 0.85,
        uncertain_cosine: 0.75,
        duplicate_box_iou: 0.8,
        acceptance: Acceptance {
            generation: generation.into(),
            decision_fingerprint: String::new(),
            scope: EvaluationScope::Engineering,
            development_manifest: DEFAULT_POLICY.into(),
            acceptance_manifest: String::new(),
            development_households: BTreeSet::new(),
            acceptance_households: BTreeSet::new(),
            independent_identities: 0,
            accepted_links: 0,
            pairwise_merge_precision: 0.,
            cross_day_attachment_recall: 0.,
            constraint_violations: 0,
            background_false_links: 0,
        },
    };
    p.acceptance.decision_fingerprint = p.decision_fingerprint()?;
    Ok(p)
}

fn checked_configuration(config: &Configuration) -> Result<()> {
    ensure!(
        config.version == "animal-prepared-configuration-1",
        "Unsupported prepared animal configuration"
    );
    let prepared = provider::prepare(&config.manifest)?;
    checked_inventory(&prepared)?;
    let checked = cli::configuration_for(prepared, config.policy.clone(), true)?;
    ensure!(
        serde_json::to_value(&checked)? == serde_json::to_value(config)?,
        "Prepared animal configuration no longer matches its pinned asset/policy"
    );
    Ok(())
}

fn checked_inventory(prepared: &provider::Prepared) -> Result<()> {
    let root = prepared.path.parent().context("Missing animal root")?;
    let package = root.join(relative(&prepared.manifest.package)?);
    let mut pending = vec![(package, 0usize)];
    let mut actual = BTreeSet::new();
    let mut directories = 0;
    while let Some((directory, depth)) = pending.pop() {
        ordinary_directory(&directory)?;
        directories += 1;
        ensure!(
            directories <= 128 && depth <= 32,
            "Animal package directory limit exceeded"
        );
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push((entry.path(), depth + 1));
            } else {
                ensure!(
                    kind.is_file(),
                    "Animal package contains a symlink or special file"
                );
                actual.insert(entry.path().strip_prefix(root)?.to_path_buf());
                ensure!(actual.len() <= 64, "Animal package file limit exceeded");
            }
        }
    }
    let expected: BTreeSet<_> = prepared
        .manifest
        .files
        .iter()
        .map(|f| relative(&f.path).map(Path::to_path_buf))
        .collect::<Result<_>>()?;
    ensure!(
        actual == expected,
        "Animal package includes unpinned or missing files"
    );
    Ok(())
}

fn selected_animal(root: &Path) -> Result<Option<Configuration>> {
    let assets = root.join("AnimalModels");
    let selected = assets.join("selected.json");
    if !selected.try_exists()? {
        return Ok(None);
    }
    ordinary_directory(&assets)?;
    ensure!(
        !fs::symlink_metadata(&selected)?.file_type().is_symlink(),
        "Selected animal receipt cannot be a symlink"
    );
    let receipt: SelectedAnimal = read_json(&selected)?;
    ensure!(
        receipt.schema_version == VERSION,
        "Unsupported selected animal asset receipt"
    );
    let c = receipt.configuration;
    ensure!(
        c.generation.len() == 64 && c.generation.bytes().all(|v| v.is_ascii_hexdigit()),
        "Invalid animal generation"
    );
    let directory = assets.join(&c.generation);
    ordinary_directory(&directory)?;
    ensure!(
        c.manifest == directory.join("manifest.json").canonicalize()?,
        "Selected animal asset must be installed in its generation directory"
    );
    checked_configuration(&c)?;
    Ok(Some(c))
}

fn animal_status(configuration: &Option<Configuration>) -> Value {
    let Some(c) = configuration else {
        return json!({"state":"missing","reason":"Prepare the local animal model for new analyses.","model_id":null,"generation":null});
    };
    let (state, reason) = if c.crop != Crop::Body {
        (
            "invalid",
            "The automatic animal path needs a body-crop model; head and mask providers are not prepared.",
        )
    } else if c.policy.is_none() {
        (
            "invalid",
            "Animal embeddings are prepared, but a matching policy is needed.",
        )
    } else if c.experimental {
        (
            "ready_experimental",
            "Animal analysis is prepared. Identity and household predictions may be uncertain; their accuracy has not been benchmarked.",
        )
    } else {
        (
            "ready_accepted",
            "Animal analysis is prepared with a matching policy that passed its recorded acceptance gate.",
        )
    };
    json!({"state":state,"reason":reason,"model_id":c.model_id,"generation":c.generation})
}

fn inspect(
    root: &Path,
    defaults_only: bool,
) -> Result<(Value, Option<Configuration>, Vec<String>)> {
    let (animal, configuration) = match selected_animal(root) {
        Ok(c) => (animal_status(&c), c),
        Err(e) => (
            json!({"state":"invalid","reason":format!("{e:#}"),"model_id":null,"generation":null}),
            None,
        ),
    };
    let packs_root = root.join("MapPacks");
    let mut cached_regions = 0usize;
    let mut invalid_descriptors = 0usize;
    let packs = if defaults_only && packs_root.is_dir() {
        (|| -> Result<Vec<maps::InstalledPack>> {
            let wanted = default_maps(root)?;
            let catalog = maps::prepared_catalog(&packs_root)?;
            cached_regions = catalog
                .iter()
                .filter(|p| !wanted.contains(&p.manifest_hash))
                .count();
            let listed = fs::read_dir(&packs_root)?
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_type().is_ok_and(|t| t.is_dir())
                        && e.path().join("installed.json").is_file()
                })
                .count();
            invalid_descriptors = listed.saturating_sub(catalog.len());
            selection::selected_generations(&packs_root, &wanted)
        })()
    } else {
        maps::installed_packs(&packs_root)
    };
    let (mut map_status, manifests) = match packs {
        Ok(packs) => {
            let regions: Vec<_> = packs
                .iter()
                .map(|p| json!({"id":p.manifest.pack_id,"coverage":p.manifest.coverage}))
                .collect();
            let ids = packs.iter().map(|p| p.manifest_hash.clone()).collect();
            (
                json!({"state":if packs.is_empty(){"missing"}else{"ready"},"count":packs.len(),"regions":regions,"reason":if packs.is_empty(){Some("Prepare regional map data for detailed local maps.")}else{None}}),
                ids,
            )
        }
        Err(e) => (
            json!({"state":"invalid","count":0,"regions":[],"reason":format!("{e:#}")}),
            vec![],
        ),
    };
    if defaults_only {
        map_status["cache_diagnostics"] = json!({"unverified_cached_regions":cached_regions,"invalid_descriptors":invalid_descriptors});
    }
    let ready = animal["state"]
        .as_str()
        .is_some_and(|v| matches!(v, "ready_experimental" | "ready_accepted"))
        && map_status["state"] == "ready";
    Ok((
        json!({"schema_version":VERSION,"ready":ready,"animal":animal,"maps":map_status}),
        configuration,
        manifests,
    ))
}

pub fn status(root: &Path) -> Result<Value> {
    Ok(inspect(root, true)?.0)
}

fn install_animal(root: &Path, manifest: &Path, policy: Option<&Path>) -> Result<Configuration> {
    install_animal_checked(root, manifest, policy, || Ok(()))
}

fn install_animal_checked(
    root: &Path,
    manifest: &Path,
    policy: Option<&Path>,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<Configuration> {
    let prepared = provider::prepare(manifest)?;
    checked_inventory(&prepared)?;
    let bytes = fs::read(&prepared.path)?;
    ensure!(
        digest(&bytes) == prepared.generation,
        "Animal manifest changed during preparation"
    );
    let policy = match policy {
        Some(path) => read_json(path)?,
        None if supported_source(&prepared.manifest) => {
            default_policy(&prepared.generation, prepared.manifest.dimensions)?
        }
        None => provisional_policy(&prepared.generation, prepared.manifest.dimensions)?,
    };
    let mut configuration = cli::configuration_for(
        provider::Prepared {
            manifest: prepared.manifest.clone(),
            generation: prepared.generation.clone(),
            path: prepared.path.clone(),
        },
        Some(policy),
        true,
    )?;
    ensure!(
        configuration.crop == Crop::Body,
        "Automatic animal analysis requires a body-crop model"
    );
    let assets = root.join("AnimalModels");
    fs::create_dir_all(&assets)?;
    ordinary_directory(&assets)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(assets.join("install.lock"))?;
    lock.try_lock().context("Animal installation is busy")?;
    let destination = assets.join(&prepared.generation);
    let existing = fs::symlink_metadata(&destination)
        .map(|_| true)
        .or_else(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Ok(false)
            } else {
                Err(e)
            }
        })?;
    if existing {
        ordinary_directory(&destination)?;
        let mut installed = configuration.clone();
        installed.manifest = destination.join("manifest.json");
        if checked_configuration(&installed).is_ok() {
            // An immutable valid generation is reused without rewriting files.
            return Ok(installed);
        }
        let installed_manifest = destination.join("manifest.json");
        let same_manifest = fs::metadata(&installed_manifest).is_ok_and(|m| m.len() <= 256 * 1024)
            && fs::read(&installed_manifest)
                .is_ok_and(|bytes| digest(&bytes) == prepared.generation);
        let selected_receipt = read_json::<SelectedAnimal>(&assets.join("selected.json"))
            .is_ok_and(|receipt| {
                receipt.schema_version == VERSION
                    && receipt.configuration.generation == prepared.generation
                    && receipt.configuration.manifest == installed_manifest
            });
        ensure!(
            same_manifest || selected_receipt,
            "Damaged animal directory is not bound to the expected managed generation"
        );
        ensure!(
            provider::prepare(&installed_manifest)
                .map_or(true, |p| p.generation == prepared.generation),
            "Existing animal directory contains a different valid generation"
        );
    }
    {
        let quarantine = assets.join(".quarantine");
        fs::create_dir_all(&quarantine)?;
        ordinary_directory(&quarantine)?;
        let stage = tempfile::Builder::new()
            .prefix("animal-install-")
            .tempdir_in(&quarantine)?;
        let source = prepared
            .path
            .parent()
            .context("Missing animal package directory")?;
        for entry in &prepared.manifest.files {
            let input = source_file(source, &entry.path)?;
            let output = stage.path().join(relative(&entry.path)?);
            fs::create_dir_all(output.parent().context("Missing asset parent")?)?;
            let mut reader = fs::File::open(input)?.take(entry.bytes + 1);
            let mut writer = fs::File::create(&output)?;
            ensure!(
                std::io::copy(&mut reader, &mut writer)? == entry.bytes,
                "Animal resource changed while copying"
            );
            writer.sync_all()?;
        }
        relative(&prepared.manifest.package)?;
        atomic_write(&stage.path().join("manifest.json"), &bytes)?;
        let staged = provider::prepare(&stage.path().join("manifest.json"))?;
        ensure!(
            staged.generation == prepared.generation,
            "Copied animal generation changed"
        );
        checked_inventory(&staged)?;
        before_commit()?;
        commit_verified_directory(stage, &destination)?;
    }
    ordinary_directory(&destination)?;
    configuration.manifest = destination.join("manifest.json").canonicalize()?;
    checked_configuration(&configuration)?;
    Ok(configuration)
}

/// Publish a fully verified staged directory. A repair exchanges complete
/// directories atomically; the damaged one remains in managed quarantine.
/// Callers hold their asset-install lock and verify the expected generation.
pub(crate) fn commit_verified_directory(
    stage: tempfile::TempDir,
    destination: &Path,
) -> Result<()> {
    fn sync_directories(directory: &Path) -> Result<()> {
        ordinary_directory(directory)?;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                sync_directories(&entry.path())?;
            }
        }
        fs::File::open(directory)?.sync_all()?;
        Ok(())
    }
    sync_directories(stage.path())?;
    let source_parent = stage
        .path()
        .parent()
        .context("Missing staging parent")?
        .to_path_buf();
    let destination_parent = destination.parent().context("Missing asset parent")?;
    if fs::symlink_metadata(destination).is_ok() {
        ordinary_directory(destination)?;
        // Stop TempDir cleanup before exchange: after the atomic operation this
        // path contains the damaged generation and must survive interruption.
        let preserved = stage.keep();
        if let Err(error) = exchange_directories(&preserved, destination) {
            // Exchange failure changes neither path; only our fresh copy is removed.
            let _ = fs::remove_dir_all(&preserved);
            return Err(error);
        }
    } else {
        fs::rename(stage.path(), destination)?;
    }
    fs::File::open(source_parent)?.sync_all()?;
    fs::File::open(destination_parent)?.sync_all()?;
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn exchange_directories(left: &Path, right: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let left = CString::new(left.as_os_str().as_bytes())?;
    let right = CString::new(right.as_os_str().as_bytes())?;
    // Both NUL-terminated paths are live for the syscall; the kernel performs
    // the exchange as one filesystem operation, including nonempty directories.
    #[cfg(target_os = "macos")]
    let status = unsafe { libc::renamex_np(left.as_ptr(), right.as_ptr(), libc::RENAME_SWAP) };
    #[cfg(target_os = "linux")]
    let status = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            left.as_ptr(),
            libc::AT_FDCWD,
            right.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if status != 0 {
        return Err(std::io::Error::last_os_error()).context("Atomic asset repair exchange failed");
    }
    Ok(())
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn exchange_directories(_: &Path, _: &Path) -> Result<()> {
    anyhow::bail!("Atomic managed asset repair is unsupported on this platform")
}

pub fn install(
    root: &Path,
    animal_manifest: Option<&Path>,
    animal_policy: Option<&Path>,
    map_packs: &[PathBuf],
) -> Result<Value> {
    ensure!(
        animal_manifest.is_some() || !map_packs.is_empty(),
        "Select an animal manifest or a local map pack"
    );
    ensure!(
        animal_policy.is_none() || animal_manifest.is_some(),
        "An animal policy needs its model manifest"
    );
    fs::create_dir_all(root)?;
    ordinary_directory(root)?;
    let root = root.canonicalize()?;
    let animal = animal_manifest
        .map(|m| install_animal(&root, m, animal_policy))
        .transpose()?;
    let installed_maps = map_packs
        .iter()
        .map(|pack| maps::install_pack(pack, &root.join("MapPacks")))
        .collect::<Result<Vec<_>>>()?;
    if !installed_maps.is_empty() {
        atomic_write(
            &root.join("MapPacks/defaults.json"),
            &serde_json::to_vec(&DefaultMaps {
                schema_version: "analysis-default-map-seeds-1".into(),
                manifests: installed_maps
                    .into_iter()
                    .map(|p| p.manifest_hash)
                    .collect(),
            })?,
        )?;
    }
    if let Some(configuration) = animal {
        // The generation is installed first; interruption never points at a partial copy.
        atomic_write(
            &root.join("AnimalModels/selected.json"),
            &serde_json::to_vec(&SelectedAnimal {
                schema_version: VERSION.into(),
                configuration,
            })?,
        )?;
    }
    status(&root)
}

/// No global lookup on resume. Missing setup is itself a frozen selection, so
/// an interrupted initialization cannot adopt an unrelated later default.
pub fn freeze_for_new_run(store: &Store, root: &Path) -> Result<()> {
    freeze_initial(store, root, false)
}

fn freeze_initial(store: &Store, root: &Path, regional: bool) -> Result<()> {
    if store.get(SELECTION)?.is_some() {
        return validate_run_selection(store);
    }
    if store.get("fresh_pipeline")?.is_some()
        || store.get("inventory")?.is_some()
        || store.get("candidates")?.is_some()
    {
        return Ok(());
    }
    let (status, selected, map_manifests) = if regional {
        (
            json!({"maps":{"state":"ready"}}),
            selected_animal(root)?,
            default_maps(root)?,
        )
    } else {
        inspect(root, false)?
    };
    let root = if root.exists() {
        root.canonicalize()?
    } else {
        std::path::absolute(root)?
    };
    let existing = cli::configuration(store)?;
    if let Some(c) = &existing {
        checked_configuration(c)?;
    }
    let existing_snapshot = serde_json::to_value(&existing)?;
    let animal = existing.or(selected);
    let animal_ready = matches!(
        animal_status(&animal)["state"].as_str(),
        Some("ready_experimental" | "ready_accepted")
    );
    let ready = animal_ready && status["maps"]["state"] == "ready";
    let selection = Selection {
        schema_version: VERSION.into(), root, ready,
        reason: (!ready).then(|| "Analysis assets were not ready when this run was created. Prepare assets and start a fresh run.".into()),
        animal, map_manifests,
    };
    store.write(|tx| {
        if store.get(SELECTION)?.is_some() || store.get("fresh_pipeline")?.is_some() {
            return Ok(());
        }
        // A concurrent explicit per-run configuration must not be overwritten.
        ensure!(
            serde_json::to_value(cli::configuration(store)?)? == existing_snapshot,
            "Animal selection changed while preparing the run"
        );
        if let Some(c) = &selection.animal {
            tx.set(cli::CONFIG, &serde_json::to_string(c)?)?;
        }
        tx.set(
            "dossier_map_packs",
            &selection.root.join("MapPacks").to_string_lossy(),
        )?;
        tx.set(SELECTION, &serde_json::to_string(&selection)?)
    })?;
    validate_run_selection(store)
}

/// New regional-preparation policies begin with an exact immutable map view.
/// The legacy setup receipt and animal pins retain their original wire format.
pub fn freeze_for_new_regional_run(store: &Store, root: &Path) -> Result<()> {
    if let Some(base) = store.get_json::<RegionalBase>(REGIONAL_BASE)? {
        ensure!(
            base.schema_version == "regional-asset-base-1",
            "Unsupported regional asset base"
        );
        validate_run_selection(store)?;
        return selection::verify(&base.maps);
    }
    ensure!(
        store.get("fresh_pipeline")?.is_none() && store.get("inventory")?.is_none(),
        "Regional asset preparation requires a fresh run policy"
    );
    freeze_initial(store, root, true)?;
    let saved = store
        .get(SELECTION)?
        .context("Missing initial analysis asset selection")?;
    let initial: Selection = serde_json::from_str(&saved)?;
    let packs =
        selection::selected_generations(&initial.root.join("MapPacks"), &initial.map_manifests)?;
    let view = selection::freeze(
        &initial.root,
        &packs,
        &std::sync::atomic::AtomicBool::new(false),
    )?;
    let base = RegionalBase {
        schema_version: "regional-asset-base-1".into(),
        root: initial.root,
        maps: view,
    };
    store.write(|tx| {
        ensure!(
            store.get(SELECTION)?.as_deref() == Some(&saved)
                && store.get("fresh_pipeline")?.is_none()
                && store.get("inventory")?.is_none(),
            "Run asset selection changed while freezing maps"
        );
        if let Some(existing) = store.get_json::<RegionalBase>(REGIONAL_BASE)? {
            ensure!(
                existing.maps == base.maps && existing.root == base.root,
                "Concurrent regional asset base differs"
            );
            return Ok(());
        }
        tx.set("dossier_map_packs", &base.maps.directory.to_string_lossy())?;
        tx.set(
            selection::RUN_SELECTION,
            &selection::record(&base.maps, "analysis_setup")?,
        )?;
        tx.set(REGIONAL_BASE, &serde_json::to_string(&base)?)
    })
}

/// Verify saved configuration identity, without consulting global defaults or
/// preventing cached work/report reads when an external asset is unavailable.
pub fn validate_run_selection(store: &Store) -> Result<()> {
    let Some(selection) = store.get_json::<Selection>(SELECTION)? else {
        return Ok(());
    };
    ensure!(
        selection.schema_version == VERSION,
        "Unsupported run asset selection"
    );
    ensure!(
        selection.ready,
        "{}",
        selection
            .reason
            .as_deref()
            .unwrap_or("Run analysis assets were not prepared")
    );
    let animal = selection
        .animal
        .as_ref()
        .context("Frozen analysis assets have no animal configuration")?;
    ensure!(
        animal.version == "animal-prepared-configuration-1" && animal.crop == Crop::Body,
        "Frozen animal configuration is not usable"
    );
    let policy = animal
        .policy
        .as_ref()
        .context("Frozen animal matching policy is missing")?;
    policy.validate()?;
    ensure!(
        policy.generation == animal.generation && animal.experimental != policy.production_ready(),
        "Frozen animal policy identity changed"
    );
    ensure!(
        selection.root.is_absolute()
            && !selection.map_manifests.is_empty()
            && selection
                .map_manifests
                .iter()
                .all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
        "Frozen map selection is invalid"
    );
    ensure!(
        serde_json::to_value(cli::configuration(store)?)?
            == serde_json::to_value(selection.animal)?,
        "Run animal configuration differs from its frozen analysis asset selection"
    );
    // Explicit map-only recovery can relocate packs without changing analytical
    // inference. Map queues/publications own their current manifest/render pins;
    // this receipt retains only the setup selection at fresh-run creation.
    Ok(())
}

pub fn dispatch(command: Command) -> Result<Value> {
    match command {
        Command::RegionalAssetsCatalog => Ok(regional::catalog()),
        Command::AnalysisAssetsStatus { root } => {
            status(&root.map(Ok).unwrap_or_else(default_root)?)
        }
        Command::InstallAnalysisAssets {
            root,
            animal_manifest,
            animal_policy,
            map_pack,
        } => install(
            &root.map(Ok).unwrap_or_else(default_root)?,
            animal_manifest.as_deref(),
            animal_policy.as_deref(),
            &map_pack,
        ),
        Command::PrepareRegionalPack {
            grid_x,
            grid_y,
            resources,
            cache,
            output,
        } => {
            use crate::maps::regional as adapter;
            let receipt = adapter::prepare_region(
                &adapter::grid_region(grid_x, grid_y)?,
                &adapter::resources(&resources)?,
                &cache,
                &output,
                &adapter::Limits::default(),
                &std::sync::atomic::AtomicBool::new(false),
            )?;
            Ok(serde_json::to_value(receipt)?)
        }
    }
}

#[cfg(test)]
mod repair_tests {
    use super::*;

    #[test]
    fn interruption_after_verified_staging_leaves_damaged_generation_and_pointer_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir_all(source.join("animal.mlpackage")).unwrap();
        let weights = b"fictional repair fixture";
        fs::write(source.join("animal.mlpackage/weights.bin"), weights).unwrap();
        let manifest = provider::Manifest {
            version: provider::VERSION.into(),
            model_id: "repair-fixture".into(),
            revision: "a".repeat(40),
            source_weight_sha256: digest(weights),
            license: "fixture-only".into(),
            crop: Crop::Body,
            preprocessing: "rgb-224-scale-fill-imagenet-model-normalization-1".into(),
            dimensions: 2,
            input_name: "image".into(),
            output_name: "embedding".into(),
            package: "animal.mlpackage".into(),
            files: vec![provider::ModelFile {
                path: "animal.mlpackage/weights.bin".into(),
                sha256: digest(weights),
                bytes: weights.len() as u64,
            }],
        };
        let manifest_path = source.join("manifest.json");
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        fs::write(&manifest_path, &manifest_bytes).unwrap();
        let mut policy = provisional_policy(SUPPORTED_ANIMAL_GENERATION, 2).unwrap();
        policy.generation = digest(&manifest_bytes);
        policy.acceptance.generation = policy.generation.clone();
        policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
        let policy_path = source.join("policy.json");
        fs::write(&policy_path, serde_json::to_vec(&policy).unwrap()).unwrap();
        let root = temp.path().join("assets");
        install(&root, Some(&manifest_path), Some(&policy_path), &[]).unwrap();
        let installed = selected_animal(&root).unwrap().unwrap();
        let damaged = installed
            .manifest
            .parent()
            .unwrap()
            .join("animal.mlpackage/weights.bin");
        fs::write(&damaged, b"preexisting damage").unwrap();
        let pointer = fs::read(root.join("AnimalModels/selected.json")).unwrap();
        let result = install_animal_checked(&root, &manifest_path, Some(&policy_path), || {
            anyhow::bail!("injected interruption before atomic commit")
        });
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("injected interruption")
        );
        assert_eq!(fs::read(&damaged).unwrap(), b"preexisting damage");
        assert_eq!(
            fs::read(root.join("AnimalModels/selected.json")).unwrap(),
            pointer
        );
        assert_eq!(
            fs::read_dir(root.join("AnimalModels/.quarantine"))
                .unwrap()
                .count(),
            0
        );
        install(&root, Some(&manifest_path), Some(&policy_path), &[]).unwrap();
        assert_eq!(fs::read(&damaged).unwrap(), weights);
        assert_eq!(
            fs::read(root.join("AnimalModels/selected.json")).unwrap(),
            pointer
        );
    }
}
