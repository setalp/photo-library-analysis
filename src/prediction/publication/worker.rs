//! Recover a moved bundle's map worker without changing saved render inputs.
use crate::{maps, store::Store};
use anyhow::{Context, Result, bail, ensure};
use std::{io::ErrorKind, path::Path};

#[derive(Debug, PartialEq, Eq)]
struct Selection {
    path: Option<String>,
    plan: Option<String>,
    latest: Option<String>,
    pin: Option<(String, String)>,
    unpinned_plan: bool,
}

fn selection(store: &Store, requested: Option<&str>) -> Result<Selection> {
    let _snapshot = store.snapshot()?;
    let path = store.get("dossier_map_worker")?;
    let plan = store.get("dossier_map_plan")?;
    let latest = store.get("dossier_latest")?;
    let prepared = plan
        .as_deref()
        .map(serde_json::from_str::<super::PreparedMaps>)
        .transpose()?;
    let mut pin = None;
    // Check the requested bound publication as well as the current plan. A
    // different historical queue does not authorize repinning current work.
    for id in requested
        .into_iter()
        .chain(prepared.as_ref().map(|p| p.plan.queue_id.as_str()))
        .chain(
            latest
                .as_deref()
                .filter(|_| requested.is_none() && prepared.is_none()),
        )
    {
        if let Some(found) = maps::saved_renderer_pin(store, id)? {
            ensure!(
                pin.as_ref().is_none_or(|existing| existing == &found),
                "Compatible saved map renderer unavailable: selected queues have different pins"
            );
            pin = Some(found);
        }
    }
    // A plan containing only missing-pack or missing-geometry cards has a
    // saved locator but no render jobs that pin its bytes. Require the planned
    // target binding to exist so a missing receipt cannot authorize recovery.
    let unpinned_plan = pin.is_none()
        && prepared
            .as_ref()
            .is_some_and(|p| maps::map_work_status(store, &p.plan.queue_id).is_ok());
    Ok(Selection {
        path,
        plan,
        latest,
        pin,
        unpinned_plan,
    })
}

fn missing(path: &Path) -> Result<bool> {
    match std::fs::metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.is_file(),
                "Saved map renderer is not a regular file"
            );
            Ok(false)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error).context("Cannot inspect saved map renderer"),
    }
}

fn compatible(renderer: &maps::MapRenderer, pin: &Option<(String, String)>) -> Result<()> {
    if let Some((hash, version)) = pin {
        ensure!(
            &renderer.sha256 == hash && &renderer.version == version,
            "Compatible saved map renderer unavailable: worker hash/version mismatch"
        );
    }
    Ok(())
}

/// Existing configured paths win. A missing path may move to the current bundle
/// with an identical saved job hash/contract or a saved plan with no pinned
/// work. Explicit paths obey that check before any planning or reservation.
pub fn resolve_map_renderer(
    store: &Store,
    explicit: Option<&Path>,
    requested_publication: Option<&str>,
) -> Result<Option<maps::MapRenderer>> {
    resolve(
        store,
        &maps::cli::default_map_worker()?,
        explicit,
        requested_publication,
    )
}

fn resolve(
    store: &Store,
    bundled: &Path,
    explicit: Option<&Path>,
    requested: Option<&str>,
) -> Result<Option<maps::MapRenderer>> {
    let selected = selection(store, requested)?;
    let old = selected.path.as_deref().map(Path::new);
    let old_missing = old.map(missing).transpose()?.unwrap_or(false);
    if old_missing && selected.pin.is_none() && !selected.unpinned_plan {
        bail!(
            "Compatible saved map renderer unavailable: missing prior worker has no saved job pin"
        );
    }
    let path = explicit.unwrap_or_else(|| {
        if old_missing {
            bundled
        } else {
            old.unwrap_or(bundled)
        }
    });
    if explicit.is_none() && selected.pin.is_none() && missing(path)? {
        return Ok(None);
    }
    let renderer =
        maps::MapRenderer::open(path).context("Compatible saved map renderer unavailable")?;
    compatible(&renderer, &selected.pin)?;
    if old.is_some_and(|path| path != renderer.path) {
        adopt(store, requested, &selected, old_missing, &renderer)?;
    }
    Ok(Some(renderer))
}

fn adopt(
    store: &Store,
    requested: Option<&str>,
    selected: &Selection,
    old_missing: bool,
    renderer: &maps::MapRenderer,
) -> Result<()> {
    store.write(|tx| {
        ensure!(
            selection(tx.store(), requested)? == *selected,
            "Saved map renderer selection changed; retry preparation"
        );
        if old_missing {
            ensure!(
                missing(Path::new(
                    selected.path.as_deref().context("Missing prior map path")?
                ))?,
                "Saved map renderer became available; retry preparation"
            );
        }
        // Recheck bytes under the writer before adopting a locator. Dispatch
        // checks them again; no queue, attempts, allowance or error is changed.
        let current = maps::MapRenderer::open(&renderer.path)?;
        ensure!(
            current.sha256 == renderer.sha256 && current.version == renderer.version,
            "Map renderer changed during path recovery"
        );
        compatible(&current, &selected.pin)?;
        tx.set("dossier_map_worker", &renderer.path.to_string_lossy())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::{collections::BTreeMap, fs, sync::atomic::AtomicBool};

    const QUEUE: &str = "fictional-saved-map-plan";

    fn ledger(store: &Store) -> String {
        store
            .db
            .query_row(
                "SELECT body FROM derived_plans WHERE kind='map-work-v1'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn seed(store: &Store, worker: &Path) {
        let renderer = maps::MapRenderer::open(worker).unwrap();
        let mut jobs = BTreeMap::new();
        let mut cards = Vec::new();
        for i in 0..32 {
            let viewport = maps::Viewport::fit(&maps::SpatialExtent {
                coordinate: Some(maps::Coordinate {
                    latitude_deg: 42.0 + f64::from(i) * 0.001,
                    longitude_deg: 8.0,
                }),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
            let input = maps::stable_json(json!({
                "schema_version":"atlas-map-render-v1",
                "renderer_version":renderer.version,"renderer_sha256":renderer.sha256,
                "pack_manifest_hash":"a".repeat(64),"viewport":viewport,
                "marker":null,"footprint":[],"logical_width":360,"logical_height":224,
            }))
            .unwrap();
            let key = maps::test_render_input_key(&input).unwrap();
            jobs.insert(
                key.clone(),
                json!({"input":input,"attempts":0,"state":"pending",
                "reserved_ms":0,"charged_ms":0,"artifacts":[],"error":null}),
            );
            cards.push(
                json!({"target_id":format!("target-{i}"),"site_id":format!("site-{i}"),
                "state":"render_deferred","reason":null,"viewport":viewport,
                "render_input_hash":key,"pack_manifest_hash":"a".repeat(64),
                "attribution":[],"artifacts":[]}),
            );
        }
        assert_eq!(jobs.len(), 32);
        let body = json!({"schema_version":"map-work-v1","policy":maps::MAP_POLICY,
            "state":"pending","remaining_ms":300000,"allowance_generation":0,
            "jobs":jobs,"publications":{QUEUE:cards},"latest_map_publication_id":null})
        .to_string();
        let plan = json!({"plan":{"queue_id":QUEUE,"geography_revision":"fixture",
            "target_fingerprint":"fixture","input_revision":"fixture","target_count":32,
            "lookup_deferred":0},"targets_hash":"fixture"});
        store.write(|tx| {
            tx.execute("INSERT INTO derived_plans(id,kind,revision,body) VALUES(?,'map-work-v1','fixture',?)",
                rusqlite::params![format!("map-work-v1-{}",store.run_id),body])?;
            tx.set("dossier_map_plan",&plan.to_string())?;
            tx.set("dossier_map_worker",&worker.to_string_lossy())?;
            tx.set("dossier_map_preparation_error","saved preparation failure")
        }).unwrap();
    }

    fn fixture() -> (
        tempfile::TempDir,
        Store,
        std::path::PathBuf,
        std::path::PathBuf,
    ) {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old-AtlasMap");
        let bundled = root.path().join("current-AtlasMap");
        fs::write(&old, b"fictional identical map executable bytes").unwrap();
        fs::copy(&old, &bundled).unwrap();
        let store = Store::open(&root.path().join("run")).unwrap();
        seed(&store, &old);
        (root, store, old, bundled)
    }

    #[test]
    fn missing_path_recovers_identical_bundle_without_touching_32_jobs() {
        let (_root, store, old, bundled) = fixture();
        let before = ledger(&store);
        fs::remove_file(&old).unwrap();
        let renderer = resolve(&store, &bundled, None, None).unwrap().unwrap();
        assert_eq!(renderer.path, bundled);
        assert_eq!(
            store.get("dossier_map_worker").unwrap().as_deref(),
            bundled.to_str()
        );
        assert_eq!(ledger(&store), before);
        let status = maps::map_work_status(&store, QUEUE).unwrap();
        assert_eq!(
            (
                status.pending,
                status.remaining_ms,
                status.allowance_generation
            ),
            (32, 300000, 0)
        );
        assert_eq!(
            store
                .get("dossier_map_preparation_error")
                .unwrap()
                .as_deref(),
            Some("saved preparation failure")
        );
        // Reopening and resolving the adopted locator does not redo work.
        let run = store.root.clone();
        drop(store);
        let store = Store::open(&run).unwrap();
        assert_eq!(
            resolve(&store, &bundled, None, None).unwrap().unwrap().path,
            bundled
        );
        assert_eq!(ledger(&store), before);
    }

    #[test]
    fn valid_saved_path_wins_and_explicit_identical_worker_reuses_queue() {
        let (_root, store, old, bundled) = fixture();
        let before = ledger(&store);
        let revision = store.revision_token().unwrap();
        assert_eq!(
            resolve(&store, &bundled, None, None).unwrap().unwrap().path,
            old
        );
        assert_eq!(store.revision_token().unwrap(), revision);
        assert_eq!(
            resolve(&store, &bundled, Some(&bundled), Some(QUEUE))
                .unwrap()
                .unwrap()
                .path,
            bundled
        );
        assert_eq!(ledger(&store), before);
    }

    #[test]
    fn wrong_bundle_or_explicit_bytes_never_write_or_charge() {
        for explicit in [false, true] {
            let (root, store, old, bundled) = fixture();
            if !explicit {
                fs::remove_file(&old).unwrap();
            }
            fs::write(&bundled, b"different worker bytes").unwrap();
            let before = ledger(&store);
            let revision = store.revision_token().unwrap();
            assert!(
                resolve(
                    &store,
                    &bundled,
                    explicit.then_some(bundled.as_path()),
                    None
                )
                .unwrap_err()
                .to_string()
                .contains("hash/version mismatch")
            );
            assert_eq!(store.revision_token().unwrap(), revision);
            assert_eq!(ledger(&store), before);
            let wrong = maps::MapRenderer::open(&bundled).unwrap();
            assert!(
                maps::prepare_maps(
                    &store,
                    QUEUE,
                    &root.path().join("missing-packs"),
                    &wrong,
                    false,
                    &AtomicBool::new(false)
                )
                .is_err()
            );
            assert_eq!(store.revision_token().unwrap(), revision);
            assert_eq!(ledger(&store), before);
        }
    }

    #[test]
    fn direct_cli_wrong_worker_cannot_resume_paused_work() {
        let (root, store, _old, bundled) = fixture();
        maps::pause_maps(&store).unwrap();
        fs::write(&bundled, b"incompatible renderer").unwrap();
        let before = ledger(&store);
        let revision = store.revision_token().unwrap();
        let result = maps::cli::execute(
            &store,
            maps::cli::MapCommand::PrepareMapWork {
                publication: Some(QUEUE.into()),
                publication_id: None,
                packs: Some(root.path().join("absent-packs")),
                map_worker: Some(bundled),
                prepare_regions: false,
                resume: true,
                new_allowance: false,
                inference_worker: None,
                model: None,
            },
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("worker pin mismatch")
        );
        assert_eq!(store.revision_token().unwrap(), revision);
        assert_eq!(ledger(&store), before);
        assert_eq!(
            maps::map_work_status(&store, QUEUE).unwrap().state,
            maps::MapWorkState::Paused
        );
    }

    #[test]
    fn corrupt_input_identity_or_contract_cannot_authorize_replacement() {
        for contract in [false, true] {
            let (_root, store, old, bundled) = fixture();
            fs::remove_file(old).unwrap();
            let mut queue: Value = serde_json::from_str(&ledger(&store)).unwrap();
            let key = queue["jobs"]
                .as_object()
                .unwrap()
                .keys()
                .next()
                .unwrap()
                .clone();
            let mut job = queue["jobs"].as_object_mut().unwrap().remove(&key).unwrap();
            let new_key = if contract {
                job["input"]["renderer_version"] = json!("unsupported-map-contract");
                maps::test_render_input_key(&job["input"]).unwrap()
            } else {
                job["input"]["renderer_sha256"] = json!("f".repeat(64));
                key.clone()
            };
            queue["jobs"][&new_key] = job;
            for card in queue["publications"][QUEUE].as_array_mut().unwrap() {
                if card["render_input_hash"] == key {
                    card["render_input_hash"] = json!(new_key);
                }
            }
            store
                .write(|tx| {
                    Ok(tx.execute(
                        "UPDATE derived_plans SET body=? WHERE kind='map-work-v1'",
                        [queue.to_string()],
                    )?)
                })
                .unwrap();
            let revision = store.revision_token().unwrap();
            assert!(
                resolve(&store, &bundled, None, None)
                    .unwrap_err()
                    .to_string()
                    .contains("invalid or unsupported")
            );
            assert_eq!(store.revision_token().unwrap(), revision);
        }
    }

    #[test]
    fn a_missing_prior_worker_without_receipt_is_not_replaced() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("run")).unwrap();
        let bundled = root.path().join("AtlasMap");
        fs::write(&bundled, b"new").unwrap();
        // Fresh setup has no prior pin and may use its bundled renderer.
        assert_eq!(
            resolve(&store, &bundled, None, None).unwrap().unwrap().path,
            bundled
        );
        store
            .write(|tx| {
                tx.set(
                    "dossier_map_worker",
                    &root.path().join("missing-old").to_string_lossy(),
                )
            })
            .unwrap();
        let revision = store.revision_token().unwrap();
        assert!(
            resolve(&store, &bundled, None, None)
                .unwrap_err()
                .to_string()
                .contains("no saved job pin")
        );
        assert_eq!(store.revision_token().unwrap(), revision);
    }

    #[test]
    fn missing_pack_only_plan_recovers_moved_worker_without_changing_queue() {
        for explicit in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let store = Store::open(&root.path().join("run")).unwrap();
            let old = root.path().join("old-AtlasMap");
            let bundled = root.path().join("current-AtlasMap");
            fs::write(&old, b"prior worker").unwrap();
            fs::write(&bundled, b"new worker").unwrap();
            let renderer = maps::MapRenderer::open(&old).unwrap();
            let packs = root.path().join("missing-packs");
            maps::plan_maps(
                &store,
                QUEUE,
                &[maps::MapTarget {
                    id: "site/fixture".into(),
                    site_id: "fixture".into(),
                    extent: maps::SpatialExtent {
                        coordinate: Some(maps::Coordinate {
                            latitude_deg: 42.,
                            longitude_deg: 8.,
                        }),
                        ..Default::default()
                    },
                }],
                &packs,
                Some(&renderer),
            )
            .unwrap();
            assert_eq!(
                maps::map_cards(&store, QUEUE).unwrap()[0].state,
                maps::MapCardState::MissingPack
            );
            let saved_plan = json!({"plan": {"queue_id": QUEUE, "geography_revision": "fixture",
                "target_fingerprint": "fixture", "input_revision": "fixture",
                "target_count": 1, "lookup_deferred": 0}, "targets_hash": "fixture"});
            store
                .write(|tx| {
                    tx.set("dossier_map_plan", &saved_plan.to_string())?;
                    tx.set("dossier_map_worker", &old.to_string_lossy())
                })
                .unwrap();
            let before = ledger(&store);
            fs::remove_file(old).unwrap();
            let recovered = resolve(
                &store,
                &bundled,
                explicit.then_some(bundled.as_path()),
                Some(QUEUE),
            )
            .unwrap()
            .unwrap();
            assert_eq!(recovered.path, bundled);
            assert_ne!(recovered.sha256, renderer.sha256);
            assert_eq!(
                store.get("dossier_map_worker").unwrap().as_deref(),
                bundled.to_str()
            );
            assert_eq!(ledger(&store), before);
        }
    }

    #[test]
    fn path_adoption_rechecks_selection_and_bytes_under_writer() {
        for change_path in [false, true] {
            let (_root, store, old, bundled) = fixture();
            fs::remove_file(old).unwrap();
            let selected = selection(&store, None).unwrap();
            let renderer = maps::MapRenderer::open(&bundled).unwrap();
            if change_path {
                store
                    .write(|tx| tx.set("dossier_map_worker", "newer-explicit-selection"))
                    .unwrap();
            } else {
                fs::write(&bundled, b"changed after verification").unwrap();
            }
            let revision = store.revision_token().unwrap();
            assert!(adopt(&store, None, &selected, true, &renderer).is_err());
            assert_eq!(store.revision_token().unwrap(), revision);
        }
    }

    #[test]
    fn only_successful_renderer_preparation_clears_saved_error() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("run")).unwrap();
        let inventory = crate::model::Inventory {
            format: crate::model::FORMAT.into(),
            run_id: store.run_id.clone(),
            snapshot: "empty-map-fixture".into(),
            complete: true,
            coverage: Default::default(),
            assets: vec![],
            issues: vec![],
        };
        store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO snapshots(id,body) VALUES(?,?)",
                    rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?],
                )?;
                tx.set("inventory", &inventory.snapshot)?;
                tx.set("dossier_map_preparation_error", "prior failure")
            })
            .unwrap();
        let worker = root.path().join("AtlasMap");
        fs::write(&worker, b"fictional worker").unwrap();
        let renderer = maps::MapRenderer::open(&worker).unwrap();
        let bad = root.path().join("not-a-directory");
        fs::write(&bad, b"file").unwrap();
        assert!(super::super::prepare_maps_plan(&store, &bad, Some(&renderer)).is_err());
        assert_eq!(
            store
                .get("dossier_map_preparation_error")
                .unwrap()
                .as_deref(),
            Some("prior failure")
        );
        let packs = root.path().join("absent-packs");
        super::super::prepare_maps_plan(&store, &packs, None).unwrap();
        assert_eq!(
            store
                .get("dossier_map_preparation_error")
                .unwrap()
                .as_deref(),
            Some("prior failure")
        );
        super::super::prepare_maps_plan(&store, &packs, Some(&renderer)).unwrap();
        assert_eq!(
            store
                .get("dossier_map_preparation_error")
                .unwrap()
                .as_deref(),
            Some("")
        );
    }
}
