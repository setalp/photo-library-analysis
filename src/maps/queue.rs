use super::{
    InstalledPack, LOGICAL_HEIGHT, LOGICAL_WIDTH, MAP_POLICY, MapFeature, RENDERER_VERSION,
    SpatialExtent, Viewport, sha256_file,
};
use crate::store::{Store, WriteSession, atomic_write};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const KIND: &str = "map-work-v1";
const ALLOWANCE_MS: u64 = 300_000;
const CHECKPOINT_MS: u64 = 30_000;
const REQUEST_MS: u64 = 10_000;
pub(crate) const MAX_MAP_TARGETS: usize = 10_000;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapTarget {
    pub id: String,
    pub site_id: String,
    pub extent: SpatialExtent,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapRenderer {
    pub path: PathBuf,
    pub sha256: String,
    pub version: String,
}
impl MapRenderer {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            path: path.into(),
            sha256: sha256_file(path)?,
            version: RENDERER_VERSION.into(),
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MapCardState {
    Ready,
    MissingGeometry,
    MissingPack,
    RendererUnavailable,
    RenderDeferred,
    RenderFailed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapArtifact {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub scale: u8,
    pub render_input_hash: String,
    pub renderer_sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapCard {
    pub target_id: String,
    pub site_id: String,
    pub state: MapCardState,
    pub reason: Option<String>,
    pub viewport: Option<Viewport>,
    pub render_input_hash: Option<String>,
    pub pack_manifest_hash: Option<String>,
    pub attribution: Vec<String>,
    pub artifacts: Vec<MapArtifact>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MapWorkState {
    Pending,
    Running,
    Paused,
    Complete,
    Exhausted,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapWorkStatus {
    pub schema_version: String,
    pub publication_id: String,
    pub state: MapWorkState,
    pub pending: usize,
    pub terminal: usize,
    pub remaining_ms: u64,
    pub allowance_generation: u32,
    pub latest_map_publication_id: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct RenderInput {
    schema_version: String,
    renderer_version: String,
    renderer_sha256: String,
    pack_manifest_hash: String,
    viewport: Viewport,
    marker: Option<super::Coordinate>,
    footprint: Vec<super::Coordinate>,
    logical_width: u32,
    logical_height: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JobState {
    Pending,
    Running,
    Complete,
    Failed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Job {
    input: RenderInput,
    attempts: u8,
    state: JobState,
    reserved_ms: u64,
    charged_ms: u64,
    artifacts: Vec<MapArtifact>,
    error: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Queue {
    schema_version: String,
    policy: String,
    state: MapWorkState,
    remaining_ms: u64,
    allowance_generation: u32,
    jobs: BTreeMap<String, Job>,
    publications: BTreeMap<String, Vec<MapCard>>,
    #[serde(default)]
    plan_inputs: BTreeMap<String, String>,
    latest_map_publication_id: Option<String>,
}
impl Default for Queue {
    fn default() -> Self {
        Self {
            schema_version: KIND.into(),
            policy: MAP_POLICY.into(),
            state: MapWorkState::Pending,
            remaining_ms: ALLOWANCE_MS,
            allowance_generation: 0,
            jobs: BTreeMap::new(),
            publications: BTreeMap::new(),
            plan_inputs: BTreeMap::new(),
            latest_map_publication_id: None,
        }
    }
}
fn ledger_id(store: &Store) -> String {
    format!("{KIND}-{}", store.run_id)
}
fn parse(body: Option<String>) -> Result<Queue> {
    let q = body
        .map(|b| serde_json::from_str::<Queue>(&b))
        .transpose()?
        .unwrap_or_default();
    ensure!(
        q.schema_version == KIND && q.policy == MAP_POLICY,
        "Unsupported map queue schema"
    );
    Ok(q)
}
fn load(store: &Store) -> Result<Queue> {
    let snapshot = store.snapshot()?;
    parse(
        snapshot
            .query_row(
                "SELECT body FROM derived_plans WHERE id=? AND kind=?",
                params![ledger_id(store), KIND],
                |r| r.get(0),
            )
            .optional()?,
    )
}
fn mutate<T>(store: &Store, f: impl FnOnce(&mut Queue) -> Result<T>) -> Result<T> {
    store.write(|w| {
        let mut q = parse(
            w.query_row(
                "SELECT body FROM derived_plans WHERE id=? AND kind=?",
                params![ledger_id(store), KIND],
                |r| r.get(0),
            )
            .optional()?,
        )?;
        let result = f(&mut q)?;
        save(w, &q)?;
        Ok(result)
    })
}
fn save(w: &WriteSession<'_>, q: &Queue) -> Result<()> {
    let body = serde_json::to_string(q)?;
    w.execute("INSERT INTO derived_plans(id,kind,revision,body) VALUES(?,?,?,?) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,body=excluded.body",params![ledger_id(w.store()),KIND,crate::model::digest(body.as_bytes()),body])?;
    Ok(())
}
fn state(q: &mut Queue) {
    if q.state == MapWorkState::Paused {
        return;
    }
    let pending = q
        .jobs
        .values()
        .any(|j| matches!(j.state, JobState::Pending | JobState::Running));
    q.state = if !pending && q.jobs.values().any(|j| matches!(j.state, JobState::Failed)) {
        MapWorkState::Exhausted
    } else if !pending {
        MapWorkState::Complete
    } else if q.remaining_ms == 0 {
        MapWorkState::Exhausted
    } else {
        MapWorkState::Pending
    };
}
fn status(q: &Queue, pub_id: &str) -> MapWorkStatus {
    let keys = publication_keys(q, pub_id);
    let jobs: Vec<_> = q
        .jobs
        .iter()
        .filter(|(key, _)| keys.contains(*key))
        .map(|(_, job)| job)
        .collect();
    let pending = jobs
        .iter()
        .filter(|j| matches!(j.state, JobState::Pending | JobState::Running))
        .count();
    let state = if q.state == MapWorkState::Paused {
        MapWorkState::Paused
    } else if jobs.iter().any(|j| matches!(j.state, JobState::Running)) {
        MapWorkState::Running
    } else if pending > 0 && q.remaining_ms > 0 {
        MapWorkState::Pending
    } else if pending > 0 || jobs.iter().any(|j| matches!(j.state, JobState::Failed)) {
        MapWorkState::Exhausted
    } else {
        MapWorkState::Complete
    };
    MapWorkStatus {
        schema_version: KIND.into(),
        publication_id: pub_id.into(),
        state,
        pending,
        terminal: jobs
            .iter()
            .filter(|j| matches!(j.state, JobState::Complete | JobState::Failed))
            .count(),
        remaining_ms: q.remaining_ms,
        allowance_generation: q.allowance_generation,
        latest_map_publication_id: q.latest_map_publication_id.clone(),
    }
}
fn publication_keys(q: &Queue, pub_id: &str) -> BTreeSet<String> {
    q.publications
        .get(pub_id)
        .into_iter()
        .flatten()
        .filter_map(|c| c.render_input_hash.clone())
        .collect()
}

/// Read only the selected publication's validated renderer pin. Unrelated
/// historical jobs may legitimately use a different renderer.
pub(crate) fn saved_renderer_pin(
    store: &Store,
    publication_id: &str,
) -> Result<Option<(String, String)>> {
    renderer_pin(&load(store)?, publication_id)
}
fn renderer_pin(q: &Queue, publication_id: &str) -> Result<Option<(String, String)>> {
    let mut pins = BTreeSet::new();
    for key in publication_keys(q, publication_id) {
        let job = q
            .jobs
            .get(&key)
            .context("Saved map renderer job is missing")?;
        ensure!(
            key == crate::model::digest(&serde_json::to_vec(&job.input)?)
                && job.input.schema_version == "atlas-map-render-v1"
                && job.input.renderer_version == RENDERER_VERSION
                && job.input.logical_width == LOGICAL_WIDTH
                && job.input.logical_height == LOGICAL_HEIGHT,
            "Saved map renderer input pin is invalid or unsupported"
        );
        pins.insert((
            job.input.renderer_sha256.clone(),
            job.input.renderer_version.clone(),
        ));
    }
    ensure!(
        pins.len() <= 1,
        "Saved map publication has conflicting renderer pins"
    );
    Ok(pins.into_iter().next())
}

#[cfg(test)]
pub(crate) fn test_render_input_key(value: &serde_json::Value) -> Result<String> {
    let input: RenderInput = serde_json::from_value(value.clone())?;
    Ok(crate::model::digest(&serde_json::to_vec(&input)?))
}
fn artifacts_intact(store: &Store, artifacts: &[MapArtifact]) -> bool {
    artifacts.len() == 2
        && artifacts.iter().all(|a| {
            let path = store.root.join(&a.path);
            fs::metadata(&path).is_ok_and(|m| m.len() == a.bytes)
                && sha256_file(&path).is_ok_and(|hash| hash == a.sha256)
        })
}

/// Save targets before publication. The caller freezes returned cards into the
/// immutable publication; subsequent queue changes never edit that snapshot.
pub fn plan_maps(
    store: &Store,
    publication_id: &str,
    targets: &[MapTarget],
    packs_root: &Path,
    renderer: Option<&MapRenderer>,
) -> Result<MapWorkStatus> {
    let packs = super::packs::map_catalog(packs_root)?;
    plan_with_catalog(store, publication_id, targets, &packs, renderer)
}

pub(crate) fn plan_with_catalog(
    store: &Store,
    publication_id: &str,
    targets: &[MapTarget],
    packs: &[InstalledPack],
    renderer: Option<&MapRenderer>,
) -> Result<MapWorkStatus> {
    ensure!(
        !publication_id.is_empty()
            && publication_id.len() <= 160
            && targets.len() <= MAX_MAP_TARGETS,
        "Invalid map publication targets"
    );
    // Bind immutable inputs, independent of card formatting, queue capacity
    // and render state on a later export. Paths can move without changing pins.
    // Match geographic queue identity across JSON numeric round trips.
    let manifests: Vec<_> = packs.iter().map(|p| &p.manifest_hash).collect();
    let digest = crate::prediction::fingerprint(&(
        MAP_POLICY,
        super::VIEWPORT_POLICY,
        targets,
        &manifests,
        renderer.map(|r| (&r.sha256, &r.version)),
    ))?;
    mutate(store, |q| {
        // 0.4.0 geographic plans already bound the complete inputs in the
        // queue ID, before plan_inputs existed. Recompute that exact ID, then
        // adopt the saved render inputs without refitting rounded viewports.
        // Arbitrary publication IDs still require the full legacy card check.
        let pinned = if let Some(saved) = q.plan_inputs.get(publication_id) {
            ensure!(
                saved == &digest,
                "Map targets for a saved publication cannot change"
            );
            true
        } else {
            q.publications.contains_key(publication_id)
                && publication_id
                    == crate::prediction::geographic::queue_id(
                        targets,
                        &crate::prediction::fingerprint(&manifests)?,
                        renderer,
                    )?
        };
        if pinned {
            if let Some((sha, version)) = renderer_pin(q, publication_id)? {
                ensure!(
                    renderer.is_some_and(|r| r.sha256 == sha && r.version == version),
                    "Saved renderer differs from the map plan"
                );
            }
            let cards = q
                .publications
                .get(publication_id)
                .context("Missing planned map publication")?;
            ensure!(
                cards.len() == targets.len()
                    && cards
                        .iter()
                        .zip(targets)
                        .all(|(card, target)| card.target_id == target.id
                            && card.site_id == target.site_id
                            && card.render_input_hash.as_ref().is_none_or(|key| {
                                q.jobs.get(key).is_some_and(|job| {
                                    card.pack_manifest_hash.as_ref()
                                        == Some(&job.input.pack_manifest_hash)
                                        && manifests.contains(&&job.input.pack_manifest_hash)
                                })
                            })),
                "Incomplete saved map plan"
            );
            q.plan_inputs.insert(publication_id.into(), digest);
            return Ok(status(q, publication_id));
        }
        let mut cards = vec![];
        for target in targets {
            let mut card = MapCard {
                target_id: target.id.clone(),
                site_id: target.site_id.clone(),
                state: MapCardState::RenderDeferred,
                reason: None,
                viewport: None,
                render_input_hash: None,
                pack_manifest_hash: None,
                attribution: vec![],
                artifacts: vec![],
            };
            let viewport = match Viewport::fit(&target.extent) {
                Ok(Some(v)) => v,
                Ok(None) => {
                    card.state = MapCardState::MissingGeometry;
                    card.reason = Some(
                        "No supported geometry; source-backed location text remains available"
                            .into(),
                    );
                    cards.push(card);
                    continue;
                }
                Err(error) => {
                    card.state = MapCardState::MissingGeometry;
                    card.reason = Some(error.to_string());
                    cards.push(card);
                    continue;
                }
            };
            card.viewport = Some(viewport.clone());
            let Some(pack) = packs.iter().find(|p| p.supports(&viewport)) else {
                card.state = MapCardState::MissingPack;
                card.reason = Some("Install a detailed regional pack covering this view".into());
                cards.push(card);
                continue;
            };
            card.pack_manifest_hash = Some(pack.manifest_hash.clone());
            card.attribution = pack
                .manifest
                .sources
                .iter()
                .map(|s| s.attribution.clone())
                .collect();
            let Some(renderer) = renderer else {
                card.state = MapCardState::RendererUnavailable;
                card.reason = Some("The compatible local map renderer is unavailable".into());
                cards.push(card);
                continue;
            };
            let input = RenderInput {
                schema_version: "atlas-map-render-v1".into(),
                renderer_version: renderer.version.clone(),
                renderer_sha256: renderer.sha256.clone(),
                pack_manifest_hash: pack.manifest_hash.clone(),
                viewport,
                marker: target.extent.coordinate,
                footprint: if target.extent.framing_only {
                    vec![]
                } else {
                    target.extent.geometry.clone()
                },
                logical_width: LOGICAL_WIDTH,
                logical_height: LOGICAL_HEIGHT,
            };
            let input = super::stable_json(input)?;
            let key = crate::model::digest(&serde_json::to_vec(&input)?);
            if !q.jobs.contains_key(&key) && q.jobs.len() >= MAX_MAP_TARGETS {
                card.reason = Some("Map queue coverage capped at 10,000 unique views".into());
                cards.push(card);
                continue;
            }
            card.render_input_hash = Some(key.clone());
            q.jobs.entry(key).or_insert(Job {
                input,
                attempts: 0,
                state: JobState::Pending,
                reserved_ms: 0,
                charged_ms: 0,
                artifacts: vec![],
                error: None,
            });
            cards.push(card);
        }
        if let Some(previous) = q.publications.get(publication_id) {
            ensure!(
                crate::prediction::fingerprint(previous)?
                    == crate::prediction::fingerprint(&cards)?,
                "Map targets for a saved publication cannot change"
            );
        } else {
            q.publications.insert(publication_id.into(), cards);
        }
        q.plan_inputs.insert(publication_id.into(), digest);
        state(q);
        Ok(status(q, publication_id))
    })
}
pub fn map_work_status(store: &Store, publication_id: &str) -> Result<MapWorkStatus> {
    let q = load(store)?;
    ensure!(
        q.publications.contains_key(publication_id),
        "Missing saved map publication"
    );
    Ok(status(&q, publication_id))
}
pub fn map_cards(store: &Store, publication_id: &str) -> Result<Vec<MapCard>> {
    let q = load(store)?;
    let mut cards = q
        .publications
        .get(publication_id)
        .context("Missing saved map publication")?
        .clone();
    for card in &mut cards {
        if let Some(key) = &card.render_input_hash {
            let job = q.jobs.get(key).context("Missing map job")?;
            match job.state {
                JobState::Complete => {
                    if artifacts_intact(store, &job.artifacts) {
                        card.state = MapCardState::Ready;
                        card.artifacts = job.artifacts.clone();
                    } else {
                        card.state = MapCardState::RenderFailed;
                        card.reason =
                            Some("Saved map artifact unavailable or hash mismatch".into());
                    }
                }
                JobState::Failed => {
                    card.state = MapCardState::RenderFailed;
                    card.reason = job.error.clone();
                }
                _ => {
                    card.state = MapCardState::RenderDeferred;
                    card.reason = Some("Detailed map queued within the saved map allowance".into());
                }
            }
        }
    }
    Ok(cards)
}
/// Call only after the parent commits an immutable replacement publication.
pub fn record_map_publication(store: &Store, publication_id: &str) -> Result<()> {
    mutate(store, |q| {
        q.latest_map_publication_id = Some(publication_id.into());
        Ok(())
    })
}
/// Attach the same immutable target inputs to a newly committed map revision,
/// allowing status/recovery by its public ID without changing old bindings.
pub fn bind_map_publication(store: &Store, planned_id: &str, committed_id: &str) -> Result<()> {
    mutate(store, |q| {
        let targets = q
            .publications
            .get(planned_id)
            .context("Missing planned map publication")?
            .clone();
        if let Some(existing) = q.publications.get(committed_id) {
            ensure!(
                crate::prediction::fingerprint(existing)?
                    == crate::prediction::fingerprint(&targets)?,
                "Committed map publication target mismatch"
            );
        } else {
            q.publications.insert(committed_id.into(), targets);
        }
        q.latest_map_publication_id = Some(committed_id.into());
        Ok(())
    })
}
pub fn pause_maps(store: &Store) -> Result<()> {
    mutate(store, |q| {
        q.state = MapWorkState::Paused;
        Ok(())
    })
}
/// Regional preparation can stop before any render queue is bound.
pub fn pause_map_preparation(store: &Store, publication_id: &str) -> Result<MapWorkStatus> {
    mutate(store, |q| {
        q.state = MapWorkState::Paused;
        Ok(status(q, publication_id))
    })
}
pub fn resume_maps(store: &Store) -> Result<()> {
    mutate(store, |q| {
        if q.state == MapWorkState::Paused {
            q.state = MapWorkState::Pending;
            state(q);
        }
        Ok(())
    })
}

/// One bounded checkpoint. A new allowance is an explicit map-only operation;
/// inference state, sample, analysis budgets and conclusions are untouched.
pub fn prepare_maps(
    store: &Store,
    publication_id: &str,
    packs_root: &Path,
    renderer: &MapRenderer,
    new_allowance: bool,
    cancelled: &AtomicBool,
) -> Result<MapWorkStatus> {
    let checkpoint = Instant::now();
    ensure!(
        sha256_file(&renderer.path)? == renderer.sha256,
        "Map worker changed"
    );
    if let Some((hash, version)) = saved_renderer_pin(store, publication_id)? {
        ensure!(
            hash == renderer.sha256 && version == renderer.version,
            "Compatible saved map renderer unavailable: worker pin mismatch"
        );
    }
    let packs = super::packs::map_catalog(packs_root)?;
    // Verify immutable receipts outside the writer. Repair is explicit and
    // creates new artifact paths; historical publication receipts stay intact.
    let saved = load(store)?;
    let required = publication_keys(&saved, publication_id);
    let broken: Vec<_> = saved
        .jobs
        .iter()
        .filter(|(key, job)| {
            required.contains(*key)
                && matches!(job.state, JobState::Complete)
                && !artifacts_intact(store, &job.artifacts)
        })
        .map(|(key, _)| key.clone())
        .collect();
    mutate(store, |q| {
        ensure!(
            q.publications.contains_key(publication_id),
            "Missing saved map publication"
        );
        for job in q.jobs.values_mut() {
            if matches!(job.state, JobState::Running) {
                job.charged_ms = job.charged_ms.saturating_add(job.reserved_ms);
                job.reserved_ms = 0;
                job.state = if job.attempts < 2 {
                    JobState::Pending
                } else {
                    JobState::Failed
                };
                job.error = Some("Interrupted map request charged its reserved deadline".into());
            }
        }
        for key in &broken {
            if let Some(job) = q.jobs.get_mut(key) {
                job.state = JobState::Failed;
                job.error=Some("Saved map artifact missing or damaged; explicit map allowance required to prepare replacement artifacts".into());
            }
        }
        state(q);
        if new_allowance {
            ensure!(
                q.remaining_ms == 0 || status(q, publication_id).state == MapWorkState::Exhausted,
                "Fresh map allowance requires exhausted work"
            );
            q.remaining_ms = ALLOWANCE_MS;
            q.allowance_generation += 1;
            q.state = MapWorkState::Pending;
            for job in q
                .jobs
                .iter_mut()
                .filter(|(key, _)| required.contains(*key))
                .map(|(_, job)| job)
            {
                if !matches!(job.state, JobState::Complete) {
                    job.state = JobState::Pending;
                    job.attempts = 0;
                }
            }
        }
        state(q);
        Ok(())
    })?;
    let mut completed = 0;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            pause_maps(store)?;
            break;
        }
        let elapsed = checkpoint.elapsed().as_millis() as u64;
        if elapsed >= CHECKPOINT_MS || completed >= 12 {
            break;
        }
        let selected = mutate(store, |q| {
            if q.state == MapWorkState::Paused || q.remaining_ms == 0 {
                return Ok(None);
            }
            let Some((key, job)) = q.jobs.iter_mut().find(|(key, j)| {
                required.contains(*key) && matches!(j.state, JobState::Pending) && j.attempts < 2
            }) else {
                state(q);
                return Ok(None);
            };
            let deadline = REQUEST_MS.min(q.remaining_ms).min(CHECKPOINT_MS - elapsed);
            if deadline == 0 {
                return Ok(None);
            }
            job.attempts += 1;
            job.reserved_ms = deadline;
            job.state = JobState::Running;
            q.remaining_ms -= deadline;
            q.state = MapWorkState::Running;
            Ok(Some((
                key.clone(),
                job.input.clone(),
                deadline,
                !job.artifacts.is_empty(),
            )))
        })?;
        let Some((key, input, deadline, repair)) = selected else {
            break;
        };
        completed += 1;
        let started = Instant::now();
        let result = render(
            store,
            &key,
            &input,
            &packs,
            renderer,
            Duration::from_millis(deadline),
            cancelled,
            repair,
        );
        let charged = (started.elapsed().as_millis() as u64).max(1);
        mutate(store, |q| {
            let job = q.jobs.get_mut(&key).context("Missing reserved map job")?;
            ensure!(
                matches!(job.state, JobState::Running) && job.reserved_ms == deadline,
                "Map reservation changed"
            );
            q.remaining_ms = q
                .remaining_ms
                .saturating_add(deadline)
                .saturating_sub(charged);
            job.charged_ms = job.charged_ms.saturating_add(charged);
            job.reserved_ms = 0;
            match result {
                Ok(artifacts) => {
                    job.state = JobState::Complete;
                    job.artifacts = artifacts;
                    job.error = None;
                }
                Err(error) => {
                    job.error = Some(error.to_string());
                    job.state = if job.attempts < 2 {
                        JobState::Pending
                    } else {
                        JobState::Failed
                    };
                }
            }
            if cancelled.load(Ordering::Relaxed) {
                q.state = MapWorkState::Paused;
            } else {
                q.state = MapWorkState::Pending;
                state(q);
            }
            Ok(())
        })?;
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
    }
    map_work_status(store, publication_id)
}

#[derive(Serialize)]
struct WorkerRequest<'a> {
    schema_version: &'static str,
    render_input_hash: &'a str,
    viewport: &'a Viewport,
    marker: Option<super::Coordinate>,
    footprint: &'a [super::Coordinate],
    logical_width: u32,
    logical_height: u32,
    features: Vec<MapFeature>,
    font_paths: Vec<PathBuf>,
    font_postscript_name: &'a str,
    style_path: PathBuf,
    output_directory: PathBuf,
    attribution: Vec<String>,
}
#[allow(clippy::too_many_arguments)]
fn render(
    store: &Store,
    key: &str,
    input: &RenderInput,
    packs: &[InstalledPack],
    renderer: &MapRenderer,
    deadline: Duration,
    cancelled: &AtomicBool,
    repair: bool,
) -> Result<Vec<MapArtifact>> {
    let started = Instant::now();
    ensure!(
        input.renderer_sha256 == renderer.sha256 && input.renderer_version == renderer.version,
        "Map worker pin mismatch"
    );
    let pack = packs
        .iter()
        .find(|p| p.manifest_hash == input.pack_manifest_hash)
        .context("Pinned regional pack unavailable")?;
    let _pack_lease = pack.lease()?;
    super::packs::open_pack_until(&pack.directory, Some(started + deadline), Some(cancelled))?;
    let root = store.root.join("map-artifacts");
    fs::create_dir_all(&root)?;
    let mut destination = root.join(key);
    if !repair
        && destination.exists()
        && let Ok(saved) = verify_artifacts(&store.root, key, &input.renderer_sha256, &destination)
    {
        return Ok(saved);
    }
    let stage = tempfile::Builder::new()
        .prefix("map-render-")
        .tempdir_in(&root)?;
    if repair || destination.exists() {
        destination = root.join(format!(
            "{key}-replacement-{}",
            stage
                .path()
                .file_name()
                .context("Map staging identity missing")?
                .to_string_lossy()
        ));
    }
    let request = WorkerRequest {
        schema_version: "atlas-map-render-v1",
        render_input_hash: key,
        viewport: &input.viewport,
        marker: input.marker,
        footprint: &input.footprint,
        logical_width: LOGICAL_WIDTH,
        logical_height: LOGICAL_HEIGHT,
        features: pack.features_until(
            input.viewport.bounds,
            20_000,
            started + deadline,
            cancelled,
        )?,
        font_paths: pack.font_paths()?,
        font_postscript_name: &pack.manifest.font_postscript_name,
        style_path: pack.resource("style")?,
        output_directory: stage.path().into(),
        attribution: pack
            .manifest
            .sources
            .iter()
            .map(|s| s.attribution.clone())
            .collect(),
    };
    let request_path = stage.path().join("request.json");
    let bytes = serde_json::to_vec(&request)?;
    ensure!(bytes.len() <= 32 * 1024 * 1024, "Map request exceeds limit");
    atomic_write(&request_path, &bytes)?;
    ensure!(
        started.elapsed() < deadline && !cancelled.load(Ordering::Relaxed),
        "Map preparation exceeded deadline or was cancelled"
    );
    let mut child = Command::new(&renderer.path)
        .arg(&request_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Cannot start local map renderer")?;
    let result = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if cancelled.load(Ordering::Relaxed) || started.elapsed() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Map rendering cancelled or deadline exceeded");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    ensure!(result.success(), "Local map renderer failed");
    // Installation is immutable, but also detect external changes or removal
    // while native rendering was in flight before adopting the staged pixels.
    ensure!(
        super::packs::open_pack_until(&pack.directory, Some(started + deadline), Some(cancelled))?
            .manifest_hash
            == input.pack_manifest_hash,
        "Regional map inputs changed during rendering"
    );
    let response: serde_json::Value =
        serde_json::from_slice(&fs::read(stage.path().join("result.json"))?)?;
    ensure!(
        response["schema_version"] == "atlas-map-render-v1" && response["render_input_hash"] == key,
        "Map render-input mismatch"
    );
    fs::remove_file(request_path)?;
    // Validate before publishing the immutable artifact directory.
    for scale in [1u8, 2] {
        verify_png(
            &stage.path().join(format!("map-{scale}x.png")),
            LOGICAL_WIDTH * scale as u32,
            LOGICAL_HEIGHT * scale as u32,
        )?;
    }
    atomic_write(
        &stage.path().join("input.json"),
        &serde_json::to_vec(input)?,
    )?;
    let directory_name = destination
        .file_name()
        .context("Missing map artifact directory")?
        .to_string_lossy();
    let records = artifact_records(key, &input.renderer_sha256, stage.path(), &directory_name)?;
    atomic_write(
        &stage.path().join("artifacts.json"),
        &serde_json::to_vec(&records)?,
    )?;
    fs::rename(stage.path(), &destination)?;
    verify_artifacts(&store.root, key, &input.renderer_sha256, &destination)
}
fn verify_png(path: &Path, width: u32, height: u32) -> Result<()> {
    ensure!(
        fs::metadata(path)?.len() <= 8 * 1024 * 1024,
        "Map snapshot exceeds limit"
    );
    let data = fs::read(path)?;
    ensure!(data.len() >= 57, "Incomplete PNG snapshot");
    let header = &data[..24];
    ensure!(
        &header[..8] == b"\x89PNG\r\n\x1a\n"
            && &header[12..16] == b"IHDR"
            && u32::from_be_bytes(header[16..20].try_into()?) == width
            && u32::from_be_bytes(header[20..24].try_into()?) == height,
        "Invalid map snapshot dimensions"
    );
    let mut offset = 8usize;
    let mut saw_data = false;
    let mut saw_end = false;
    while offset < data.len() {
        ensure!(offset + 12 <= data.len(), "Truncated PNG chunk");
        let length = u32::from_be_bytes(data[offset..offset + 4].try_into()?) as usize;
        let end = offset
            .checked_add(12 + length)
            .context("PNG chunk overflow")?;
        ensure!(end <= data.len(), "Truncated PNG data");
        let kind = &data[offset + 4..offset + 8];
        let mut crc = 0xffff_ffffu32;
        for byte in &data[offset + 4..end - 4] {
            crc ^= *byte as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb8_8320 } else { 0 };
            }
        }
        ensure!(
            !crc == u32::from_be_bytes(data[end - 4..end].try_into()?),
            "PNG checksum mismatch"
        );
        if kind == b"IDAT" && length > 0 {
            saw_data = true;
        }
        if kind == b"IEND" {
            ensure!(length == 0 && end == data.len(), "Invalid PNG terminator");
            saw_end = true;
        }
        offset = end;
    }
    ensure!(saw_data && saw_end, "Incomplete PNG image");
    Ok(())
}
fn verify_artifacts(
    _root: &Path,
    key: &str,
    worker_hash: &str,
    directory: &Path,
) -> Result<Vec<MapArtifact>> {
    let input: RenderInput = serde_json::from_slice(&fs::read(directory.join("input.json"))?)?;
    ensure!(
        crate::model::digest(&serde_json::to_vec(&input)?) == key
            && input.renderer_sha256 == worker_hash,
        "Saved map input mismatch"
    );
    let records: Vec<MapArtifact> =
        serde_json::from_slice(&fs::read(directory.join("artifacts.json"))?)?;
    let current = artifact_records(
        key,
        worker_hash,
        directory,
        &directory
            .file_name()
            .context("Missing map directory")?
            .to_string_lossy(),
    )?;
    ensure!(
        serde_json::to_value(&records)? == serde_json::to_value(&current)?,
        "Saved map artifact hash mismatch"
    );
    Ok(records)
}
fn artifact_records(
    key: &str,
    worker_hash: &str,
    directory: &Path,
    directory_name: &str,
) -> Result<Vec<MapArtifact>> {
    let mut result = vec![];
    for scale in [1u8, 2] {
        let path = directory.join(format!("map-{scale}x.png"));
        ensure!(
            !fs::symlink_metadata(&path)?.file_type().is_symlink(),
            "Map artifact symlink rejected"
        );
        let (width, height) = (LOGICAL_WIDTH * scale as u32, LOGICAL_HEIGHT * scale as u32);
        verify_png(&path, width, height)?;
        result.push(MapArtifact {
            path: format!("map-artifacts/{directory_name}/map-{scale}x.png"),
            sha256: sha256_file(&path)?,
            bytes: fs::metadata(path)?.len(),
            width,
            height,
            scale,
            render_input_hash: key.into(),
            renderer_sha256: worker_hash.into(),
        });
    }
    Ok(result)
}
