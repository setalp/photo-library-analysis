use super::{Coordinate, GeoBounds, Geometry, PACK_SCHEMA, Viewport};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

pub const MAX_PACK_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const PLACE_RESOLUTION_VERSION: &str = "place-resolution-v3";
const MAX_FEATURE_BYTES: usize = 2 * 1024 * 1024;
const MAX_RENDER_FEATURES: usize = 20_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PackFile {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub role: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PackSource {
    pub url: String,
    pub release: String,
    pub sha256: String,
    pub license: String,
    pub attribution: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PackManifest {
    pub schema_version: String,
    pub pack_id: String,
    pub revision: String,
    pub producer: String,
    pub coverage: GeoBounds,
    pub feature_coverage: BTreeMap<String, String>,
    pub sources: Vec<PackSource>,
    pub files: Vec<PackFile>,
    pub font_postscript_name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FeatureKind {
    Street,
    Building,
    Water,
    Park,
    Neighborhood,
    Campus,
    Place,
    Address,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MapFeature {
    pub id: String,
    pub kind: FeatureKind,
    pub names: BTreeMap<String, String>,
    pub geometry: Geometry,
}
impl MapFeature {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty() && self.id.len() <= 256,
            "Invalid map feature ID"
        );
        ensure!(
            self.names.len() <= 32
                && self.names.iter().all(|(k, v)| k.len() <= 32
                    && !v.is_empty()
                    && v.len() <= 512
                    && !v.chars().any(char::is_control)),
            "Invalid feature names"
        );
        self.geometry.validate()
    }
    pub fn name(&self) -> Option<&str> {
        self.names
            .get("name:en")
            .or_else(|| self.names.get("name"))
            .or_else(|| self.names.values().next())
            .map(String::as_str)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstalledPack {
    pub directory: PathBuf,
    pub manifest: PackManifest,
    pub manifest_hash: String,
    pub index_sha256: String,
}

pub fn sha256_file(path: &Path) -> Result<String> {
    sha256_until(path, None, None)
}
fn sha256_until(
    path: &Path,
    deadline: Option<std::time::Instant>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 128 * 1024];
    loop {
        ensure!(
            deadline.is_none_or(|d| std::time::Instant::now() < d),
            "Map verification deadline exceeded"
        );
        ensure!(
            cancelled.is_none_or(|c| !c.load(std::sync::atomic::Ordering::Relaxed)),
            "Map verification cancelled"
        );
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}
fn is_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn safe_path(root: &Path, value: &str) -> Result<PathBuf> {
    let relative = Path::new(value);
    ensure!(
        !relative.as_os_str().is_empty()
            && relative
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "Unsafe map pack path"
    );
    let mut result = root.to_path_buf();
    for part in relative.components() {
        result.push(part);
        if result.exists() {
            ensure!(
                !fs::symlink_metadata(&result)?.file_type().is_symlink(),
                "Map pack symlink rejected"
            );
        }
    }
    Ok(result)
}
fn validate_manifest(m: &PackManifest) -> Result<()> {
    ensure!(
        m.schema_version == PACK_SCHEMA,
        "Unsupported map pack schema"
    );
    ensure!(
        component(&m.pack_id) && component(&m.revision),
        "Invalid map pack identity"
    );
    m.coverage.validate()?;
    ensure!(
        !m.sources.is_empty() && m.sources.len() <= 16,
        "Missing map provenance"
    );
    for source in &m.sources {
        ensure!(
            is_digest(&source.sha256)
                && !source.release.is_empty()
                && !source.license.is_empty()
                && !source.attribution.is_empty(),
            "Incomplete map source provenance"
        );
    }
    ensure!(
        !m.font_postscript_name.is_empty() && m.font_postscript_name.len() <= 128,
        "Missing font identity"
    );
    ensure!(
        !m.files.is_empty() && m.files.len() <= 64,
        "Invalid pack files"
    );
    let mut paths = BTreeSet::new();
    let mut bytes = 0u64;
    for file in &m.files {
        safe_path(Path::new(""), &file.path)?;
        ensure!(
            !matches!(
                file.path.as_str(),
                "manifest.json" | "installed.json" | "index.sqlite3" | "install.lock"
            ),
            "Reserved map pack path"
        );
        ensure!(
            paths.insert(&file.path) && is_digest(&file.sha256),
            "Duplicate pack file or invalid digest"
        );
        ensure!(
            matches!(
                file.role.as_str(),
                "features" | "font" | "style" | "license"
            ),
            "Unsupported pack resource role"
        );
        let limit = match file.role.as_str() {
            "style" => 65_536,
            "font" => 32 * 1024 * 1024,
            "license" => 1024 * 1024,
            _ => MAX_PACK_BYTES,
        };
        ensure!(file.bytes <= limit, "Map resource exceeds its role limit");
        bytes = bytes
            .checked_add(file.bytes)
            .context("Pack byte overflow")?;
    }
    ensure!(bytes <= MAX_PACK_BYTES, "Pack exceeds 4 GiB expanded limit");
    for role in ["features", "style"] {
        ensure!(
            m.files.iter().filter(|f| f.role == role).count() == 1,
            "Pack requires one {role} file"
        );
    }
    for role in ["font", "license"] {
        ensure!(
            m.files.iter().any(|f| f.role == role),
            "Pack missing {role} resources"
        );
    }
    ensure!(
        m.files.iter().filter(|f| f.role == "font").count() <= 16,
        "Map pack has too many fonts"
    );
    Ok(())
}
pub(super) fn read_manifest(root: &Path) -> Result<PackManifest> {
    let path = safe_path(root, "manifest.json")?;
    ensure!(
        fs::metadata(&path)?.len() <= 256 * 1024,
        "Map manifest too large"
    );
    let m: PackManifest = super::stable_json(serde_json::from_slice(&fs::read(path)?)?)?;
    validate_manifest(&m)?;
    Ok(m)
}

/// Explicit local asset preparation only. No map API performs network requests.
pub fn install_pack(source: &Path, packs_root: &Path) -> Result<InstalledPack> {
    install_pack_impl(source, packs_root, None)
}

#[derive(Clone, Copy)]
struct InstallLimit<'a> {
    bytes: u64,
    deadline: Instant,
    cancelled: &'a AtomicBool,
}
fn check_install(limit: Option<InstallLimit<'_>>) -> Result<()> {
    if let Some(limit) = limit {
        ensure!(
            !limit.cancelled.load(Ordering::Relaxed),
            "Map installation cancelled"
        );
        ensure!(
            Instant::now() < limit.deadline,
            "Map installation deadline exceeded"
        );
    }
    Ok(())
}
pub fn install_pack_limited(
    source: &Path,
    packs_root: &Path,
    max_installed_bytes: u64,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<InstalledPack> {
    ensure!(
        max_installed_bytes <= MAX_PACK_BYTES,
        "Map installation limit exceeds pack ceiling"
    );
    install_pack_impl(
        source,
        packs_root,
        Some(InstallLimit {
            bytes: max_installed_bytes,
            deadline,
            cancelled,
        }),
    )
}
fn install_pack_impl(
    source: &Path,
    packs_root: &Path,
    limit: Option<InstallLimit<'_>>,
) -> Result<InstalledPack> {
    check_install(limit)?;
    ensure!(
        !fs::symlink_metadata(source)?.file_type().is_symlink(),
        "Pack root symlink rejected"
    );
    let manifest = read_manifest(source)?;
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    let resource_bytes = manifest.files.iter().map(|f| f.bytes).sum::<u64>();
    let index_budget = limit
        .map(|limit| {
            limit
                .bytes
                .checked_sub(resource_bytes + manifest_bytes.len() as u64 + 16 * 1024)
                .filter(|remaining| *remaining >= 64 * 1024)
                .context("Regional map installation exceeds its remaining storage allowance")
        })
        .transpose()?;
    let manifest_hash = crate::model::digest(&serde_json::to_vec(&manifest)?);
    fs::create_dir_all(packs_root)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(packs_root.join("install.lock"))?;
    lock_soon(|| lock.try_lock()).context("Map installation busy")?;
    let destination = packs_root.join(format!("{}-{}", manifest.pack_id, &manifest_hash[..24]));
    let mut repair_lease = None;
    if fs::symlink_metadata(&destination).is_ok() {
        ensure!(
            fs::symlink_metadata(&destination)?.file_type().is_dir(),
            "Managed map destination must be an ordinary directory"
        );
        if let Ok(installed) = open_pack_until(
            &destination,
            limit.map(|l| l.deadline),
            limit.map(|l| l.cancelled),
        ) {
            ensure!(
                installed.manifest_hash == manifest_hash,
                "Map generation directory collision"
            );
            if let Some(limit) = limit {
                ensure!(
                    resource_bytes
                        + manifest_bytes.len() as u64
                        + fs::metadata(destination.join("index.sqlite3"))?.len()
                        + fs::metadata(destination.join("installed.json"))?.len()
                        <= limit.bytes,
                    "Existing regional map exceeds storage allowance"
                );
            }
            return Ok(installed);
        }
        let known_manifest = read_manifest(&destination)
            .map(|m| crate::model::digest(&serde_json::to_vec(&m).unwrap()));
        let receipt_path = destination.join("installed.json");
        let known_receipt = fs::metadata(&receipt_path).is_ok_and(|m| m.len() <= 16 * 1024)
            && fs::read(&receipt_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .is_some_and(|v| v["manifest_hash"] == manifest_hash);
        ensure!(
            known_manifest
                .as_ref()
                .map_or(known_receipt, |hash| hash == &manifest_hash),
            "Damaged map directory is not bound to expected managed generation"
        );
        if destination.join("index.sqlite3").is_file() {
            let lease = File::open(destination.join("index.sqlite3"))?;
            lock_soon(|| lease.try_lock()).context("Damaged map pack is still in use")?;
            repair_lease = Some(lease);
        }
    }
    // Staging/quarantine is nested so an interrupted prepared directory cannot
    // appear as a separately installed map pack.
    let quarantine = packs_root.join(".quarantine");
    fs::create_dir_all(&quarantine)?;
    ensure!(
        fs::symlink_metadata(&quarantine)?.file_type().is_dir(),
        "Map quarantine must be an ordinary directory"
    );
    let stage = tempfile::Builder::new()
        .prefix("map-install-")
        .tempdir_in(&quarantine)?;
    for file in &manifest.files {
        check_install(limit)?;
        let input = safe_path(source, &file.path)?;
        let output = safe_path(stage.path(), &file.path)?;
        ensure!(
            fs::metadata(&input)?.is_file() && fs::metadata(&input)?.len() == file.bytes,
            "Map resource length mismatch"
        );
        fs::create_dir_all(output.parent().context("Missing pack parent")?)?;
        let mut reader = File::open(input)?.take(file.bytes + 1);
        let mut writer = File::create(&output)?;
        let mut copied = 0u64;
        let mut buffer = [0; 128 * 1024];
        loop {
            check_install(limit)?;
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            copied += read as u64;
            ensure!(
                copied <= file.bytes,
                "Map resource changed during installation"
            );
            writer.write_all(&buffer[..read])?;
        }
        ensure!(
            copied == file.bytes,
            "Map resource changed during installation"
        );
        writer.sync_all()?;
        ensure!(
            sha256_until(
                &output,
                limit.map(|l| l.deadline),
                limit.map(|l| l.cancelled)
            )? == file.sha256,
            "Map resource hash mismatch"
        );
    }
    fs::write(stage.path().join("manifest.json"), manifest_bytes)?;
    build_index(stage.path(), &manifest, &manifest_hash, index_budget, limit)?;
    ensure!(
        manifest.files.iter().map(|f| f.bytes).sum::<u64>()
            + fs::metadata(stage.path().join("index.sqlite3"))?.len()
            <= MAX_PACK_BYTES,
        "Installed map data and index exceed 4 GiB"
    );
    let index_sha256 = sha256_until(
        &stage.path().join("index.sqlite3"),
        limit.map(|l| l.deadline),
        limit.map(|l| l.cancelled),
    )?;
    fs::write(
        stage.path().join("installed.json"),
        serde_json::to_vec(
            &serde_json::json!({"manifest_hash":manifest_hash,"index_sha256":index_sha256}),
        )?,
    )?;
    File::open(stage.path().join("manifest.json"))?.sync_all()?;
    File::open(stage.path().join("index.sqlite3"))?.sync_all()?;
    File::open(stage.path().join("installed.json"))?.sync_all()?;
    open_pack_until(
        stage.path(),
        limit.map(|l| l.deadline),
        limit.map(|l| l.cancelled),
    )?;
    check_install(limit)?;
    crate::analysis_assets::commit_verified_directory(stage, &destination)?;
    drop(repair_lease);
    Ok(InstalledPack {
        directory: destination,
        manifest,
        manifest_hash,
        index_sha256,
    })
}

fn build_index(
    root: &Path,
    m: &PackManifest,
    manifest_hash: &str,
    index_budget: Option<u64>,
    limit: Option<InstallLimit<'_>>,
) -> Result<()> {
    let mut db = Connection::open(root.join("index.sqlite3"))?;
    if let Some(bytes) = index_budget {
        // This is a disposable unpublished database. A page ceiling enforces
        // the byte allowance during writes; no rollback journal may duplicate
        // those pages. Any failure discards the entire staging directory.
        db.pragma_update(None, "journal_mode", "OFF")?;
        let page_size: u64 =
            db.pragma_query_value(None, "page_size", |r| r.get::<_, i64>(0).map(|v| v as u64))?;
        db.pragma_update(None, "max_page_count", (bytes / page_size) as i64)?;
    } else {
        db.pragma_update(None, "journal_mode", "DELETE")?;
    }
    db.execute_batch("CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE features(id INTEGER PRIMARY KEY,provider_id TEXT UNIQUE NOT NULL,body TEXT NOT NULL); CREATE VIRTUAL TABLE bounds USING rtree(id,min_lon,max_lon,min_lat,max_lat); CREATE TABLE names(name TEXT NOT NULL,feature INTEGER NOT NULL); CREATE INDEX name_lookup ON names(name);")?;
    let tx = db.transaction()?;
    tx.execute(
        "INSERT INTO metadata VALUES('manifest_hash',?)",
        [manifest_hash],
    )?;
    let features = m.files.iter().find(|f| f.role == "features").unwrap();
    let mut reader = BufReader::new(File::open(safe_path(root, &features.path)?)?);
    let mut line = Vec::new();
    let mut n = 0i64;
    loop {
        check_install(limit)?;
        line.clear();
        let bytes = reader
            .by_ref()
            .take((MAX_FEATURE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if bytes == 0 {
            break;
        }
        ensure!(bytes <= MAX_FEATURE_BYTES, "Map feature exceeds size limit");
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let feature: MapFeature = serde_json::from_slice(&line)?;
        feature.validate()?;
        n += 1;
        ensure!(n <= 10_000_000, "Pack feature count exceeds limit");
        let points = feature.geometry.points();
        let min_lon = points
            .iter()
            .map(|p| p.longitude_deg)
            .fold(f64::INFINITY, f64::min);
        let max_lon = points
            .iter()
            .map(|p| p.longitude_deg)
            .fold(f64::NEG_INFINITY, f64::max);
        let min_lat = points
            .iter()
            .map(|p| p.latitude_deg)
            .fold(f64::INFINITY, f64::min);
        let max_lat = points
            .iter()
            .map(|p| p.latitude_deg)
            .fold(f64::NEG_INFINITY, f64::max);
        tx.execute(
            "INSERT INTO features VALUES(?,?,?)",
            params![n, feature.id, serde_json::to_string(&feature)?],
        )?;
        // Dateline features deliberately get a broad index bound; geometry then
        // disambiguates. Never discard them by incorrectly swapping coordinates.
        tx.execute(
            "INSERT INTO bounds VALUES(?,?,?,?,?)",
            params![n, min_lon, max_lon, min_lat, max_lat],
        )?;
        for name in feature.names.values() {
            tx.execute("INSERT INTO names VALUES(?,?)", params![normalize(name), n])?;
        }
    }
    ensure!(n > 0, "Empty map pack");
    tx.commit()?;
    Ok(())
}
pub fn open_pack(directory: &Path) -> Result<InstalledPack> {
    open_pack_until(directory, None, None)
}
pub(crate) fn open_pack_until(
    directory: &Path,
    deadline: Option<std::time::Instant>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
) -> Result<InstalledPack> {
    let pack = pack_descriptor(directory)?;
    for file in &pack.manifest.files {
        let path = safe_path(directory, &file.path)?;
        ensure!(
            fs::metadata(&path)?.len() == file.bytes
                && sha256_until(&path, deadline, cancelled)? == file.sha256,
            "Installed map resource changed"
        );
    }
    ensure!(
        sha256_until(&safe_path(directory, "index.sqlite3")?, deadline, cancelled)?
            == pack.index_sha256,
        "Installed map index changed"
    );
    Ok(pack)
}
fn pack_descriptor(directory: &Path) -> Result<InstalledPack> {
    let manifest = read_manifest(directory)?;
    let manifest_hash = crate::model::digest(&serde_json::to_vec(&manifest)?);
    let installed_path = safe_path(directory, "installed.json")?;
    ensure!(
        fs::metadata(&installed_path)?.len() <= 16 * 1024,
        "Installed pack metadata too large"
    );
    let installed: serde_json::Value = serde_json::from_slice(&fs::read(installed_path)?)?;
    ensure!(
        installed["manifest_hash"] == manifest_hash,
        "Installed map manifest changed"
    );
    let index_sha256 = installed["index_sha256"]
        .as_str()
        .context("Missing map index digest")?
        .to_owned();
    ensure!(is_digest(&index_sha256), "Invalid map index digest");
    Ok(InstalledPack {
        directory: directory.into(),
        manifest,
        manifest_hash,
        index_sha256,
    })
}
fn pack_paths(root: &Path) -> Result<Vec<PathBuf>> {
    if !root.exists() {
        return Ok(vec![]);
    }
    let mut paths: Vec<_> = fs::read_dir(root)?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir()) && e.path().join("installed.json").is_file()
        })
        .map(|e| e.path())
        .collect();
    paths.sort();
    ensure!(paths.len() <= 128, "Installed map pack count exceeds 128");
    Ok(paths)
}
pub fn installed_packs(root: &Path) -> Result<Vec<InstalledPack>> {
    pack_paths(root)?
        .into_iter()
        .map(|p| open_pack(&p))
        .collect()
}
/// Cheap planning only. Byte verification happens inside the charged render
/// deadline; one corrupt unrelated descriptor cannot block the whole dossier.
pub(crate) fn map_catalog(root: &Path) -> Result<Vec<InstalledPack>> {
    Ok(pack_paths(root)?
        .into_iter()
        .filter_map(|p| pack_descriptor(&p).ok())
        .collect())
}
/// Explicit whole-pack removal; active readers/native renderers retain a lease.
pub fn remove_pack(root: &Path, manifest_hash: &str) -> Result<()> {
    ensure!(is_digest(manifest_hash), "Invalid pack manifest hash");
    let mutex = File::open(root.join("install.lock"))?;
    lock_soon(|| mutex.try_lock()).context("Map installation/removal busy")?;
    let pack = installed_packs(root)?
        .into_iter()
        .find(|p| p.manifest_hash == manifest_hash)
        .context("Installed map pack unavailable")?;
    let lease = File::open(pack.directory.join("index.sqlite3"))?;
    lock_soon(|| lease.try_lock()).context("Map pack is in use")?;
    fs::remove_dir_all(pack.directory)?;
    Ok(())
}
/// Takes a file lock, allowing a short grace period when it is momentarily
/// held. A lock just released here can stay held for a few milliseconds by a
/// child process another thread is starting: the child inherits the open file
/// until it executes. Real contention lasts far longer and still fails.
fn lock_soon(
    mut attempt: impl FnMut() -> std::result::Result<(), fs::TryLockError>,
) -> std::result::Result<(), fs::TryLockError> {
    let started = Instant::now();
    loop {
        match attempt() {
            Err(fs::TryLockError::WouldBlock)
                if started.elapsed() < std::time::Duration::from_millis(250) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            result => return result,
        }
    }
}
fn normalize(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
impl InstalledPack {
    pub fn lease(&self) -> Result<File> {
        let root_lock = File::open(
            self.directory
                .parent()
                .context("Missing pack root")?
                .join("install.lock"),
        )?;
        lock_soon(|| root_lock.try_lock_shared())
            .context("Map installation or removal in progress")?;
        let lease = File::open(self.directory.join("index.sqlite3"))?;
        lock_soon(|| lease.try_lock_shared()).context("Map pack is being removed")?;
        Ok(lease)
    }
    fn connection(&self) -> Result<Connection> {
        Ok(Connection::open_with_flags(
            self.directory.join("index.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?)
    }
    pub fn features(&self, bounds: GeoBounds, limit: usize) -> Result<Vec<MapFeature>> {
        self.features_until(
            bounds,
            limit,
            std::time::Instant::now() + std::time::Duration::from_secs(10),
            &std::sync::atomic::AtomicBool::new(false),
        )
    }
    pub fn features_until(
        &self,
        bounds: GeoBounds,
        limit: usize,
        deadline: std::time::Instant,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<MapFeature>> {
        let _lease = self.lease()?;
        bounds.validate()?;
        ensure!(limit <= MAX_RENDER_FEATURES, "Map query limit exceeded");
        let db = self.connection()?;
        db.busy_timeout(std::time::Duration::ZERO)?;
        let interrupt = db.get_interrupt_handle();
        let finished = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !finished.load(std::sync::atomic::Ordering::Relaxed) {
                    if std::time::Instant::now() >= deadline
                        || cancelled.load(std::sync::atomic::Ordering::Relaxed)
                    {
                        interrupt.interrupt();
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            });
            let result = (|| -> Result<Vec<MapFeature>> {
                ensure!(
                    std::time::Instant::now() < deadline
                        && !cancelled.load(std::sync::atomic::Ordering::Relaxed),
                    "Map feature query expired before execution"
                );
                let mut statement=db.prepare("SELECT f.body FROM features f JOIN bounds b ON b.id=f.id WHERE b.max_lat>=?1 AND b.min_lat<=?2 AND ((?3<=?4 AND b.max_lon>=?3 AND b.min_lon<=?4) OR (?3>?4 AND (b.max_lon>=?3 OR b.min_lon<=?4))) ORDER BY f.provider_id LIMIT ?5")?;
                let rows = statement.query_map(
                    params![
                        bounds.south,
                        bounds.north,
                        bounds.west,
                        bounds.east,
                        (limit + 1) as i64
                    ],
                    |r| r.get::<_, String>(0),
                )?;
                let mut result = Vec::new();
                let mut bytes = 0usize;
                for row in rows {
                    ensure!(
                        std::time::Instant::now() < deadline
                            && !cancelled.load(std::sync::atomic::Ordering::Relaxed),
                        "Map feature query deadline exceeded or cancelled"
                    );
                    let body = row?;
                    bytes = bytes.saturating_add(body.len());
                    ensure!(
                        result.len() < limit && bytes <= 24 * 1024 * 1024,
                        "Map viewport feature coverage truncated"
                    );
                    result.push(serde_json::from_str(&body)?);
                }
                Ok(result)
            })();
            finished.store(true, std::sync::atomic::Ordering::Relaxed);
            result
        })
    }
    pub(crate) fn resource(&self, role: &str) -> Result<PathBuf> {
        safe_path(
            &self.directory,
            &self
                .manifest
                .files
                .iter()
                .find(|f| f.role == role)
                .context("Missing map resource")?
                .path,
        )
    }
    pub(crate) fn font_paths(&self) -> Result<Vec<PathBuf>> {
        self.manifest
            .files
            .iter()
            .filter(|f| f.role == "font")
            .map(|f| safe_path(&self.directory, &f.path))
            .collect()
    }
    pub(crate) fn supports(&self, viewport: &Viewport) -> bool {
        viewport
            .bounds
            .corners()
            .iter()
            .all(|p| self.manifest.coverage.contains(*p))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlaceQuery {
    pub coordinate: Option<Coordinate>,
    pub measured_accuracy_m: Option<f64>,
    pub capture_spread_m: Option<f64>,
    pub source_name: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlaceCandidate {
    pub pack_id: String,
    pub manifest_hash: String,
    pub feature_id: String,
    pub name: String,
    pub kind: FeatureKind,
    pub geometry: Geometry,
    pub distance_m: Option<f64>,
    pub contained: bool,
    pub name_matches: bool,
    pub rank: u8,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlaceResolution {
    pub schema_version: String,
    /// False for interrupted/truncated lookup. Older v1 mappings are reassessed
    /// once instead of treating their missing completion receipt as success.
    #[serde(default, skip_serializing_if = "lookup_incomplete")]
    pub lookup_complete: bool,
    pub precision: String,
    pub selected: Option<PlaceCandidate>,
    pub candidates: Vec<PlaceCandidate>,
    pub coverage: String,
    pub reason: String,
}
fn lookup_incomplete(complete: &bool) -> bool {
    !complete
}

/// Feature identity/precision only; this never asserts a person's site role.
pub fn resolve(packs_root: &Path, query: &PlaceQuery) -> Result<PlaceResolution> {
    resolve_in(&installed_packs(packs_root)?, query)
}
pub fn resolve_in(packs: &[InstalledPack], query: &PlaceQuery) -> Result<PlaceResolution> {
    resolve_in_until(
        packs,
        query,
        std::time::Instant::now() + std::time::Duration::from_secs(10),
    )
}
pub fn resolve_in_until(
    packs: &[InstalledPack],
    query: &PlaceQuery,
    deadline: std::time::Instant,
) -> Result<PlaceResolution> {
    if let Some(p) = query.coordinate {
        p.validate()?;
    }
    for value in [query.measured_accuracy_m, query.capture_spread_m]
        .into_iter()
        .flatten()
    {
        ensure!(
            value.is_finite() && value >= 0.,
            "Invalid place uncertainty"
        );
    }
    let mut candidates = vec![];
    let mut seen_fragments = BTreeSet::new();
    let mut coverage = if query.coordinate.is_some() || query.source_name.is_some() {
        "unavailable"
    } else {
        "no_evidence"
    };
    let mut truncated = false;
    for pack in packs {
        ensure!(
            std::time::Instant::now() < deadline,
            "Local place lookup deadline exceeded"
        );
        let features = if let Some(point) = query.coordinate {
            if !pack.manifest.coverage.contains(point) {
                continue;
            }
            coverage = "assessed";
            let latitude = point.latitude_deg;
            let lat = 2_000. / 111_195.;
            let lon = lat / latitude.to_radians().cos().max(0.01);
            let bounds = GeoBounds {
                west: super::geometry::wrap(point.longitude_deg - lon),
                east: super::geometry::wrap(point.longitude_deg + lon),
                south: (latitude - lat).max(-90.),
                north: (latitude + lat).min(90.),
            };
            match pack.features_until(
                bounds,
                MAX_RENDER_FEATURES,
                deadline,
                &std::sync::atomic::AtomicBool::new(false),
            ) {
                Ok(f) => f,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            }
        } else if let Some(name) = &query.source_name {
            coverage = "partial";
            let db = pack.connection()?;
            db.busy_timeout(std::time::Duration::ZERO)?;
            let interrupt = db.get_interrupt_handle();
            let finished = std::sync::atomic::AtomicBool::new(false);
            let rows = std::thread::scope(|scope| {
                scope.spawn(|| {
                    while !finished.load(std::sync::atomic::Ordering::Relaxed) {
                        if std::time::Instant::now() >= deadline {
                            interrupt.interrupt();
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                });
                let result = (|| -> Result<Vec<String>> {
                    ensure!(
                        std::time::Instant::now() < deadline,
                        "Local name lookup expired before execution"
                    );
                    let mut stmt=db.prepare("SELECT DISTINCT f.body FROM names n JOIN features f ON f.id=n.feature WHERE n.name=? ORDER BY f.provider_id LIMIT 65")?;
                    let rows = stmt
                        .query_map([normalize(name)], |r| r.get::<_, String>(0))?
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    Ok(rows)
                })();
                finished.store(true, std::sync::atomic::Ordering::Relaxed);
                result
            })?;
            truncated |= rows.len() > 64;
            rows.into_iter()
                .take(64)
                .map(|s| Ok(serde_json::from_str(&s)?))
                .collect::<Result<Vec<MapFeature>>>()?
        } else {
            continue;
        };
        // Neighboring prepared regions copy overlapping tiles from the same
        // source release. Their per-region source receipts deliberately differ.
        let fragment_release = match pack.manifest.sources.as_slice() {
            [source]
                if pack.manifest.producer == super::regional::PRODUCER
                    && source
                        .url
                        .strip_prefix("urn:atlas:pmtiles-tile-manifest:sha256:")
                        == Some(source.sha256.as_str()) =>
            {
                Some(source.release.as_str())
            }
            _ => None,
        };
        for feature in features {
            let Some(name) = feature.name().map(str::to_owned) else {
                continue;
            };
            if matches!(feature.kind, FeatureKind::Water | FeatureKind::Park) {
                continue;
            }
            let distance = query.coordinate.map(|p| feature.geometry.distance_m(p));
            let contained = query
                .coordinate
                .is_some_and(|p| feature.geometry.contains(p));
            let name_matches = query
                .source_name
                .as_ref()
                .is_some_and(|s| feature.names.values().any(|n| normalize(n) == normalize(s)));
            if !name_matches && !contained && distance.is_none_or(|d| d > 100.) {
                continue;
            }
            if let Some(release) = fragment_release
                && !seen_fragments.insert((
                    release,
                    crate::model::digest(&serde_json::to_vec(&feature)?),
                ))
            {
                continue;
            }
            let rank = if name_matches && contained {
                4
            } else if name_matches {
                3
            } else if contained {
                2
            } else {
                1
            };
            candidates.push(PlaceCandidate {
                pack_id: pack.manifest.pack_id.clone(),
                manifest_hash: pack.manifest_hash.clone(),
                feature_id: feature.id,
                name,
                kind: feature.kind,
                geometry: feature.geometry,
                distance_m: distance,
                contained,
                name_matches,
                rank,
            });
        }
    }
    candidates.sort_by(|a, b| {
        b.rank
            .cmp(&a.rank)
            .then_with(|| {
                a.distance_m
                    .unwrap_or(f64::INFINITY)
                    .total_cmp(&b.distance_m.unwrap_or(f64::INFINITY))
            })
            .then(a.feature_id.cmp(&b.feature_id))
    });
    if candidates.len() > 64 {
        truncated = true;
        candidates.truncate(64);
    }
    let uncertainty = match (query.measured_accuracy_m, query.capture_spread_m) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let eligible: Vec<_> = candidates
        .iter()
        .filter(|c| match c.kind {
            FeatureKind::Building
            | FeatureKind::Address
            | FeatureKind::Place
            | FeatureKind::Campus => {
                c.name_matches
                    && c.contained
                    && query.measured_accuracy_m.is_some()
                    && uncertainty.is_some_and(|v| v <= 35.)
            }
            FeatureKind::Street => {
                c.distance_m.is_some_and(|d| d <= 35.) && uncertainty.is_none_or(|v| v <= 100.)
            }
            FeatureKind::Neighborhood => c.contained,
            _ => false,
        })
        .collect();
    let selected = eligible
        .first()
        .filter(|first| !truncated && eligible.iter().skip(1).all(|other| other.rank < first.rank))
        .map(|c| (*c).clone());
    let precision = selected
        .as_ref()
        .map(|c| match c.kind {
            FeatureKind::Street => "street",
            FeatureKind::Neighborhood => "neighborhood",
            FeatureKind::Campus => "campus",
            FeatureKind::Building | FeatureKind::Address => "building",
            _ => "place",
        })
        .unwrap_or("unresolved");
    if packs.is_empty() {
        coverage = "unavailable";
    } else if truncated {
        coverage = "partial";
    }
    Ok(PlaceResolution{schema_version:PLACE_RESOLUTION_VERSION.into(),lookup_complete:!truncated,precision:precision.into(),selected,candidates,coverage:coverage.into(),reason:if truncated{"Candidate coverage truncated; missing candidates are not negative evidence"}else{"Local geometry and source name only; nearest venue is not proof of attendance or site role"}.into()})
}

/// A neighbourhood label closer than this to a point names the area around it.
pub const AREA_LABEL_M: f64 = 1_500.;
/// A label that also starts the name of a building, campus or other place
/// this close is a housing estate or complex mapped as a neighbourhood.
const ESTATE_M: f64 = 400.;

fn around(point: Coordinate, metres: f64) -> GeoBounds {
    let lat = metres / 111_195.;
    let lon = lat / point.latitude_deg.to_radians().cos().max(0.01);
    GeoBounds {
        west: super::geometry::wrap(point.longitude_deg - lon),
        east: super::geometry::wrap(point.longitude_deg + lon),
        south: (point.latitude_deg - lat).max(-90.),
        north: (point.latitude_deg + lat).min(90.),
    }
}
const IN_BOUNDS: &str = "b.max_lat>=?1 AND b.min_lat<=?2 AND ((?3<=?4 AND b.max_lon>=?3 AND b.min_lon<=?4) OR (?3>?4 AND (b.max_lon>=?3 OR b.min_lon<=?4)))";
const IS_AREA: &str = "f.body LIKE '%\"kind\":\"neighborhood\"%'";

impl InstalledPack {
    /// Neighbourhood labels inside `bounds`.
    fn area_labels(&self, bounds: GeoBounds) -> Result<Vec<MapFeature>> {
        let _lease = self.lease()?;
        bounds.validate()?;
        let db = self.connection()?;
        let mut statement = db.prepare(&format!(
            "SELECT f.body FROM features f JOIN bounds b ON b.id=f.id WHERE {IN_BOUNDS} AND {IS_AREA} ORDER BY f.provider_id LIMIT 500"
        ))?;
        let rows = statement.query_map(
            params![bounds.south, bounds.north, bounds.west, bounds.east],
            |r| r.get::<_, String>(0),
        )?;
        rows.map(|body| Ok(serde_json::from_str(&body?)?)).collect()
    }
    /// Whether something other than a neighbourhood inside `bounds` is named
    /// `name` or starts with it ("Green Acres" and "Green Acres Tower B").
    fn names_more_than_an_area(&self, name: &str, bounds: GeoBounds) -> Result<bool> {
        let _lease = self.lease()?;
        let db = self.connection()?;
        let name = normalize(name);
        let escaped = name
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let mut statement = db.prepare(&format!(
            "SELECT 1 FROM names n JOIN bounds b ON b.id=n.feature JOIN features f ON f.id=n.feature WHERE {IN_BOUNDS} AND (n.name=?5 OR n.name LIKE ?6 ESCAPE '\\') AND NOT {IS_AREA} LIMIT 1"
        ))?;
        Ok(statement.exists(params![
            bounds.south,
            bounds.north,
            bounds.west,
            bounds.east,
            name,
            format!("{escaped} %")
        ])?)
    }
}

/// The district a point is in, as the installed maps name it: the nearest
/// neighbourhood label within `AREA_LABEL_M`. A housing estate or complex
/// mapped as a neighbourhood is never used, since it could name a home.
/// None where no installed pack covers the point or none is near.
pub fn nearest_area(packs: &[InstalledPack], point: Coordinate) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    for pack in packs.iter().filter(|p| p.manifest.coverage.contains(point)) {
        let Ok(labels) = pack.area_labels(around(point, AREA_LABEL_M)) else {
            continue;
        };
        for label in labels {
            let Some(name) = label.name().map(str::to_owned) else {
                continue;
            };
            let distance = label.geometry.distance_m(point);
            if distance > AREA_LABEL_M || best.as_ref().is_some_and(|(d, _)| *d <= distance) {
                continue;
            }
            let estate = packs
                .iter()
                .filter(|p| p.manifest.coverage.contains(point))
                .any(|p| {
                    p.names_more_than_an_area(&name, around(point, ESTATE_M))
                        .unwrap_or(true)
                });
            if !estate {
                best = Some((distance, name));
            }
        }
    }
    best.map(|(_, name)| name)
}
