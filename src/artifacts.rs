//! Immutable files are staged before committing a database publication pointer.
//! Mutable export paths are conveniences, refreshed only after that commit.
use crate::store::atomic_write;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{io::Write, path::Path};

pub(crate) fn stage(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .context("Publication artifact has no parent")?;
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => std::fs::File::open(parent)?.sync_all()?,
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                std::fs::read(path)? == bytes,
                "Saved publication artifact has changed: {}",
                path.display()
            );
        }
        Err(error) => return Err(error.error.into()),
    }
    Ok(())
}

pub(crate) fn refresh_alias(path: &Path, body: &str, manifest: &Value) -> Result<()> {
    atomic_write(path, body.as_bytes())?;
    atomic_write(
        &path.with_extension("manifest.json"),
        &serde_json::to_vec_pretty(manifest)?,
    )
}
