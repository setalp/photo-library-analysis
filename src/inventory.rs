use crate::{
    metadata,
    model::{Asset, Coverage, FORMAT, Inventory, Metadata, Occurrence, Progress, digest, kind},
    store::Store,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Instant, UNIX_EPOCH},
};

#[derive(Debug)]
pub(crate) struct SourceAccess(pub String);
impl std::fmt::Display for SourceAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for SourceAccess {}
pub(crate) fn source_access(error: &anyhow::Error) -> bool {
    error.downcast_ref::<SourceAccess>().is_some()
}
pub(crate) fn open_archive(path: &Path) -> Result<File> {
    File::open(path).context(SourceAccess(
        "Selected archive is unavailable; reconnect the original drive to resume".into(),
    ))
}
/// Input preparation did not reach a worker. Preserve its attempt for reconnect.
pub(crate) fn defer_source(store: &Store, table: &str, id: &str) -> Result<()> {
    let key = match table {
        "visual_jobs" => "id",
        "observations" => "request_id",
        _ => anyhow::bail!("Invalid source checkpoint table"),
    };
    store.write(|tx| Ok(tx.execute(&format!("UPDATE {table} SET status=CASE WHEN attempts>1 THEN 'failed' ELSE 'queued' END,attempts=max(attempts-1,0) WHERE {key}=?"),[id])?))?;
    Ok(())
}

pub(crate) fn fingerprint(path: &Path) -> Result<String> {
    let file = open_archive(path)?;
    let m = file
        .metadata()
        .context(SourceAccess("Selected archive is unavailable".into()))?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut entries = Vec::new();
    for i in 0..archive.len() {
        let f = archive.by_index_raw(i)?;
        entries.push((
            f.name().to_string(),
            f.size(),
            f.compressed_size(),
            f.crc32(),
        ));
    }
    Ok(digest(&serde_json::to_vec(&(
        m.len(),
        m.modified()?.duration_since(UNIX_EPOCH)?.as_nanos(),
        entries,
    ))?))
}

pub fn enable_photo_only(store: &Store) -> Result<()> {
    if store.get("import_media_policy")?.is_some() {
        return Ok(());
    }
    let archives: i64 = store
        .db
        .query_row("SELECT count(*) FROM archives", [], |r| r.get(0))?;
    if archives == 0 && store.get("inventory")?.is_none() {
        store.write(|tx| tx.set("import_media_policy", "photos-only-1"))?;
    }
    Ok(())
}
pub(crate) fn photo_only_kind(path: &str) -> &'static str {
    if matches!(
        path.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "webm" | "mts" | "m2ts" | "mpeg" | "mpg" | "wmv" | "flv" | "3g2" | "vob" | "mpe" | "ts"
    ) {
        "video"
    } else {
        kind(path)
    }
}
fn video_sidecar(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.strip_suffix(".supplemental-metadata.json")
        .or_else(|| path.strip_suffix(".json"))
        .is_some_and(|p| {
            // Takeout may append a numeric collision suffix after the extension.
            let p = p
                .strip_suffix(')')
                .and_then(|s| s.rsplit_once('('))
                .filter(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                .map_or(p, |(base, _)| base);
            photo_only_kind(p) == "video"
        })
}

pub fn import(
    store: &mut Store,
    paths: &[PathBuf],
    mut native: Option<&mut Worker>,
    max_entries: Option<usize>,
    mut progress: impl FnMut(Progress),
) -> Result<Inventory> {
    let started = Instant::now();
    let photos_only = store.get("import_media_policy")?.as_deref() == Some("photos-only-1");
    let unattended = crate::execution::unattended(store)?;
    let mut native_enabled = store.get("native_metadata_fallback")?.is_none();
    let mut native_restart_used = false;
    let extractor = native
        .as_ref()
        .map(|w| format!("rust-exif-v1+{}", w.version))
        .unwrap_or_else(|| "rust-exif-v1".into());
    if let Some(previous) = store.get("extractor")? {
        ensure!(
            previous == extractor,
            "Metadata extractor changed; use a fresh run rather than mixing versions"
        );
    } else {
        store.write(|tx| tx.set("extractor", &extractor))?;
    }
    let mut paths: Vec<PathBuf> = if paths.is_empty() {
        store
            .db
            .prepare("SELECT path FROM archives ORDER BY path")?
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|r| r.map(PathBuf::from))
            .collect::<std::result::Result<_, _>>()?
    } else {
        paths
            .iter()
            .map(|path| match fs::canonicalize(path) {
                Ok(path) => Ok(path),
                Err(_) if unattended => Ok(path.clone()),
                Err(error) => Err(error).context(SourceAccess(
                    "Selected archive is unavailable; reconnect the original drive to resume"
                        .into(),
                )),
            })
            .collect::<Result<_>>()?
    };
    paths.sort();
    paths.dedup();
    ensure!(
        !paths.is_empty(),
        "Supply Takeout ZIP archives on the first import"
    );
    let known: BTreeSet<String> = store
        .db
        .prepare("SELECT path FROM archives")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let supplied: BTreeSet<_> = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    ensure!(
        known.is_subset(&supplied),
        "Supply the complete original archive set when adding parts"
    );
    let mut unavailable = BTreeSet::new();
    for (listed, path) in paths.iter().enumerate() {
        // Listing a large ZIP's directory from an external drive takes a
        // while; report each archive so the first minutes are not silent.
        progress(Progress {
            stage: "Reading archive directories".into(),
            completed: listed,
            total: paths.len(),
            reused: 0,
            failed: 0,
            elapsed_seconds: started.elapsed().as_secs_f64(),
        });
        let path_text = path.to_string_lossy().into_owned();
        let id = digest(path_text.as_bytes());
        let signature = match fingerprint(path) {
            Ok(value) => value,
            Err(error) if unattended && source_access(&error) => {
                unavailable.insert(path.clone());
                continue;
            }
            Err(error) => return Err(error),
        };
        let old: Option<String> = store
            .db
            .query_row("SELECT fingerprint FROM archives WHERE id=?", [&id], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(old) = old {
            ensure!(
                old == signature,
                "Archive changed since snapshot; use a fresh workspace: {}",
                path.display()
            );
            continue;
        }
        ensure!(
            store.get("candidates")?.is_none(),
            "Cannot add archives after candidate freeze; use a new run"
        );
        let file = match open_archive(path) {
            Ok(file) => file,
            Err(error) if unattended && source_access(&error) => {
                unavailable.insert(path.clone());
                continue;
            }
            Err(error) => return Err(error),
        };
        let mut zip = zip::ZipArchive::new(file)?;
        let tx = store.edit()?;
        tx.execute(
            "INSERT INTO archives VALUES(?,?,?)",
            params![id, path_text, signature],
        )?;
        for idx in 0..zip.len() {
            let f = zip.by_index_raw(idx)?;
            let category = if photos_only {
                photo_only_kind(f.name())
            } else {
                kind(f.name())
            };
            tx.execute("INSERT INTO entries(archive,idx,member,kind,bytes,crc,status) VALUES(?,?,?,?,?,?,?)",
                params![id,idx as i64,f.name(),category,i64::try_from(f.size())?,f.crc32(),if photos_only && (category=="video" || category=="other" || video_sidecar(f.name())) {"skipped"} else if category=="directory" {"done"} else {"queued"}])?;
        }
        tx.commit()?;
    }
    progress(Progress {
        stage: "Reading archive directories".into(),
        completed: paths.len(),
        total: paths.len(),
        reused: known.len(),
        failed: unavailable.len(),
        elapsed_seconds: started.elapsed().as_secs_f64(),
    });
    let total: usize = store.db.query_row(
        "SELECT count(*) FROM entries WHERE kind<>'directory' AND status<>'skipped'",
        [],
        |r| r.get::<_, i64>(0),
    )? as usize;
    let reused: usize = store.db.query_row(
        "SELECT count(*) FROM entries WHERE kind<>'directory' AND status='done'",
        [],
        |r| r.get::<_, i64>(0),
    )? as usize;
    let mut failed: usize = store.db.query_row(
        "SELECT count(*) FROM entries WHERE kind<>'directory' AND status='failed'",
        [],
        |r| r.get::<_, i64>(0),
    )? as usize;
    let mut completed = reused + failed;
    let mut processed = 0;
    'archives: for path in &paths {
        if unavailable.contains(path) {
            continue;
        }
        let id = digest(path.to_string_lossy().as_bytes());
        let file = match open_archive(path) {
            Ok(file) => file,
            Err(error) if unattended && source_access(&error) => {
                unavailable.insert(path.clone());
                continue;
            }
            Err(error) => return Err(error),
        };
        let mut zip = zip::ZipArchive::new(file)?;
        let pending:Vec<(usize,String,String,u64)>=store.db.prepare("SELECT idx,member,kind,bytes FROM entries WHERE archive=? AND status='queued' ORDER BY idx")?
            .query_map([&id],|r|Ok((r.get::<_,i64>(0)? as usize,r.get(1)?,r.get(2)?,r.get::<_,i64>(3)? as u64)))?.collect::<std::result::Result<_,_>>()?;
        for (idx, name, category, size) in pending {
            if max_entries.is_some_and(|max| processed >= max) {
                break 'archives;
            }
            let scanned: Result<(String, Value)> = (|| {
                let mut entry = zip.by_index(idx)?;
                if category == "sidecar" {
                    let mut bytes = Vec::new();
                    (&mut entry)
                        .take(4 * 1024 * 1024 + 1)
                        .read_to_end(&mut bytes)?;
                    ensure!(
                        bytes.len() <= 4 * 1024 * 1024,
                        "Sidecar exceeds the 4 MiB metadata limit"
                    );
                    ensure!(bytes.len() as u64 == size, "Sidecar length mismatch");
                    let value: Value =
                        serde_json::from_slice(&bytes).context("Malformed JSON sidecar")?;
                    return Ok((digest(&bytes), value));
                }
                let mut hasher = Sha256::new();
                let extension = name.rsplit('.').next().unwrap_or("bin");
                let extension = if extension.len() <= 12
                    && extension.chars().all(|c| c.is_ascii_alphanumeric())
                {
                    extension
                } else {
                    "bin"
                };
                let mut temp = tempfile::Builder::new()
                    .suffix(&format!(".{extension}"))
                    .tempfile_in(&store.root)?;
                let mut buffer = [0u8; 128 * 1024];
                let mut read = 0u64;
                loop {
                    let n = entry.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    read += n as u64;
                    ensure!(read <= size, "Entry exceeds declared size");
                    hasher.update(&buffer[..n]);
                    if category == "still" || category == "video" {
                        temp.write_all(&buffer[..n])?;
                    }
                }
                ensure!(read == size, "Entry length mismatch");
                let mut meta = if category == "still" || category == "video" {
                    metadata::embedded(temp.path(), &category)
                } else {
                    Metadata::default()
                };
                if (category == "still" || category == "video")
                    && native_enabled
                    && let Some(worker) = native.as_deref_mut()
                {
                    let additional = worker
                        .request(
                            &json!({"operation":"metadata","path":temp.path(),"kind":category}),
                            60,
                        )
                        .and_then(|value| Ok(serde_json::from_value::<Metadata>(value)?));
                    match additional {
                        Ok(extra) => {
                            native_restart_used = false;
                            if category == "video" {
                                meta.warnings.clear();
                            }
                            meta.values.extend(extra.values);
                            meta.warnings.extend(extra.warnings);
                            meta.extraction = format!("rust-exif-v1+{}", worker.version);
                        }
                        Err(e) => {
                            if !worker.is_alive()? {
                                if !unattended {
                                    return Err(crate::worker::stopped(&format!(
                                        "Native metadata worker stopped: {e}"
                                    )));
                                }
                                if native_restart_used
                                    || worker.restart(std::time::Duration::from_secs(10)).is_err()
                                {
                                    native_enabled = false;
                                    store.write(|tx| tx.set("native_metadata_fallback","Used embedded metadata and sidecars after the native metadata worker stopped"))?;
                                }
                                native_restart_used = true;
                            } else if !unattended && !e.is::<crate::worker::WorkerReported>() {
                                return Err(e);
                            }
                            meta.warnings.push(format!("Native extraction failed: {e}"));
                        }
                    }
                }
                Ok((
                    format!("{:x}", hasher.finalize()),
                    serde_json::to_value(meta)?,
                ))
            })();
            match scanned {
                Ok((hash, meta)) => {
                    store.write(|tx| Ok(tx.execute("UPDATE entries SET status='done',digest=?,metadata=? WHERE archive=? AND idx=?",params![hash,serde_json::to_string(&meta)?,id,idx as i64])?))?;
                }
                Err(e) => {
                    // A vanished archive is a source-access problem, never a per-entry failure.
                    if fs::metadata(path).is_err() {
                        if unattended {
                            unavailable.insert(path.clone());
                            continue 'archives;
                        }
                        return Err(SourceAccess("Selected archive is unavailable; reconnect the original drive and resume".into()).into());
                    }
                    if e.downcast_ref::<crate::worker::TransportFailure>()
                        .is_some()
                    {
                        return Err(e);
                    }
                    failed += 1;
                    store.write(|tx| {
                        Ok(tx.execute(
                            "UPDATE entries SET status='failed',error=? WHERE archive=? AND idx=?",
                            params![format!("{e:#}"), id, idx as i64],
                        )?)
                    })?;
                }
            }
            completed += 1;
            processed += 1;
            progress(Progress {
                stage: "inventory".into(),
                completed,
                total,
                reused,
                failed,
                elapsed_seconds: started.elapsed().as_secs_f64(),
            });
        }
    }
    // Detect normal source changes during the import before publishing a snapshot.
    for path in &paths {
        if unavailable.contains(path) {
            continue;
        }
        let id = digest(path.to_string_lossy().as_bytes());
        let original: String =
            store
                .db
                .query_row("SELECT fingerprint FROM archives WHERE id=?", [id], |r| {
                    r.get(0)
                })?;
        match fingerprint(path) {
            Ok(current) => ensure!(current == original, "Archive changed during inventory"),
            Err(error) if unattended && source_access(&error) => {
                unavailable.insert(path.clone());
            }
            Err(error) => return Err(error),
        }
    }
    if unattended && !unavailable.is_empty() && max_entries.is_none() {
        let photos: i64 = store.db.query_row(
            "SELECT count(*) FROM entries WHERE kind='still' AND status='done'",
            [],
            |r| r.get(0),
        )?;
        if photos == 0 {
            return Err(SourceAccess(
                "Selected archives became unavailable before any photos could be read".into(),
            )
            .into());
        }
        let tx = store.edit()?;
        let mut missing = vec![];
        for path in unavailable {
            let path = path.to_string_lossy();
            let id = digest(path.as_bytes());
            let failed=tx.execute("UPDATE entries SET status='failed',error='Selected archive became unavailable during import' WHERE archive=? AND status='queued'",[&id])?;
            let indexed: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM archives WHERE id=?)",
                [&id],
                |r| r.get(0),
            )?;
            if failed > 0 || !indexed {
                missing.push(path.into_owned());
            }
        }
        tx.set(
            "unavailable_archive_parts",
            &serde_json::to_string(&missing)?,
        )?;
        tx.commit()?;
    }
    let inventory = assemble(store)?;
    if processed == 0 || failed != inventory.coverage.failed_entries {
        progress(Progress {
            stage: "inventory".into(),
            completed: total.saturating_sub(inventory.coverage.queued_entries),
            total,
            reused,
            failed: inventory.coverage.failed_entries,
            elapsed_seconds: started.elapsed().as_secs_f64(),
        });
    }
    let tx = store.edit()?;
    tx.save_inventory(&inventory)?;
    tx.commit()?;
    Ok(inventory)
}

use rusqlite::OptionalExtension;

/// The media path a Takeout sidecar describes and its duplicate counter.
/// Handles `.json`, `.supplemental-metadata.json` and Google's truncations of
/// that suffix (`.supplemental-met.json`, `.suppl.json`), with the counter
/// either before `.json` or after the media extension.
pub(crate) fn sidecar_target(path: &str) -> (String, Option<String>) {
    let mut stem = path.strip_suffix(".json").unwrap_or(path);
    let mut counter = None;
    if let Some(open) = stem.rfind('(')
        && let Some(digits) = stem[open + 1..].strip_suffix(')')
        && !digits.is_empty()
        && digits.bytes().all(|c| c.is_ascii_digit())
    {
        counter = Some(digits.to_string());
        stem = &stem[..open];
    }
    if let Some((head, tail)) = stem.rsplit_once('.')
        && !tail.is_empty()
        && !tail.contains('/')
        && "supplemental-metadata".starts_with(tail)
    {
        stem = head;
    }
    (stem.to_string(), counter)
}

/// `IMG_1.jpg` with counter 1 is `IMG_1(1).jpg`.
fn numbered(path: &str, counter: &str) -> String {
    let (folder, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
    let named = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}({counter}).{ext}"),
        _ => format!("{name}({counter})"),
    };
    if folder.is_empty() {
        named
    } else {
        format!("{folder}/{named}")
    }
}

fn assemble(store: &Store) -> Result<Inventory> {
    let mut coverage = Coverage {
        archive_count: store
            .db
            .query_row("SELECT count(*) FROM archives", [], |r| r.get::<_, i64>(0))?
            as usize,
        ..Default::default()
    };
    let mut assets = BTreeMap::<String, Asset>::new();
    let mut by_path = BTreeMap::<String, BTreeSet<String>>::new();
    let mut sidecars = Vec::<(String, String, Value)>::new();
    let mut issues = Vec::new();
    let mut stmt=store.db.prepare("SELECT a.path,e.idx,e.member,e.kind,e.bytes,e.status,e.digest,e.metadata,e.error FROM entries e JOIN archives a ON a.id=e.archive ORDER BY a.path,e.idx")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let archive: String = row.get(0)?;
        let index = row.get::<_, i64>(1)? as usize;
        let member: String = row.get(2)?;
        let category: String = row.get(3)?;
        let size = row.get::<_, i64>(4)? as u64;
        let status: String = row.get(5)?;
        coverage.entries += 1;
        match category.as_str() {
            "directory" => coverage.directories += 1,
            "still" | "video" => coverage.media_occurrences += 1,
            "sidecar" => coverage.sidecars += 1,
            _ => coverage.other_entries += 1,
        }
        if status == "skipped" {
            if category == "video" {
                coverage.skipped_videos += 1;
                coverage.skipped_video_bytes += size as usize;
            } else if category == "sidecar" {
                coverage.skipped_video_sidecars += 1;
            } else if category == "other" {
                coverage.skipped_unsupported_entries += 1;
                coverage.skipped_unsupported_bytes += size as usize;
                let ext = Path::new(&member)
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("(no extension)")
                    .to_ascii_lowercase();
                *coverage.skipped_unsupported_types.entry(ext).or_default() += 1;
            }
            continue;
        }
        if status == "queued" {
            coverage.queued_entries += 1;
            continue;
        }
        if status == "failed" {
            coverage.failed_entries += 1;
            issues.push(format!("{member}: {}", row.get::<_, String>(8)?));
            continue;
        }
        if category == "directory" || category == "other" {
            continue;
        }
        let raw: String = row.get(7)?;
        if category == "sidecar" {
            sidecars.push((archive, member, serde_json::from_str(&raw)?));
            continue;
        }
        let hash: String = row.get(6)?;
        let id = format!("A{hash}");
        by_path
            .entry(member.clone())
            .or_default()
            .insert(id.clone());
        let meta: Metadata = serde_json::from_str(&raw)?;
        let asset = assets.entry(id.clone()).or_insert_with(|| Asset {
            id,
            kind: category,
            copies: Vec::new(),
            metadata: Metadata::default(),
            capture_day: None,
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "unknown".into(),
        });
        asset.copies.push(Occurrence {
            archive,
            member,
            index,
            bytes: size,
        });
        if asset.metadata.extraction.is_empty() {
            asset.metadata = meta;
        }
    }
    for (archive, path, value) in sidecars {
        // Exact sibling names take priority; never join globally by a basename.
        // A duplicate counter (`IMG_1.jpg(1).json`) names the numbered copy
        // `IMG_1(1).jpg`, never the original its title still names.
        let (base, counter) = sidecar_target(&path);
        let folder = path
            .rsplit_once('/')
            .map(|(d, _)| format!("{d}/"))
            .unwrap_or_default();
        let title = value["title"].as_str();
        let exact = match &counter {
            Some(n) => by_path
                .get(&numbered(&base, n))
                .or_else(|| by_path.get(path.strip_suffix(".json").unwrap_or(&path))),
            None => by_path.get(&base),
        };
        let titled = title.and_then(|t| {
            if t.contains('/') || t.contains('\\') {
                None
            } else {
                let name = match &counter {
                    Some(n) => numbered(t, n),
                    None => t.to_string(),
                };
                by_path.get(&format!("{folder}{name}"))
            }
        });
        let matches = match (exact, titled) {
            (Some(a), Some(b)) if a != b => {
                coverage.ambiguous_sidecars += 1;
                issues.push(format!("Ambiguous sidecar: {path}"));
                continue;
            }
            (Some(a), _) | (_, Some(a)) => a,
            _ => {
                coverage.unmatched_sidecars += 1;
                continue;
            }
        };
        if matches.len() != 1 {
            coverage.ambiguous_sidecars += 1;
            issues.push(format!("Ambiguous sidecar: {path}"));
            continue;
        }
        let asset = assets.get_mut(matches.first().unwrap()).unwrap();
        let source = format!("takeout:{archive}:{path}");
        let meta = metadata::sidecar(&value, &source);
        asset.metadata.values.extend(meta.values);
        asset.metadata.warnings.extend(meta.warnings);
        coverage.matched_sidecars += 1;
    }
    for asset in assets.values_mut() {
        let mut albums = std::collections::BTreeSet::new();
        for copy in &asset.copies {
            if let Some(album) = metadata::album(&copy.member)
                && albums.insert(album.clone())
            {
                asset.metadata.values.push(crate::model::EvidenceValue {
                    source: format!("takeout-path:{}:{}", copy.archive, copy.member),
                    field: "album".into(),
                    value: serde_json::json!(album),
                });
            }
        }
    }
    let library_offset = metadata::library_offset_minutes(assets.values());
    for asset in assets.values_mut() {
        metadata::resolve_with(asset, library_offset);
    }
    metadata::clear_placeholder_dates(assets.values_mut());
    for asset in assets.values_mut() {
        if asset.kind == "still" {
            coverage.unique_stills += 1;
        } else {
            coverage.unique_videos += 1;
        }
        coverage.duplicate_copies += asset.copies.len().saturating_sub(1);
        coverage.dated_assets += usize::from(asset.capture_day.is_some());
        coverage.gps_assets += usize::from(asset.gps.is_some());
        coverage.conflicting_dates += usize::from(asset.date_conflict);
        coverage.conflicting_gps += usize::from(asset.gps_conflict);
        coverage.extraction_warnings += asset.metadata.warnings.len();
    }
    let mut inventory = Inventory {
        format: FORMAT.into(),
        run_id: store.run_id.clone(),
        snapshot: String::new(),
        complete: coverage.queued_entries == 0,
        coverage,
        assets: assets.into_values().collect(),
        issues,
    };
    inventory.snapshot = digest(&serde_json::to_vec(&inventory)?);
    Ok(inventory)
}

pub fn extract(store: &Store, asset: &Asset) -> Result<crate::source_cache::SourceFile> {
    let unattended = crate::execution::unattended(store)?;
    match crate::source_cache::get(store, asset) {
        Ok(Some(file)) => return Ok(file),
        Ok(None) => {}
        Err(error) if unattended && source_access(&error) => {}
        Err(error) => return Err(error),
    }
    let copy = asset.copies.first().context("Asset has no original")?;
    let first = extract_copy(store, asset, copy);
    if unattended && first.as_ref().is_err_and(source_access) {
        for copy in asset.copies.iter().skip(1) {
            if let Ok(file) = extract_copy(store, asset, copy) {
                return Ok(file);
            }
        }
    }
    first
}

fn extract_copy(
    store: &Store,
    asset: &Asset,
    copy: &Occurrence,
) -> Result<crate::source_cache::SourceFile> {
    let temp = extract_verified_copy(store, asset, copy)?;
    crate::source_cache::put(store, asset, temp)
}

/// Publication source access is independent of current exclusions, run-policy
/// support and inference pins. Only a byte-identical saved occurrence is usable.
pub fn extract_saved(store: &Store, asset: &Asset) -> Result<crate::source_cache::SourceFile> {
    if let Some(file) = crate::source_cache::get_saved(store, asset)? {
        return Ok(file);
    }
    let mut error = None;
    let locator: Option<Occurrence> =
        store.get_json(&format!("saved-source-locator/{}", asset.id))?;
    for copy in locator.iter().chain(&asset.copies) {
        match extract_verified_copy(store, asset, copy) {
            Ok(file) => return Ok(crate::source_cache::SourceFile::Temporary(file)),
            Err(e) => error = Some(e),
        }
    }
    Err(error.unwrap_or_else(|| anyhow::anyhow!("Saved source has no original occurrence")))
}

/// A locator is live availability metadata. It neither changes the saved source
/// record nor accepts a similar filename/content hash.
pub fn locate_saved(store: &Store, asset: &Asset, archive: &Path) -> Result<()> {
    let archive = archive.canonicalize()?;
    let mut last_error = None;
    for saved in &asset.copies {
        let mut copy = saved.clone();
        copy.archive = archive.to_string_lossy().into_owned();
        match extract_verified_copy(store, asset, &copy) {
            Ok(_) => {
                return store.write(|tx| {
                    tx.set(
                        &format!("saved-source-locator/{}", asset.id),
                        &serde_json::to_string(&copy)?,
                    )
                });
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Saved source has no original occurrence")))
}

fn extract_verified_copy(
    store: &Store,
    asset: &Asset,
    copy: &Occurrence,
) -> Result<tempfile::NamedTempFile> {
    let archive_file = open_archive(Path::new(&copy.archive))?;
    let mut archive = zip::ZipArchive::new(archive_file)?;
    let mut entry = archive.by_index(copy.index)?;
    if entry.name() != copy.member {
        return Err(SourceAccess(
            "Archive membership changed; restore the original selected archive and resume".into(),
        )
        .into());
    }
    let suffix = Path::new(&copy.member)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("bin");
    let mut temp = tempfile::Builder::new()
        .suffix(&format!(".{suffix}"))
        .tempfile_in(&store.root)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 128 * 1024];
    let mut bytes = 0;
    loop {
        let n = entry.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        ensure!(bytes <= copy.bytes, "Original grew");
        hasher.update(&buffer[..n]);
        temp.write_all(&buffer[..n])?;
    }
    if format!("A{:x}", hasher.finalize()) != asset.id {
        return Err(SourceAccess("Original bytes no longer match the frozen asset; restore the selected archive and resume".into()).into());
    }
    ensure!(bytes == copy.bytes, "Original source size changed");
    Ok(temp)
}
