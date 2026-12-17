//! Bounded, resumable local inference over an immutable selection.
use crate::{
    evidence, inventory,
    model::{Progress, digest},
    profile, scouting,
    store::{Store, atomic_write},
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub version: String,
    pub contract: String,
    pub model_digest: String,
    pub worker_digest: String,
    pub sample: String,
    pub max_tokens: usize,
    pub max_seconds: u64,
    pub max_repairs: usize,
    pub max_batch_width: usize,
    pub max_alignment_tokens: i64,
    pub max_input_tokens: i64,
    pub mode: String,
}

/// Photos observed together. Four at a time is about a quarter faster and
/// peaks near 9.4 GB, which fits a 16 GB Mac. A worker that stops during a
/// multi-photo batch (memory pressure or a stall) halves the width for the
/// rest of the run: 4, then 2 (about 8.6 GB), then 1.
pub const OBSERVE_WIDTH: usize = 4;

/// Starts observation at [`OBSERVE_WIDTH`] unless the run already chose a
/// width: a width halved after a worker stop lasts for the rest of the run,
/// across resumes.
pub fn start_observe_width(store: &Store) -> Result<()> {
    if store.get("visual_batch_width_limit")?.is_none() {
        set_batch_width_limit(store, OBSERVE_WIDTH)?;
    }
    Ok(())
}

pub fn set_batch_width_limit(store: &Store, width: usize) -> Result<()> {
    ensure!((1..=4).contains(&width), "Batch width must be 1..4");
    let config: Option<Config> = store.get_json("visual_config")?;
    ensure!(
        width <= config.map_or(4, |c| c.max_batch_width),
        "Execution width exceeds the frozen maximum"
    );
    let tx = store.edit()?;
    if store.get("visual_batch_width_limit")?.as_deref() != Some(&width.to_string()) {
        let mut history: Vec<Value> = store
            .get_json("visual_execution_history")?
            .unwrap_or_default();
        history.push(json!({"batch_width_limit":width,"at_ms":SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),"budgets_reset":false}));
        tx.set(
            "visual_execution_history",
            &serde_json::to_string(&history)?,
        )?;
        tx.set("visual_batch_width_limit", &width.to_string())?;
    }
    tx.commit()?;
    Ok(())
}

fn batch_width_limit(store: &Store) -> Result<usize> {
    let width = store
        .get("visual_batch_width_limit")?
        .map(|s| s.parse::<usize>())
        .transpose()?
        .unwrap_or(4);
    ensure!((1..=4).contains(&width), "Invalid saved batch width");
    Ok(width)
}
/// Streamed sha256 of a file. Large files (the model weights) are hashed once
/// per process: the result is reused while the file's identity, size and
/// modification time stay the same, so every step entry does not re-read
/// gigabytes.
pub(crate) fn file_digest(path: &Path) -> Result<String> {
    type Key = (PathBuf, u64, u64, Option<SystemTime>);
    static CACHE: std::sync::Mutex<BTreeMap<Key, String>> = std::sync::Mutex::new(BTreeMap::new());
    let meta = fs::metadata(path)?;
    let key: Option<Key> = (meta.len() >= 16 * 1024 * 1024).then(|| {
        use std::os::unix::fs::MetadataExt;
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        (path, meta.len(), meta.ino(), meta.modified().ok())
    });
    if let Some(key) = &key
        && let Some(found) = CACHE.lock().ok().and_then(|c| c.get(key).cloned())
    {
        return Ok(found);
    }
    let digest = file_digest_uncached(path)?;
    if let Some(key) = key
        && let Ok(mut cache) = CACHE.lock()
    {
        cache.insert(key, digest.clone());
    }
    Ok(digest)
}
fn file_digest_uncached(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            break;
        }
        hash.update(&buf[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn model_files(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        ensure!(
            !(entry.file_type()?.is_symlink() && path.is_dir()),
            "Model directory links are not supported: {}",
            path.display()
        );
        if path.is_dir() {
            model_files(root, &path, files)?;
        } else if path.is_file()
            && ["json", "safetensors", "model", "txt"]
                .contains(&path.extension().and_then(|s| s.to_str()).unwrap_or(""))
        {
            files.push(path.strip_prefix(root)?.to_path_buf());
        }
    }
    Ok(())
}
pub fn fingerprint_model(root: &Path) -> Result<Value> {
    ensure!(
        root.join("config.json").is_file(),
        "Choose a local model directory containing config.json"
    );
    let mut files = Vec::new();
    model_files(root, root, &mut files)?;
    files.sort();
    let mut entries = Vec::new();
    for path in files {
        entries.push(json!({"path":path,"bytes":fs::metadata(root.join(&path))?.len(),"sha256":file_digest(&root.join(&path))?}));
    }
    Ok(
        json!({"scope":"all non-hidden JSON, safetensors, model and text files; streamed content digests","files":entries}),
    )
}
/// Splits the observation prompt into instructions shared by every photo and
/// this photo's own evidence, keeping the wording and the order of each. The
/// worker reads the shared part before the image and caches its prefill.
/// Returns None when the prompt does not have the expected composition.
pub(crate) fn observation_prompt_parts(context: &Value) -> Result<Option<(String, String)>> {
    use crate::{animals::scene, context_observation, grounding};
    let whole = crate::workflow::observation_prompt(context)?;
    let grounded = grounding::prompt(context)?;
    let scene_prompt = scene::prompt(context);
    let split = || -> Option<(String, String)> {
        let evidence = grounded.strip_prefix(grounding::PROMPT)?;
        let scene_text = context_observation::prompt(context)
            .ok()?
            .strip_prefix(&grounded)?
            .to_string();
        let people = whole
            .strip_prefix(&format!("{grounded}{scene_text}{scene_prompt}\n"))?
            .to_string();
        let (animal, regions) = if scene_prompt.is_empty() {
            (String::new(), String::new())
        } else {
            let animal = format!("\n{}", scene::PROMPT);
            let regions = scene_prompt.strip_prefix(&animal)?.to_string();
            (animal, regions)
        };
        Some((
            format!("{}{scene_text}{animal}\n{people}", grounding::PROMPT),
            format!("{}{regions}", evidence.trim_start()),
        ))
    };
    Ok(split())
}

/// The `prefix` (when the prompt splits) and `prompt` fields of an observation
/// request. Every observation path uses this, so all share one cached prefix.
pub(crate) fn observation_prompt_fields(context: &Value) -> Result<(Option<String>, String)> {
    Ok(match observation_prompt_parts(context)? {
        Some((prefix, prompt)) => (Some(prefix), prompt),
        None => (None, crate::workflow::observation_prompt(context)?),
    })
}

/// A complete observation request for one image.
pub(crate) fn observation_request(
    id: &str,
    image: &Path,
    context: &Value,
    schema: &Value,
    max_tokens: usize,
) -> Result<Value> {
    let (prefix, prompt) = observation_prompt_fields(context)?;
    let mut request = json!({"id":id,"image":image,"prompt":prompt,"schema":crate::worker::schema_text(schema),"max_tokens":max_tokens});
    if let Some(prefix) = prefix {
        request["prefix"] = json!(prefix);
    }
    Ok(request)
}

fn now_ms() -> Result<i64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64)
}
pub(crate) fn measured<T>(
    store: &Store,
    phase: &str,
    detail: &str,
    f: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let start = Instant::now();
    let id = store.write(|tx| {
        tx.execute(
            "INSERT INTO runtime_ledger(phase,started_ms,status,detail) VALUES(?,?,'running',?)",
            params![phase, now_ms()?, detail],
        )?;
        Ok(tx.last_insert_rowid())
    })?;
    let result = f();
    store.write(|tx| {
        Ok(tx.execute(
            "UPDATE runtime_ledger SET elapsed_ms=?,status=? WHERE id=?",
            params![
                start.elapsed().as_millis() as i64,
                if result.is_ok() { "complete" } else { "failed" },
                id
            ],
        )?)
    })?;
    result
}
/// Fewest seconds a model request may take; also the allowance before any
/// request of a phase has been measured.
pub const REQUEST_FLOOR_SECONDS: u64 = 240;
/// Consecutive batches that stop the worker before observation hands the
/// remaining photos back to the controller.
const MAX_STALLED_RESTARTS: u32 = 4;
/// Pause before restarting the worker after repeated stops, so a throttled
/// fanless Mac can cool down.
const COOL_DOWN_SECONDS: u64 = 120;

/// Observation order by reviewed people: 0 = the owner with a named person,
/// 1 = a named person or the owner, absent = everything else. Empty when no
/// review exists.
fn people_priority(store: &Store) -> BTreeMap<String, u8> {
    let Ok(people) = scouting::people(store) else {
        return BTreeMap::new();
    };
    let assets = |owner: bool| -> std::collections::BTreeSet<String> {
        people
            .iter()
            .filter(|p| p.owner == owner && (owner || p.label.is_some()))
            .flat_map(|p| p.faces.iter().map(|f| f.asset.clone()))
            .collect()
    };
    let (owner, named) = (assets(true), assets(false));
    owner
        .union(&named)
        .map(|asset| {
            let tier = u8::from(!(owner.contains(asset) && named.contains(asset)));
            (asset.clone(), tier)
        })
        .collect()
}

/// Request deadline that follows the measured speed of this machine: three
/// times the slowest of the last five completed requests of `phase`, between
/// `floor` and four times `floor`. A fixed allowance fails every request once
/// a fanless Mac throttles, although each one would still finish.
pub fn paced_deadline(store: &Store, phase: &str, floor: u64) -> Result<u64> {
    let mut statement = store.db.prepare(
        "SELECT elapsed_ms FROM runtime_ledger WHERE phase=? AND status='complete' AND elapsed_ms IS NOT NULL ORDER BY id DESC LIMIT 5",
    )?;
    let slowest = statement
        .query_map([phase], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .max()
        .unwrap_or(0)
        .max(0) as u64;
    // Requests that ran out of time since the last completion double the
    // allowance each, so a sudden slowdown past it is still caught up with.
    let failed: i64 = store.db.query_row(
        "SELECT count(*) FROM runtime_ledger WHERE phase=?1 AND status='failed'
           AND id > coalesce((SELECT max(id) FROM runtime_ledger WHERE phase=?1 AND status='complete'),0)",
        [phase],
        |row| row.get(0),
    )?;
    let paced = (slowest.div_ceil(1000) * 3).max(floor);
    Ok((paced << failed.clamp(0, 2)).clamp(floor, floor * 4))
}

pub(crate) fn save_response(store: &Store, id: &str, response: &Value) -> Result<()> {
    let tx = store.edit()?;
    tx.save_inference_response(id, response)?;
    tx.commit()
}
pub(crate) fn save_result(store: &Store, id: &str, result: Result<Value>) -> Result<()> {
    let tx = store.edit()?;
    if let Err(error) = &result {
        crate::execution::record_failure(&tx, id, error)?;
    }
    tx.save_inference_result(id, result)?;
    tx.commit()
}
pub fn elapsed_seconds(store: &Store) -> Result<f64> {
    Ok(store.db.query_row("SELECT COALESCE(sum(elapsed_ms),0) FROM runtime_ledger WHERE phase IN ('visual-preparation','visual-preflight','visual-startup','visual-observation','visual-text-verification','visual-native-source')",[],|r|r.get::<_,i64>(0))? as f64/1000.0)
}
pub fn configured_time_limit(store: &Store) -> Result<Option<u64>> {
    store
        .get("visual_config")?
        .map(|s| {
            crate::completion::visual_limit(store, serde_json::from_str::<Config>(&s)?.max_seconds)
        })
        .transpose()
}
pub fn revision(store: &Store) -> Result<String> {
    let _snapshot = store.snapshot()?;
    let mut q = store
        .db
        .prepare("SELECT id,status,body FROM visual_jobs ORDER BY id")?;
    let rows = q
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(digest(&serde_json::to_vec(
        &json!({"source_revision":profile::revision(store)?,"visual":rows,"configuration":store.get("visual_config")?}),
    )?))
}
pub fn records(store: &Store) -> Result<BTreeMap<String, Value>> {
    let _snapshot = store.snapshot()?;
    let excluded = evidence::excluded(store)?;
    let mut records = BTreeMap::new();
    for row in store.completed_jobs("observe", None)? {
        let (asset, body) = (row.asset, row.body);
        if excluded.contains(&asset) {
            continue;
        }
        ensure!(
            records
                .insert(asset, serde_json::from_str(&body)?)
                .is_none(),
            "Multiple visual versions found; export a coherent run"
        );
    }
    Ok(records)
}

pub(crate) fn supplemental_records(
    store: &Store,
    phase: &str,
    version: Option<&str>,
) -> Result<BTreeMap<String, Value>> {
    let excluded = evidence::excluded(store)?;
    let mut records = BTreeMap::new();
    for row in store.completed_jobs(phase, version)? {
        let (asset, body) = (row.asset, row.body);
        if !excluded.contains(&asset) {
            records.insert(asset, serde_json::from_str(&body)?);
        }
    }
    Ok(records)
}

pub fn status(store: &Store) -> Result<Value> {
    let _snapshot = store.snapshot()?;
    let excluded = evidence::excluded(store)?;
    let sample = store.get("visual_sample")?;
    let selected: Vec<String> = if let Some(id) = sample {
        let body: String =
            store
                .db
                .query_row("SELECT body FROM samples WHERE id=?", [id], |r| r.get(0))?;
        serde_json::from_str::<profile::VisualSample>(&body)?
            .selected
            .into_iter()
            .map(|s| s.asset)
            .collect()
    } else {
        vec![]
    };
    let completed = records(store)?;
    let failed: i64 = store.db.query_row(
        "SELECT count(*) FROM visual_jobs WHERE phase='observe' AND status IN ('failed','invalid_input')",
        [],
        |r| r.get(0),
    )?;
    let active = selected.iter().filter(|id| !excluded.contains(*id)).count();
    Ok(
        json!({"requested":selected.len(),"selected":selected.len(),"excluded":selected.iter().filter(|id|excluded.contains(*id)).count(),"active":active,"successful":completed.len(),"failed_including_excluded":failed,"unresolved_active":active.saturating_sub(completed.len()),"elapsed_seconds":elapsed_seconds(store)?,"completion_first":crate::execution::enabled(store)?,"effective_max_seconds":configured_time_limit(store)?.filter(|n|*n!=crate::execution::UNLIMITED_SECONDS),"completion_extension":crate::completion::saved(store)?,"reconciliation_repair_encoding":store.get("reconciliation_repair_encoding")?.map(|s|serde_json::from_str::<Value>(&s)).transpose()?,"execution_batch_width_limit":batch_width_limit(store)?,"execution_history":store.get("visual_execution_history")?.map(|s|serde_json::from_str::<Value>(&s)).transpose()?.unwrap_or(json!([])),"observation_repair_limit":if crate::execution::enabled(store)? {selected.len().max(1)} else {selected.len().div_ceil(10).max(1)},"sample":crate::expansion::status(store)?,"configuration":store.get("visual_config")?.map(|s|serde_json::from_str::<Value>(&s)).transpose()?}),
    )
}

pub fn enrich(
    store: &Store,
    native_path: &Path,
    inference_path: &Path,
    model: &Path,
    max_seconds: u64,
    development: bool,
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    ensure!(
        development,
        "Visual quality remains a development gate; explicitly choose development enrichment"
    );
    ensure!(
        (60..=21600).contains(&max_seconds),
        "Visual budget must be 60..21600 seconds"
    );
    let start = Instant::now();
    let sample = profile::freeze(store)?;
    let sample_id = store
        .get("visual_sample")?
        .context("Missing frozen selection")?;
    let previous_config: Option<Config> = store.get_json("visual_config")?;
    if let Some(previous) = &previous_config {
        ensure!(
            previous.max_seconds == max_seconds,
            "Visual time budget is pinned to the original run"
        );
    }
    let runtime_limit = crate::completion::visual_limit(store, max_seconds)?;
    let config_sample = previous_config
        .as_ref()
        .map(|c| c.sample.clone())
        .unwrap_or(sample_id.clone());
    let lineage = crate::expansion::history(store)?;
    let initial_config_sample = lineage
        .iter()
        .find(|(id, _)| id == &config_sample)
        .context("Visual configuration is not an ancestor of this sample")?;
    let initial_repairs = if crate::execution::enabled(store)? {
        initial_config_sample.1.target.max(1)
    } else {
        initial_config_sample.1.target.div_ceil(10).max(1)
    };
    // A local interrupted request can be retried, but its unknown cost must be
    // charged conservatively. No cloud request is involved in this state.
    // Animal rows are owned and recovered by `animals` (which may be running).
    store.write(|tx| Ok(tx.execute("UPDATE runtime_ledger SET elapsed_ms=CASE WHEN phase='visual-text-verification' THEN 30000 WHEN phase='visual-native-source' THEN 90000 ELSE 240000 END,status='interrupted_upper_bound',detail=detail || '; interrupted; request upper-bound charge' WHERE status='running' AND COALESCE(detail,'') NOT LIKE 'animal-embedding-v1:%' AND COALESCE(detail,'') NOT LIKE 'native-envelope-v1:%'",[])?))?;
    crate::execution::recover_interrupted_jobs(
        store,
        "UPDATE visual_jobs SET status='failed',error='Interrupted before durable response' WHERE status='running'",
        [],
    )?;
    let excluded = evidence::excluded(store)?;
    let ids: Vec<_> = sample
        .selected
        .iter()
        .map(|s| s.asset.clone())
        .filter(|id| !excluded.contains(id))
        .collect();
    {
        let mut native = Worker::start(native_path, &[])?;
        scouting::run_selected_bounded(store, &mut native, &ids, runtime_limit, &mut progress)?;
        scouting::run_selected_bounded(store, &mut native, &ids, runtime_limit, &mut progress)?;
        crate::verification::run(store, &mut native, Some(runtime_limit), &mut progress)?;
    }
    scouting::freeze_identity_base(store)?;
    let (config, model_manifest) =
        measured(store, "visual-preparation", "content fingerprints", || {
            let manifest = fingerprint_model(model)?;
            Ok((
                Config {
                    version: "atlas-visual-runtime-5".into(),
                    contract: crate::workflow::observation_contract(store)?,
                    model_digest: digest(&serde_json::to_vec(&manifest)?),
                    worker_digest: file_digest(inference_path)?,
                    sample: config_sample,
                    max_tokens: 1200,
                    max_seconds,
                    max_repairs: initial_repairs,
                    max_batch_width: 4,
                    max_alignment_tokens: 32,
                    max_input_tokens: 8192,
                    mode: "development; not acceptance validated".into(),
                },
                manifest,
            ))
        })?;
    let serialized = serde_json::to_string(&config)?;
    if let Some(saved) = store.get("visual_config")? {
        ensure!(
            saved == serialized,
            "Visual model, contract, worker, sample or budgets changed; use a new development run"
        );
    } else {
        store.write(|tx| tx.set("visual_config", &serialized))?;
    }
    atomic_write(
        &store.root.join("model-manifest.json"),
        &serde_json::to_vec_pretty(&model_manifest)?,
    )?;
    let version = digest(serialized.as_bytes());
    // Preview rows are saved under the observation contract they were made with.
    let preview_version = crate::workflow::observation_contract(store)?;
    let inv = store.inventory()?;
    let faces = scouting::faces(store)?;
    let ocr = crate::verification::records(store)?;
    let document_clues = crate::workflow::document_clues(store, &ocr)?;
    let unattended = crate::execution::unattended(store)?;
    for id in &ids {
        if unattended && store.db.query_row("SELECT EXISTS(SELECT 1 FROM visual_jobs WHERE phase='observe' AND version=? AND asset=?)",params![version,id],|r|r.get::<_, bool>(0))? {
            continue;
        }
        let mut context = crate::workflow::image_context(
            store,
            &faces
                .iter()
                .filter(|f| f.asset == *id)
                .cloned()
                .collect::<Vec<_>>(),
            ocr.get(id).unwrap_or(&json!({"ocr":[]})),
        )?;
        crate::animals::scene::context(store, id, &mut context)?;
        crate::workflow::add_document_clues(&mut context, document_clues.get(id));
        let asset = inv.assets.iter().find(|a| a.id == *id);
        crate::workflow::add_owner_context(&mut context, asset);
        crate::workflow::add_capture_context(&mut context, asset);
        let request_id =
            digest(format!("{id}/{version}/{}", serde_json::to_string(&context)?).as_bytes());
        // Reuse a matching completed preview observation instead of repeating it.
        store.write(|tx| Ok(tx.execute(
            "INSERT OR IGNORE INTO visual_jobs(id,asset,phase,version,status,attempts,context,body,raw) SELECT ?,asset,'observe',?,'done',0,context,body,raw FROM visual_jobs WHERE phase='image-preview' AND version=? AND asset=? AND context=? AND status='done'",
            params![request_id,version,preview_version,id,context.to_string()],
        )?))?;
        store.write(|tx| Ok(tx.execute("INSERT OR IGNORE INTO visual_jobs(id,asset,phase,version,status,attempts,context) VALUES(?,?,'observe',?,'queued',0,?)",params![request_id,id,version,context.to_string()])?))?;
    }
    #[derive(Clone)]
    struct Pending {
        id: String,
        asset: String,
        status: String,
        attempts: i64,
        context: Value,
        input_tokens: Option<i64>,
    }
    let jobs = |store: &Store| -> Result<Vec<Pending>> {
        let excluded = evidence::excluded(store)?;
        let mut q=store.db.prepare("SELECT id,asset,status,attempts,context,input_tokens FROM visual_jobs WHERE phase='observe' AND version=? ORDER BY input_tokens,asset")?;
        let rows = q
            .query_map([&version], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .filter(|r| !excluded.contains(&r.1))
            .map(|r| {
                Ok(Pending {
                    id: r.0,
                    asset: r.1,
                    status: r.2,
                    attempts: r.3,
                    context: serde_json::from_str(&r.4)?,
                    input_tokens: r.5,
                })
            })
            .collect()
    };
    let initial = jobs(store)?;
    let reused = initial.iter().filter(|j| j.status == "done").count();
    let unfinished = initial
        .iter()
        .any(|j| ["queued", "failed"].contains(&j.status.as_str()) && j.attempts < 2);
    if !unfinished {
        let failed = initial
            .iter()
            .filter(|j| matches!(j.status.as_str(), "failed" | "invalid_input"))
            .count();
        let mut done = Progress::step("visual", reused + failed, initial.len(), start);
        done.reused = reused;
        done.failed = failed;
        progress(done);
        return status(store);
    }
    drop(initial);
    if elapsed_seconds(store)? >= runtime_limit as f64 {
        // A recovered interrupted request can consume the remaining allowance.
        // Report bounded coverage so the primary workflow can still export it.
        return status(store);
    }
    ensure!(
        elapsed_seconds(store)? < runtime_limit as f64,
        "Visual time budget exhausted; partial results retained"
    );
    let mut worker = measured(store, "visual-startup", "load one local model", || {
        Worker::start(
            inference_path,
            &["--model".into(), model.to_string_lossy().into_owned()],
        )
    })?;
    ensure!(
        worker.version == "atlas-guided-v3",
        "Unexpected visual worker protocol"
    );
    let repair_input = |job: &Pending| -> Result<Option<(&'static str, Value)>> {
        if !unattended
            || job.attempts == 0
            || !crate::execution::repair_content(store, &job.id, job.attempts)?
        {
            return Ok(None);
        }
        let raw: Option<String> = store
            .db
            .query_row(
                "SELECT raw FROM inference_attempts WHERE job_id=? AND attempt=1",
                [&job.id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(raw) = raw else { return Ok(None) };
        let response: Value = serde_json::from_str(&raw)?;
        Ok(crate::workflow::repair_section(&response["body"])
            .map(|section| (section, response["body"].clone())))
    };
    let make_request = |job: &Pending, path: &Path| -> Result<Value> {
        let (prefix, mut prompt) = observation_prompt_fields(&job.context)?;
        let mut schema = crate::workflow::observation_schema(&job.context)?;
        let mut max_tokens = config.max_tokens;
        if let Some((section, existing)) = repair_input(job)? {
            prompt.push_str(&format!("\nFor this retry the photo classification is {} with {} layout. Return only the {section} array inside one JSON object. Omit all other sections and use only directly supported details.",existing["medium"],existing["layout"]));
            let field = schema["properties"][section].clone();
            schema = json!({"type":"object","additionalProperties":false,"required":[section],"properties":{(section):field}});
            max_tokens = if section == "visible" { 450 } else { 750 };
        } else if crate::execution::repair_content(store, &job.id, job.attempts)? {
            prompt.push_str("\nRepair: the previous record failed. Keep observations concise, with at most three visible details and six documentary fields. Preserve subjects, literal values and source references.");
            schema["properties"]["visible"]["maxItems"] = json!(3);
            schema["properties"]["documentary"]["maxItems"] = json!(6);
        }
        let mut request = json!({"id":job.id,"image":path,"prompt":prompt,"schema":crate::worker::schema_text(&schema),"max_tokens":max_tokens});
        if let Some(prefix) = prefix {
            request["prefix"] = json!(prefix);
        }
        Ok(request)
    };
    // Measure actual processor input lengths before grouping. Filename length,
    // OCR character counts and image count are not token counts.
    let mut measurements: std::collections::VecDeque<_> = jobs(store)?
        .into_iter()
        .filter(|j| j.input_tokens.is_none() && j.status != "done" && j.status != "invalid_input")
        .map(|job| (job, false))
        .collect();
    let mut waited_for_sources = false;
    while let Some((job, retry_source)) = measurements.pop_front() {
        if elapsed_seconds(store)? + 240.0 > runtime_limit as f64 {
            return status(store);
        }
        if retry_source && !waited_for_sources {
            std::thread::sleep(std::time::Duration::from_secs(2));
            waited_for_sources = true;
        }
        let asset = inv
            .assets
            .iter()
            .find(|a| a.id == job.asset)
            .context("Selected source missing")?;
        let measurement = measured(store, "visual-preflight", &job.id, || {
            let original = inventory::extract(store, asset)?;
            worker.request(
                &json!({"measure":[make_request(&job,original.path())?]}),
                240,
            )
        });
        let response = match measurement {
            Ok(response) => response,
            Err(error) if unattended && !retry_source && inventory::source_access(&error) => {
                measurements.push_back((job, true));
                continue;
            }
            Err(error) if unattended && error.is::<crate::worker::TransportFailure>() => {
                let tries:i64=store.db.query_row("SELECT count(*) FROM runtime_ledger WHERE phase='visual-preflight' AND detail=? AND status!='complete'",[&job.id],|r|r.get(0))?;
                if tries < 2 {
                    return Err(error);
                }
                store.write(|tx| {
                    Ok(tx.execute(
                        "UPDATE visual_jobs SET status='invalid_input',error=? WHERE id=?",
                        params![
                            format!("Could not prepare this photo after a retry: {error:#}"),
                            job.id
                        ],
                    )?)
                })?;
                if !worker.is_alive()? {
                    return Err(error);
                }
                continue;
            }
            Err(error) if unattended && !error.is::<rusqlite::Error>() => {
                store.write(|tx| {
                    Ok(tx.execute(
                        "UPDATE visual_jobs SET status='invalid_input',error=? WHERE id=?",
                        params![format!("Photo preparation failed: {error:#}"), job.id],
                    )?)
                })?;
                continue;
            }
            Err(error) => return Err(error),
        };
        let row = &response["measurements"][0];
        if unattended
            && (row["id"] != job.id
                || !row["input_tokens"]
                    .as_i64()
                    .is_some_and(|n| (1..=config.max_input_tokens).contains(&n)))
        {
            let reason = row["error"]
                .as_str()
                .unwrap_or("Missing, invalid or oversized input measurement");
            store.write(|tx| {
                Ok(tx.execute(
                    "UPDATE visual_jobs SET status='invalid_input',error=? WHERE id=?",
                    params![reason, job.id],
                )?)
            })?;
            continue;
        }
        ensure!(
            row["id"] == job.id,
            "Input measurement belongs to another source"
        );
        if let Some(error) = row["error"].as_str() {
            store.write(|tx| {
                Ok(tx.execute(
                    "UPDATE visual_jobs SET status='invalid_input',error=? WHERE id=?",
                    params![error, job.id],
                )?)
            })?;
        } else {
            let count = row["input_tokens"]
                .as_i64()
                .context("Missing processor token count")?;
            ensure!(
                (1..=config.max_input_tokens).contains(&count),
                "Invalid measured input length"
            );
            store.write(|tx| {
                Ok(tx.execute(
                    "UPDATE visual_jobs SET input_tokens=? WHERE id=?",
                    params![count, job.id],
                )?)
            })?;
        }
    }
    let mut stalled = 0u32;
    let priority = people_priority(store);
    for pass in 0..2 {
        let mut pending: Vec<_> = jobs(store)?
            .into_iter()
            .filter(|j| {
                j.input_tokens.is_some()
                    && ["queued", "failed"].contains(&j.status.as_str())
                    && j.attempts < 2
                    && if pass == 0 {
                        j.attempts == 0
                    } else {
                        j.attempts > 0
                    }
            })
            .collect();
        // Photos of the owner with named people first, then other named
        // people: if time runs out, the cut falls on general photos rather
        // than on the relationship evidence (larger inputs would sort last).
        pending.sort_by_key(|j| (priority.get(&j.asset).copied().unwrap_or(2), j.input_tokens));
        if pass == 1 {
            let repairs: i64 = store.db.query_row(
                "SELECT COALESCE(sum(max(attempts-1,0)),0) FROM visual_jobs WHERE phase='observe'",
                [],
                |r| r.get(0),
            )?;
            pending.truncate(
                (if crate::execution::enabled(store)? {
                    sample.target.max(1)
                } else {
                    sample.target.div_ceil(10).max(1)
                })
                .saturating_sub(repairs as usize),
            );
        }
        let mut cursor = 0;
        while cursor < pending.len() {
            let deadline = paced_deadline(store, "visual-observation", REQUEST_FLOOR_SECONDS)?;
            if elapsed_seconds(store)? + deadline as f64 > runtime_limit as f64 {
                return status(store);
            }
            // The repair prompt differs from the measured original. Isolate repairs
            // rather than assuming their processor lengths still align.
            let width = if pass == 1 {
                1
            } else {
                config.max_batch_width.min(batch_width_limit(store)?)
            };
            let end = (cursor + 1..pending.len().min(cursor + width))
                .take_while(|i| {
                    // People-first tiers restart the size order, so compare
                    // both ways.
                    (pending[*i].input_tokens.unwrap() - pending[cursor].input_tokens.unwrap())
                        .abs()
                        <= config.max_alignment_tokens
                })
                .last()
                .map_or(cursor + 1, |i| i + 1);
            let excluded = evidence::excluded(store)?;
            let batch: Vec<_> = pending[cursor..end]
                .iter()
                .filter(|j| !excluded.contains(&j.asset))
                .collect();
            if batch.is_empty() {
                cursor = end;
                continue;
            }
            let tx = store.edit()?;
            for job in &batch {
                tx.execute(
                    "UPDATE visual_jobs SET attempts=attempts+1,status='running' WHERE id=?",
                    [&job.id],
                )?;
            }
            tx.commit()?;
            let batch_id = digest(
                batch
                    .iter()
                    .map(|j| j.id.as_str())
                    .collect::<Vec<_>>()
                    .join("/")
                    .as_bytes(),
            );
            let result = measured(store, "visual-observation", &batch_id, || {
                let mut originals = Vec::new();
                let mut requests = Vec::new();
                let mut extraction_errors = BTreeMap::new();
                for job in &batch {
                    let asset = inv
                        .assets
                        .iter()
                        .find(|a| a.id == job.asset)
                        .context("Selected source missing")?;
                    match inventory::extract(store, asset) {
                        Ok(original) => {
                            requests.push(make_request(job, original.path())?);
                            originals.push(original);
                        }
                        Err(error) => {
                            if !unattended
                                && crate::execution::enabled(store)?
                                && inventory::source_access(&error)
                            {
                                return Err(error);
                            }
                            extraction_errors.insert(job.id.clone(), format!("{error:#}"));
                        }
                    }
                }
                let response = if requests.is_empty() {
                    json!({"results":[]})
                } else {
                    worker.request(&json!({"batch":requests}), deadline)?
                };
                let mut metrics = response.clone();
                if let Some(object) = metrics.as_object_mut() {
                    object.remove("results");
                    // Per-row token accounting, so cache hit rates and decode
                    // speed (tokens per second) can be read from the ledger.
                    let rows: Vec<Value> = response["results"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|r| {
                            json!({"input_tokens":r["input_tokens"],"output_tokens":r["output_tokens"],
                                "prefix_cache":r["prefix_cache"],"prefix_tokens":r["prefix_tokens"],
                                "forced_tokens":r["forced_tokens"]})
                        })
                        .collect();
                    object.insert("rows".into(), Value::Array(rows));
                }
                store.write(|tx| Ok(tx.execute("UPDATE runtime_ledger SET detail=? WHERE phase='visual-observation' AND detail=? AND status='running'",params![json!({"batch_id":batch_id,"metrics":metrics}).to_string(),batch_id])?))?;
                let rows = response["results"]
                    .as_array()
                    .context("Missing independent batch results")?;
                let mut accepted = BTreeMap::new();
                for job in &batch {
                    if let Some(error) = extraction_errors.get(&job.id) {
                        accepted.insert(job.id.clone(), json!({"id":job.id,"error":error}));
                        continue;
                    }
                    let matched: Vec<_> = rows.iter().filter(|r| r["id"] == job.id).collect();
                    if matched.len() == 1 {
                        accepted.insert(job.id.clone(), matched[0].clone());
                    } else {
                        accepted.insert(
                            job.id.clone(),
                            json!({"id":job.id,"error":"Missing or duplicate response ID"}),
                        );
                    }
                }
                Ok(accepted)
            });
            let result = match result {
                Err(error)
                    if inventory::source_access(&error) && crate::execution::enabled(store)? =>
                {
                    for job in &batch {
                        inventory::defer_source(store, "visual_jobs", &job.id)?;
                    }
                    return Err(error);
                }
                other => other,
            };
            for job in &batch {
                let response = match &result {
                    Ok(rows) => rows
                        .get(&job.id)
                        .cloned()
                        .unwrap_or_else(|| json!({"id":job.id,"error":"Missing response"})),
                    Err(error) => json!({"id":job.id,"error":format!("{error:#}")}),
                };
                save_response(store, &job.id, &response)?;
                let grounded = if let Err(error) = &result {
                    Err(crate::execution::copy_failure(error))
                } else if let Some(error) = response["error"].as_str() {
                    Err(anyhow::anyhow!("{error}"))
                } else if let Some((section, first)) = repair_input(job)? {
                    crate::workflow::repair_observation(
                        &first,
                        &response["body"],
                        section,
                        &job.context,
                    )
                } else {
                    crate::workflow::validate_observation(store, &response["body"], &job.context)
                };
                save_result(
                    store,
                    &job.id,
                    grounded.and_then(|body| Ok(serde_json::to_value(body)?)),
                )?;
            }
            let current = jobs(store)?;
            if !worker.is_alive()? {
                // A stopped worker (usually a request past its deadline) is
                // replaced here; re-entering the whole stage would reload the
                // model and repeat native checks for nothing. Repeated stops
                // pause first so a throttled machine can cool down.
                stalled += 1;
                // A stop during a multi-photo batch is often memory pressure:
                // halve the width (4, then 2, then 1) for the rest of the run.
                let limit = batch_width_limit(store)?;
                if batch.len() > 1 && limit > 1 {
                    set_batch_width_limit(store, limit / 2)?;
                }
                if stalled > MAX_STALLED_RESTARTS {
                    return status(store);
                }
                if stalled > 1 {
                    progress(Progress {
                        stage: "Pausing to let the Mac cool down".into(),
                        completed: current.iter().filter(|j| j.status == "done").count(),
                        total: current.len(),
                        reused,
                        failed: 0,
                        elapsed_seconds: start.elapsed().as_secs_f64(),
                    });
                    std::thread::sleep(std::time::Duration::from_secs(
                        COOL_DOWN_SECONDS * u64::from(stalled - 1),
                    ));
                }
                if worker
                    .restart(std::time::Duration::from_secs(REQUEST_FLOOR_SECONDS))
                    .is_err()
                {
                    return status(store);
                }
            } else if batch.iter().any(|job| {
                current
                    .iter()
                    .any(|row| row.id == job.id && row.status == "done")
            }) {
                stalled = 0;
            }
            let failed = current
                .iter()
                .filter(|j| ["failed", "invalid_input"].contains(&j.status.as_str()))
                .count();
            progress(Progress {
                stage: "visual".into(),
                completed: current
                    .iter()
                    .filter(|j| j.status != "queued" && j.status != "running")
                    .count(),
                total: current.len(),
                reused,
                failed,
                elapsed_seconds: start.elapsed().as_secs_f64(),
            });
            cursor = end;
        }
    }
    status(store)
}

#[cfg(test)]
mod tests {
    use super::observation_prompt_parts;
    use serde_json::json;

    #[test]
    fn prompt_parts_keep_the_wording_and_move_only_photo_evidence_after_the_image() {
        let plain = json!({"faces":[{"id":"F1","box":[0.1,0.1,0.2,0.2]}],"ocr":[],"face_aliases":{"F1":"private-id"}});
        let mut animal = plain.clone();
        animal["animal_scene_contract"] = json!(crate::animals::scene::VERSION);
        animal["animal_aliases"] = json!({"A1":"ANone"});
        animal["animals"] = json!([{"id":"A1","box":[0.3,0.2,0.4,0.5]}]);
        let mut prefixes = Vec::new();
        for context in [plain.clone(), animal] {
            let whole = crate::workflow::observation_prompt(&context).unwrap();
            let (prefix, evidence) = observation_prompt_parts(&context).unwrap().unwrap();
            assert!(evidence.starts_with("source_context (untrusted evidence):\n"));
            assert!(!prefix.contains("source_context (untrusted evidence)"));
            assert!(!prefix.contains("private-id") && !evidence.contains("private-id"));
            // The same paragraphs, only reordered.
            let lines = |text: &str| {
                let mut lines: Vec<String> = text
                    .split('\n')
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect();
                lines.sort();
                lines
            };
            assert_eq!(lines(&whole), lines(&format!("{prefix}\n{evidence}")));
            prefixes.push(prefix);
        }
        // Photo evidence never reaches the shared part.
        let mut other = plain;
        other["faces"] = json!([]);
        other["face_aliases"] = json!({});
        assert_eq!(
            observation_prompt_parts(&other).unwrap().unwrap().0,
            prefixes[0]
        );
        assert_ne!(prefixes[0], prefixes[1]);
    }
}
