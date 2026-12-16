//! Shared CLI contracts. The caller commits any new dossier revision after
//! `PrepareMapWork`; this module never changes an existing publication.
use super::*;
use crate::store::Store;
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Subcommand)]
pub enum MapCommand {
    /// Install an explicitly selected, fully local map pack directory.
    ImportMapPack {
        source: PathBuf,
        #[arg(long)]
        packs: Option<PathBuf>,
    },
    /// Read installed map pack provenance and verified disk usage.
    ListMapPacks {
        #[arg(long)]
        packs: Option<PathBuf>,
    },
    /// Remove one unused regional pack; publication snapshots are retained.
    RemoveMapPack {
        manifest_hash: String,
        #[arg(long)]
        packs: Option<PathBuf>,
    },
    /// Read saved map work without analysis, rendering or pack access.
    MapWorkStatus {
        #[arg(value_name = "PUBLICATION", conflicts_with = "publication_id")]
        publication: Option<String>,
        #[arg(long)]
        publication_id: Option<String>,
    },
    /// Drain saved map-only work through bounded checkpoints and publications.
    #[command(name = "prepare-publication-maps", alias = "prepare-map-work")]
    PrepareMapWork {
        #[arg(value_name = "PUBLICATION", conflicts_with = "publication_id")]
        publication: Option<String>,
        #[arg(long)]
        publication_id: Option<String>,
        #[arg(long)]
        packs: Option<PathBuf>,
        #[arg(long)]
        map_worker: Option<PathBuf>,
        /// Prepare bounded public regional data locally before planning map-only work.
        #[arg(long)]
        prepare_regions: bool,
        /// Continue work explicitly paused by cancellation.
        #[arg(long)]
        resume: bool,
        /// Grant a new map-only allowance after saved exhaustion.
        #[arg(long)]
        new_allowance: bool,
        /// With `--model`: when map work renames a place, write the profile
        /// again for the renamed findings instead of dropping it.
        #[arg(long, requires = "model")]
        inference_worker: Option<PathBuf>,
        #[arg(long, requires = "inference_worker")]
        model: Option<PathBuf>,
    },
    /// Persist a paused map queue; future automatic draining stays paused.
    PauseMapWork,
}

impl MapCommand {
    pub fn read_only(&self) -> bool {
        matches!(self, Self::MapWorkStatus { .. } | Self::ListMapPacks { .. })
    }
}

pub fn default_packs_root() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("No user home for map assets; pass --packs")?;
    Ok(PathBuf::from(home).join("Library/Application Support/LibraryAtlas/MapPacks"))
}

pub fn default_map_worker() -> Result<PathBuf> {
    Ok(std::env::current_exe()?
        .parent()
        .context("Engine directory unavailable")?
        .join("AtlasMap"))
}

fn publication(store: &Store, requested: Option<String>) -> Result<String> {
    requested
        .or(store.get("dossier_latest")?)
        .context("No saved dossier map queue; publish the dossier first")
}

static CANCELLED: AtomicBool = AtomicBool::new(false);

/// SIGTERM means a durable pause, not a crash restart. In-flight native work is
/// killed by the normal bounded renderer loop after this signal-safe flag flips.
struct CancellationHandlers {
    #[cfg(unix)]
    previous: [libc::sighandler_t; 2],
}
impl CancellationHandlers {
    fn install() -> Self {
        CANCELLED.store(false, Ordering::Relaxed);
        #[cfg(unix)]
        {
            extern "C" fn pause(_: libc::c_int) {
                CANCELLED.store(true, Ordering::Relaxed);
            }
            let handler = pause as *const () as libc::sighandler_t;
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
        Self {}
    }
}
impl Drop for CancellationHandlers {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGTERM, self.previous[0]);
            libc::signal(libc::SIGINT, self.previous[1]);
        }
    }
}

pub fn execute(store: &Store, action: MapCommand) -> Result<Value> {
    execute_with_checkpoint(store, action, |_, _, _| Ok(None))
}

/// The hook must commit a NEW immutable publication and return its ID, or None
/// when identical artifacts already have a committed publication. It runs after
/// each bounded checkpoint, outside map ledger writes and native execution.
pub fn execute_with_checkpoint(
    store: &Store,
    action: MapCommand,
    mut checkpoint: impl FnMut(&str, &MapWorkStatus, &[MapCard]) -> Result<Option<String>>,
) -> Result<Value> {
    match action {
        MapCommand::ImportMapPack { source, packs } => {
            let root = packs.map(Ok).unwrap_or_else(default_packs_root)?;
            let installed = install_pack(&source, &root)?;
            let entries = installed_packs(&root)?;
            Ok(json!({"installed": installed, "usage": usage(&entries)?, "packs_root": root}))
        }
        MapCommand::ListMapPacks { packs } => {
            let root = packs.map(Ok).unwrap_or_else(default_packs_root)?;
            let entries = installed_packs(&root)?;
            Ok(json!({"packs": entries, "usage": usage(&entries)?, "packs_root": root}))
        }
        MapCommand::RemoveMapPack {
            manifest_hash,
            packs,
        } => {
            let root = packs.map(Ok).unwrap_or_else(default_packs_root)?;
            remove_pack(&root, &manifest_hash)?;
            Ok(json!({"removed_manifest_hash":manifest_hash}))
        }
        MapCommand::MapWorkStatus {
            publication: positional,
            publication_id,
        } => Ok(serde_json::to_value(map_work_status(
            store,
            &publication(store, positional.or(publication_id))?,
        )?)?),
        MapCommand::PrepareMapWork {
            publication: positional,
            publication_id,
            packs,
            map_worker,
            prepare_regions,
            resume,
            new_allowance,
            ..
        } => {
            ensure!(
                !prepare_regions,
                "Regional preparation must run through the publication controller"
            );
            let publication = publication(store, positional.or(publication_id))?;
            let root = packs.map(Ok).unwrap_or_else(default_packs_root)?;
            let worker =
                MapRenderer::open(&map_worker.map(Ok).unwrap_or_else(default_map_worker)?)?;
            if let Some((hash, version)) = saved_renderer_pin(store, &publication)? {
                ensure!(
                    hash == worker.sha256 && version == worker.version,
                    "Compatible saved map renderer unavailable: worker pin mismatch"
                );
            }
            let _handlers = CancellationHandlers::install();
            if resume {
                resume_maps(store)?;
            }
            let mut fresh_allowance = new_allowance;
            loop {
                let before = map_work_status(store, &publication)?;
                let status = prepare_maps(
                    store,
                    &publication,
                    &root,
                    &worker,
                    fresh_allowance,
                    &CANCELLED,
                )?;
                fresh_allowance = false;
                if status.state != MapWorkState::Paused {
                    let cards = map_cards(store, &publication)?;
                    if let Some(committed) = checkpoint(&publication, &status, &cards)? {
                        bind_map_publication(store, &publication, &committed)?;
                    }
                }
                if status.state != MapWorkState::Pending
                    || (before.remaining_ms == status.remaining_ms
                        && before.pending == status.pending)
                {
                    return Ok(serde_json::to_value(map_work_status(store, &publication)?)?);
                }
            }
        }
        MapCommand::PauseMapWork => {
            pause_maps(store)?;
            Ok(json!({"state":"paused"}))
        }
    }
}

fn usage(packs: &[InstalledPack]) -> Result<Value> {
    let mut installed_bytes = 0u64;
    for pack in packs {
        installed_bytes += pack.manifest.files.iter().map(|f| f.bytes).sum::<u64>()
            + std::fs::metadata(pack.directory.join("index.sqlite3"))?.len();
    }
    Ok(
        json!({"installed_bytes":installed_bytes,"soft_limit_bytes":12u64*1024*1024*1024,
        "over_soft_limit":installed_bytes>12u64*1024*1024*1024,"removal":"explicit_whole_pack"}),
    )
}
