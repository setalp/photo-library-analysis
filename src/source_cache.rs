//! Bounded verified local source cache. Shared file locks protect active readers
//! from eviction, including the desktop inspector in another process.
use crate::{
    model::Asset,
    store::{Store, atomic_write},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
const CAP: u64 = 512 * 1024 * 1024;
pub enum SourceFile {
    Temporary(tempfile::NamedTempFile),
    Cached { path: PathBuf, _reader: File },
}
impl SourceFile {
    pub fn path(&self) -> &Path {
        match self {
            Self::Temporary(f) => f.path(),
            Self::Cached { path, .. } => path,
        }
    }
}
fn signature(path: &Path) -> Result<Value> {
    let m = fs::metadata(path).map_err(|e| {
        crate::inventory::SourceAccess(format!(
            "Selected archive is unavailable; reconnect the original drive and resume: {e}"
        ))
    })?;
    Ok(
        json!({"bytes":m.len(),"modified_ns":m.modified()?.duration_since(UNIX_EPOCH)?.as_nanos().to_string()}),
    )
}
fn file(store: &Store, a: &Asset) -> Result<PathBuf> {
    ensure!(
        a.id.len() == 65
            && a.id.starts_with('A')
            && a.id[1..].chars().all(|c| c.is_ascii_hexdigit()),
        "Invalid cached source identity"
    );
    let ext = Path::new(&a.copies.first().context("Missing original")?.member)
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("bin");
    ensure!(
        ext.len() <= 12 && ext.chars().all(|c| c.is_ascii_alphanumeric()),
        "Invalid source extension"
    );
    Ok(store
        .root
        .join("source-cache")
        .join(format!("{}.{}", a.id, ext)))
}
pub fn get(store: &Store, a: &Asset) -> Result<Option<SourceFile>> {
    if !crate::execution::enabled(store)? {
        return Ok(None);
    }
    get_inner(store, a, true)
}

/// Historical access validates the saved content digest without decoding any
/// execution policy or depending on the current archive's modification time.
pub fn get_saved(store: &Store, a: &Asset) -> Result<Option<SourceFile>> {
    get_inner(store, a, false)
}

fn get_inner(store: &Store, a: &Asset, check_archive: bool) -> Result<Option<SourceFile>> {
    let path = file(store, a)?;
    // Pair the path lookup and reader lock with replacement/eviction. Otherwise
    // an opened descriptor could refer to an unlinked inode by the time it locks.
    let Ok(mutex) = File::open(path.parent().unwrap().join("cache.lock")) else {
        return Ok(None);
    };
    mutex.lock_shared()?;
    let manifest = path.with_extension("cache.json");
    let Some(saved) = fs::read(&manifest)
        .ok()
        .and_then(|x| serde_json::from_slice::<Value>(&x).ok())
    else {
        return Ok(None);
    };
    if check_archive {
        match signature(Path::new(&a.copies[0].archive)) {
        Ok(current) if current==saved["archive_stat"] => {},
        Ok(_) => return Err(crate::inventory::SourceAccess("Archive changed after source caching; restore the original selected archive and resume".into()).into()),
        Err(error) if crate::execution::unattended(store)? && crate::inventory::source_access(&error) => {},
        Err(error) => return Err(error),
    }
    }
    let Ok(mut reader) = File::open(&path) else {
        return Ok(None);
    };
    reader.lock_shared()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 128 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    if format!("{:x}", hasher.finalize()) != a.id[1..] {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = reader.metadata()?;
        let current = fs::metadata(&path)?;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return Ok(None);
        }
    }
    Ok(Some(SourceFile::Cached {
        path,
        _reader: reader,
    }))
}
pub fn put(store: &Store, a: &Asset, temp: tempfile::NamedTempFile) -> Result<SourceFile> {
    if !crate::execution::enabled(store)? || temp.as_file().metadata()?.len() > CAP / 2 {
        return Ok(SourceFile::Temporary(temp));
    }
    let path = file(store, a)?;
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mutex = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("cache.lock"))?;
    if mutex.try_lock().is_err() {
        return Ok(SourceFile::Temporary(temp));
    }
    // A corrupt/orphaned cache entry is disposable, but never unlink a live reader.
    if path.exists() {
        let existing = File::open(&path)?;
        if existing.try_lock().is_err() {
            return Ok(SourceFile::Temporary(temp));
        }
        fs::remove_file(&path)?;
        let _ = fs::remove_file(path.with_extension("cache.json"));
    }
    let size = temp.as_file().metadata()?.len();
    let mut files = vec![];
    let mut total = 0;
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.path()
            .extension()
            .is_some_and(|x| x == "json" || x == "lock")
        {
            continue;
        }
        if let Ok(m) = e.metadata()
            && m.is_file()
        {
            total += m.len();
            files.push((m.modified().unwrap_or(UNIX_EPOCH), m.len(), e.path()));
        }
    }
    files.sort();
    for (_, n, p) in files {
        if total + size <= CAP {
            break;
        }
        if let Ok(f) = File::open(&p)
            && f.try_lock().is_ok()
        {
            let _ = fs::remove_file(&p);
            let _ = fs::remove_file(p.with_extension("cache.json"));
            total = total.saturating_sub(n);
        }
    }
    if total + size > CAP || crate::preflight::available_bytes(dir)? < size + 256 * 1024 * 1024 {
        return Ok(SourceFile::Temporary(temp));
    }
    // Another reader may already hold this exact content. Never replace its path.
    if path.exists() {
        return Ok(SourceFile::Temporary(temp));
    }
    let stat = match signature(Path::new(&a.copies[0].archive)) {
        Ok(stat) => stat,
        Err(error)
            if crate::execution::unattended(store)? && crate::inventory::source_access(&error) =>
        {
            return Ok(SourceFile::Temporary(temp));
        }
        Err(error) => return Err(error),
    };
    let persisted = temp.persist_noclobber(&path).map_err(|e| e.error)?;
    persisted.lock_shared()?;
    atomic_write(
        &path.with_extension("cache.json"),
        &serde_json::to_vec(
            &json!({"source":a.id,"archive_stat":stat,"bytes":size,"content_sha256":&a.id[1..]}),
        )?,
    )?;
    Ok(SourceFile::Cached {
        path,
        _reader: persisted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Metadata, Occurrence, digest};
    use std::{io::Write, sync::mpsc, time::Duration};

    #[test]
    fn cache_lookup_waits_for_replacement_and_protects_the_replacement_inode() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        crate::execution::initialize(&store, None).unwrap();
        let content = b"cache locking fixture";
        let archive = root.path().join("archive.zip");
        fs::write(&archive, content).unwrap();
        let asset = Asset {
            id: format!("A{}", digest(content)),
            kind: "still".into(),
            copies: vec![Occurrence {
                archive: archive.display().to_string(),
                member: "fixture.jpg".into(),
                index: 0,
                bytes: content.len() as u64,
            }],
            metadata: Metadata::default(),
            capture_day: None,
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "fixture".into(),
        };
        let mut temp = tempfile::NamedTempFile::new_in(root.path()).unwrap();
        temp.write_all(content).unwrap();
        let cached = put(&store, &asset, temp).unwrap();
        let path = cached.path().to_path_buf();
        drop(cached);
        let mutex = File::open(path.parent().unwrap().join("cache.lock")).unwrap();
        mutex.lock().unwrap();
        let old = File::open(&path).unwrap();
        old.lock().unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let reader_root = root.path().to_path_buf();
        let handle = std::thread::spawn(move || {
            let reader = Store::open_live(&reader_root).unwrap();
            started_tx.send(()).unwrap();
            done_tx
                .send(get(&reader, &asset).unwrap().unwrap())
                .unwrap();
        });
        started_rx.recv().unwrap();
        // The replacer owns cache.lock across unlink and publication, as put does.
        fs::remove_file(&path).unwrap();
        fs::write(&path, content).unwrap();
        old.unlock().unwrap();
        assert!(
            matches!(
                done_rx.recv_timeout(Duration::from_millis(250)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "lookup escaped the replacement lock"
        );
        mutex.unlock().unwrap();
        let reader = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        handle.join().unwrap();
        let replacement = File::open(reader.path()).unwrap();
        assert!(
            replacement.try_lock().is_err(),
            "reader protected an obsolete inode"
        );
        assert_eq!(fs::read(reader.path()).unwrap(), content);
        drop(reader);
        replacement.try_lock().unwrap();
    }
}
