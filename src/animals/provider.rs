//! Explicitly prepared Core ML animal embeddings, never downloaded during analysis.
use super::identity::{Appearance, SceneEvidence};
use crate::model::digest;
use crate::{inventory, store::Store, worker::Worker};
use anyhow::Context;
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{
    cell::Cell,
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
};

pub const VERSION: &str = "animal-embedding-coreml-1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Crop {
    Body,
    Head,
    MaskedBody,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelFile {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: String,
    pub model_id: String,
    pub revision: String,
    pub source_weight_sha256: String,
    pub license: String,
    pub crop: Crop,
    pub preprocessing: String,
    pub dimensions: usize,
    pub input_name: String,
    pub output_name: String,
    pub package: String,
    pub files: Vec<ModelFile>,
}

pub struct Prepared {
    pub manifest: Manifest,
    pub generation: String,
    pub path: PathBuf,
}

pub fn status(store: &Store) -> Result<Value> {
    let Some(membership) = super::identity::current(store)? else {
        return Ok(
            json!({"status":"unavailable","reason":"No recurring animal identity generation prepared","individual_identity":"unavailable"}),
        );
    };
    Ok(if membership.production_ready {
        json!({"status":"available","generation":membership.generation,"policy_fingerprint":membership.policy_fingerprint,"groups":membership.groups.len(),"uncertain_associations":membership.uncertain.len()})
    } else {
        json!({"status":"partial","reason":"Provisional recurring-animal matches available; identity accuracy has not been benchmarked","generation":membership.generation,"individual_identity":"provisional","groups":membership.groups.len(),"uncertain_associations":membership.uncertain.len(),"empirical_quality":"unbenchmarked"})
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CropInput {
    pub observation_id: String,
    pub box_normalized: [f64; 4],
    pub crop: Crop,
    /// Head regions must be supported by an observed region, never guessed.
    pub crop_evidence_ids: BTreeSet<String>,
    pub scene: SceneEvidence,
}

/// Scoped to one dossier call on this Store's persistent connection. Its own
/// crop/cache commits leave data_version unchanged. Any external commit,
/// including a cosmetic edit or unrelated write, conservatively defers further
/// uncached crops; the next call can reuse successes under its fresh selection.
pub(crate) struct DossierGuard {
    external_revision: i64,
    changed: Cell<bool>,
}
impl DossierGuard {
    pub(crate) fn capture(store: &Store) -> Result<Self> {
        Ok(Self {
            external_revision: store.revision_token()?.0,
            changed: Cell::new(false),
        })
    }
    fn allows(&self, store: &Store) -> Result<bool> {
        if store.revision_token()?.0 != self.external_revision {
            self.changed.set(true);
        }
        Ok(!self.changed.get())
    }
    pub(crate) fn changed(&self) -> bool {
        self.changed.get()
    }
}

/// One resident native adapter, width one, at most 512 declared crops per revision.
/// Attempts and runtime reservations survive cancellation. Successful vectors are
/// keyed by appearance inputs, independent of later scene labels or names.
pub fn run(
    store: &Store,
    worker: &mut Worker,
    prepared: &Prepared,
    inputs: &[CropInput],
    visual_limit: u64,
) -> Result<Vec<Appearance>> {
    ensure!(
        worker.version == super::NATIVE,
        "Unsupported animal embedding worker"
    );
    run_inner(
        store,
        prepared,
        inputs,
        visual_limit,
        WorkerSlot::Existing(worker),
        "animal_appearances_current",
        None,
    )
}

/// Lazy startup is inside the first crop's durable 90-second reservation.
/// A completely cached run never starts a native process.
pub fn run_prepared(
    store: &Store,
    worker_path: &Path,
    prepared: &Prepared,
    inputs: &[CropInput],
    visual_limit: u64,
) -> Result<Vec<Appearance>> {
    run_to(
        store,
        worker_path,
        prepared,
        inputs,
        visual_limit,
        "animal_appearances_current",
        None,
    )
}

/// Keep a dossier subset separate until the caller atomically merges it with
/// cached preview appearances. Interruption must not replace the full catalog.
pub(crate) fn run_dossier_selection(
    store: &Store,
    worker_path: &Path,
    prepared: &Prepared,
    inputs: &[CropInput],
    visual_limit: u64,
    guard: &DossierGuard,
) -> Result<Vec<Appearance>> {
    run_to(
        store,
        worker_path,
        prepared,
        inputs,
        visual_limit,
        "animal_dossier_appearances_v1",
        Some(guard),
    )
}

pub(crate) fn run_preview(
    store: &Store,
    worker_path: &Path,
    prepared: &Prepared,
    inputs: &[CropInput],
    visual_limit: u64,
) -> Result<Vec<Appearance>> {
    run_to(
        store,
        worker_path,
        prepared,
        inputs,
        visual_limit,
        "animal_review_appearances_v1",
        None,
    )
}
fn run_to(
    store: &Store,
    worker_path: &Path,
    prepared: &Prepared,
    inputs: &[CropInput],
    visual_limit: u64,
    target: &str,
    guard: Option<&DossierGuard>,
) -> Result<Vec<Appearance>> {
    run_inner(
        store,
        prepared,
        inputs,
        visual_limit,
        WorkerSlot::Prepared {
            path: worker_path,
            worker: None,
            expected_digest: store
                .get_json::<Value>("fresh_pipeline")?
                .and_then(|pipeline| pipeline["native_digest"].as_str().map(str::to_owned))
                .filter(|pin| !pin.is_empty()),
        },
        target,
        guard,
    )
}

enum WorkerSlot<'a> {
    Existing(&'a mut Worker),
    Prepared {
        path: &'a Path,
        worker: Option<Worker>,
        expected_digest: Option<String>,
    },
}

fn matching_region(row: &Value, observation_id: &str, expected: &[f64; 4]) -> bool {
    // Foundation may encode a Double coordinate such as 0.0 as JSON integer 0.
    // Decimal parsing/encoding can also move an echoed fraction by one ULP.
    // Allow at most two representable steps, retaining the original crop/cache key.
    row["id"].as_str() == Some(observation_id)
        && super::valid_box(expected)
        && serde_json::from_value::<[f64; 4]>(row["box"].clone()).is_ok_and(|actual| {
            super::valid_box(&actual)
                && actual
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| a == b || a.to_bits().abs_diff(b.to_bits()) <= 2)
        })
}

impl WorkerSlot<'_> {
    fn get(&mut self, deadline: Duration) -> Result<&mut Worker> {
        let worker = match self {
            Self::Existing(worker) => worker,
            Self::Prepared {
                path,
                worker,
                expected_digest,
            } => {
                if worker.is_none() {
                    if let Some(pin) = expected_digest {
                        ensure!(
                            crate::visual::file_digest(path)? == *pin,
                            "Animal native worker differs from frozen pin"
                        );
                    }
                    *worker = Some(Worker::start_bounded(
                        path,
                        &[],
                        deadline.min(Duration::from_secs(10)),
                    )?);
                }
                worker.as_mut().unwrap()
            }
        };
        ensure!(
            worker.version == super::NATIVE,
            "Animal worker generation mismatch"
        );
        if !worker.is_alive()? {
            worker.restart(deadline.min(Duration::from_secs(10)))?;
        }
        Ok(worker)
    }
}

fn run_inner(
    store: &Store,
    prepared: &Prepared,
    inputs: &[CropInput],
    visual_limit: u64,
    mut worker_slot: WorkerSlot<'_>,
    target: &str,
    guard: Option<&DossierGuard>,
) -> Result<Vec<Appearance>> {
    ensure!(inputs.len() <= 512, "Oversized animal embedding request");
    ensure!(
        prepared.manifest.crop != Crop::MaskedBody,
        "Validated mask provider not prepared"
    );
    let detections: std::collections::BTreeMap<_, _> = super::detections(store)?
        .into_iter()
        .map(|d| (d.id.clone(), d))
        .collect();
    let inventory = store.inventory()?;
    let assets: std::collections::BTreeMap<_, _> = inventory
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a))
        .collect();
    store.write(|tx| {
        tx.execute("UPDATE observations SET status='failed',error='Interrupted animal embedding' WHERE stage='animal_embedding' AND status='running'",[])?;
        tx.execute("UPDATE runtime_ledger SET status='interrupted_upper_bound' WHERE status='running' AND detail LIKE 'animal-embedding-v1:%'",[])?;
        Ok(())
    })?;
    let mut output = Vec::new();
    let mut unique = BTreeSet::new();
    for input in inputs {
        ensure!(
            unique.insert(&input.observation_id),
            "Repeated animal embedding input"
        );
        let detection = detections
            .get(&input.observation_id)
            .context("Unknown animal observation")?;
        ensure!(
            input.crop == prepared.manifest.crop && super::valid_box(&input.box_normalized),
            "Animal crop does not match prepared configuration"
        );
        match input.crop {
            Crop::Body => ensure!(
                input.box_normalized == detection.box_normalized,
                "Body embedding must use the observed animal region"
            ),
            Crop::Head => ensure!(
                !input.crop_evidence_ids.is_empty(),
                "Head crop needs source region evidence"
            ),
            Crop::MaskedBody => anyhow::bail!("Validated mask provider not prepared"),
        }
        let asset = assets
            .get(detection.source_id.as_str())
            .context("Missing animal source")?;
        let id = digest(&serde_json::to_vec(&(
            &detection.id,
            &prepared.generation,
            input.box_normalized,
        ))?);
        let prior: Option<(String, i64, Option<String>)> = store
            .db
            .query_row(
                "SELECT status,attempts,body FROM observations WHERE request_id=?",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let body = if let Some((status, _, Some(body))) = &prior
            && status == "done"
        {
            serde_json::from_str::<Value>(body)?
        } else {
            if prior
                .as_ref()
                .is_some_and(|(status, attempt, _)| status == "blocked" || *attempt >= 2)
            {
                continue;
            }
            let deadline = (visual_limit as f64 - crate::visual::elapsed_seconds(store)?)
                .max(0.)
                .floor()
                .min(90.) as u64;
            if deadline == 0 {
                // Later crops may already have successful cached vectors.
                continue;
            }
            let attempt = prior.map_or(1, |p| p.1 + 1);
            let ledger=store.write(|tx| {
                // Eligibility is checked under the same writer that reserves
                // this attempt, so an already committed edit spends no work.
                if let Some(guard) = guard && !guard.allows(store)? {
                    return Ok(None);
                }
                tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts) VALUES(?,?,'animal_embedding',?,'running',?) ON CONFLICT(request_id) DO UPDATE SET status='running',attempts=excluded.attempts",params![id,detection.source_id,prepared.generation,attempt])?;
                tx.execute("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) VALUES('visual-native-source',?,?,'running',?)",params![SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64,deadline as i64*1000,format!("animal-embedding-v1:{id}")])?;
                Ok(Some(tx.last_insert_rowid()))
            })?;
            let Some(ledger) = ledger else {
                continue;
            };
            let started = Instant::now();
            let result = (|| -> Result<Value> {
                if let Some(guard) = guard {
                    ensure!(
                        guard.allows(store)?,
                        "Identity selection changed before animal startup"
                    );
                }
                let worker = worker_slot.get(Duration::from_secs(deadline))?;
                let source = inventory::extract(store, asset)?;
                let left = deadline.saturating_sub(started.elapsed().as_secs());
                ensure!(
                    left > 0,
                    "Animal embedding budget exhausted during source preparation"
                );
                // Startup/extraction can block long enough for live feedback.
                // Keep the spent startup charge, but do not send a stale crop.
                if let Some(guard) = guard {
                    ensure!(
                        guard.allows(store)?,
                        "Identity selection changed during animal preparation"
                    );
                }
                let response=worker.request(&json!({"operation":"animal-embed","path":source.path(),"source_hash":detection.source_id.strip_prefix('A').unwrap_or(&detection.source_id),"orientation_policy":"exif-once","animal_manifest":prepared.path,"animal_generation":prepared.generation,"regions":[{"id":input.observation_id,"box":input.box_normalized}]}),left)?;
                ensure!(
                    response["status"] == "complete"
                        && response["schema_version"] == VERSION
                        && response["generation"] == prepared.generation
                        && response["source_hash"]
                            == detection
                                .source_id
                                .strip_prefix('A')
                                .unwrap_or(&detection.source_id)
                        && response["orientation_policy"] == "exif-once",
                    "Invalid animal embedding envelope"
                );
                let rows = response["embeddings"]
                    .as_array()
                    .context("Missing animal embedding")?;
                ensure!(
                    rows.len() == 1
                        && matching_region(&rows[0], &input.observation_id, &input.box_normalized),
                    "Mismatched animal embedding region"
                );
                let vector: Vec<f64> = serde_json::from_value(rows[0]["vector"].clone())?;
                ensure!(
                    vector.len() == prepared.manifest.dimensions
                        && vector.iter().all(|v| v.is_finite())
                        && (vector.iter().map(|v| v * v).sum::<f64>() - 1.).abs() < 0.001,
                    "Invalid normalized animal embedding"
                );
                Ok(rows[0].clone())
            })();
            store.write(|tx| {
                tx.execute("UPDATE runtime_ledger SET status=?,elapsed_ms=? WHERE id=?",params![if result.is_ok(){"complete"}else{"failed"},started.elapsed().as_millis() as i64,ledger])?;
                match &result {Ok(body)=>{tx.execute("UPDATE observations SET status='done',body=?,error=NULL WHERE request_id=?",params![body.to_string(),id])?;},Err(e)=>{tx.execute("UPDATE observations SET status='failed',error=? WHERE request_id=?",params![format!("{e:#}"),id])?;}}
                Ok(())
            })?;
            let Ok(body) = result else {
                continue;
            };
            body
        };
        let species = detection
            .species_candidates
            .iter()
            .max_by(|a, b| a.score.total_cmp(&b.score).then(a.species.cmp(&b.species)))
            .context("No animal species")?
            .species
            .clone();
        output.push(Appearance {
            observation_id: detection.id.clone(),
            source_id: detection.source_id.clone(),
            species,
            day: asset.capture_day.clone(),
            generation: prepared.generation.clone(),
            box_normalized: detection.box_normalized,
            detection_confidence: detection.detection_confidence,
            scene: input.scene.clone(),
            vector: serde_json::from_value(body["vector"].clone())?,
        });
    }
    store.write(|tx| tx.set(target, &serde_json::to_string(&output)?))?;
    Ok(output)
}

pub fn prepare(path: &Path) -> Result<Prepared> {
    ensure!(
        std::fs::metadata(path)?.len() <= 128 * 1024,
        "Animal manifest exceeds limit"
    );
    let bytes = std::fs::read(path)?;
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    ensure!(
        manifest.version == VERSION
            && manifest.dimensions > 0
            && manifest.dimensions <= 8192
            && manifest.preprocessing == "rgb-224-scale-fill-imagenet-model-normalization-1",
        "Unsupported animal embedding manifest"
    );
    ensure!(
        !manifest.model_id.is_empty()
            && manifest.revision.len() == 40
            && manifest.source_weight_sha256.len() == 64
            && !manifest.license.is_empty(),
        "Unpinned animal model"
    );
    ensure!(
        !manifest.files.is_empty() && manifest.files.len() <= 64,
        "Invalid animal model files"
    );
    let root = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    let package = root.join(&manifest.package).canonicalize()?;
    ensure!(
        package.starts_with(&root) && package.is_dir(),
        "Animal model package escapes prepared root"
    );
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    for file in &manifest.files {
        ensure!(
            names.insert(&file.path) && file.sha256.len() == 64,
            "Invalid animal model file pin"
        );
        let full = root.join(&file.path).canonicalize()?;
        ensure!(
            full.starts_with(&package) && full.is_file(),
            "Animal model file escapes package"
        );
        let meta = std::fs::metadata(&full)?;
        total = total
            .checked_add(meta.len())
            .ok_or_else(|| anyhow::anyhow!("Animal model size overflow"))?;
        ensure!(
            total <= 512 * 1024 * 1024 && meta.len() == file.bytes,
            "Animal model exceeds frozen storage bound"
        );
        let mut source = std::fs::File::open(&full)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 65536];
        loop {
            let count = source.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        let actual = format!("{:x}", hasher.finalize());
        ensure!(actual == file.sha256, "Animal model digest mismatch");
    }
    Ok(Prepared {
        manifest,
        generation: digest(&bytes),
        path: path.canonicalize()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedding_region_echo_accepts_numeric_json_forms_and_rejects_mismatches() {
        let expected = [0.0, 0.0, 0.5, 1.0];
        let native: Value = serde_json::from_str(r#"{"id":"AN1","box":[0,0,0.5,1]}"#).unwrap();
        assert_ne!(native["box"], json!(expected));
        assert!(matching_region(&native, "AN1", &expected));
        assert!(!matching_region(&native, "AN2", &expected));
        for invalid in [
            json!([0.01, 0, 0.5, 1]),
            json!([0, 0, 0.5000000001, 1]),
            json!([0, 0, 0.5]),
            json!([0, 0, 0.5, 1, 0]),
            json!([0, 0, null, 1]),
            json!([0, 0, 0, 1]),
            json!([0, -0.1, 0.5, 1]),
            json!([0, 0, 0.5, 2]),
        ] {
            assert!(!matching_region(
                &json!({"id":"AN1","box":invalid}),
                "AN1",
                &expected
            ));
        }
    }

    #[test]
    fn embedding_region_echo_bounds_fractional_roundtrip_drift() {
        // Generic mathematical coordinates; no private photo data is needed.
        let expected: [f64; 4] = [0.1, 0.2, 0.3, 0.4];
        for coordinate in 0..4 {
            for steps in 1..=3 {
                for increase in [false, true] {
                    let mut actual = expected;
                    let bits = expected[coordinate].to_bits();
                    actual[coordinate] =
                        f64::from_bits(if increase { bits + steps } else { bits - steps });
                    let response = json!({"id":"AN1","box":actual});
                    assert_eq!(matching_region(&response, "AN1", &expected), steps <= 2);
                    assert!(!matching_region(&response, "AN2", &expected));
                }
            }
        }
        assert!(matching_region(
            &json!({"id":"AN1","box":[-0.0, 0, 0.5, 1]}),
            "AN1",
            &[0.0, 0.0, 0.5, 1.0]
        ));
    }
}
