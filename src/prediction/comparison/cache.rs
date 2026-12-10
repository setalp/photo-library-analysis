//! Pass-local live question revisions. Comparison's own writes are job/ledger
//! receipts, which analytical reconstruction does not consume. All other
//! connection commits invalidate conservatively; arbitrary same-Store progress
//! callbacks are guarded separately. No cache survives the comparison pass.
use super::{PINS, QUESTION_PREFIX, question_revision, saved_pins};
use crate::{
    prediction::{Dependency, Prediction, fingerprint},
    store::Store,
};
use anyhow::Result;
use std::{cell::RefCell, collections::BTreeMap};

struct Snapshot {
    data_version: i64,
    questions: BTreeMap<String, String>,
}

pub(super) struct LiveRevisions<'a> {
    store: &'a Store,
    saved: RefCell<Option<Snapshot>>,
}

impl<'a> LiveRevisions<'a> {
    pub(super) fn new(store: &'a Store) -> Self {
        Self {
            store,
            saved: RefCell::new(None),
        }
    }

    fn data_version(&self) -> Result<i64> {
        // A table-valued PRAGMA can be shadowed by a main/temp view. Store's
        // fixed direct PRAGMA reads the counter on this same connection.
        Ok(self.store.revision_token()?.0)
    }

    fn progress_token(&self) -> Result<(u64, i64, i64)> {
        let (main, temporary) = self.store.schema_versions()?;
        let (_, changes) = self.store.revision_token()?;
        Ok((changes, main, temporary))
    }

    /// Called by jobs settlement/replay inside its existing writer. Successful
    /// analytical reconstruction and question hashing must both finish before
    /// the snapshot is installed; failed or partial refreshes are never cached.
    pub(super) fn resolve(
        &self,
        dependency: &Dependency,
        refresh: impl FnOnce(&Store) -> Result<Vec<Prediction>>,
    ) -> Result<Option<String>> {
        if dependency.id == PINS {
            return saved_pins(self.store)?
                .map(|pins| fingerprint(&pins))
                .transpose();
        }
        let Some(id) = dependency.id.strip_prefix(QUESTION_PREFIX) else {
            return Ok(None);
        };
        let data_version = self.data_version()?;
        if let Some(saved) = self.saved.borrow().as_ref()
            && saved.data_version == data_version
        {
            return Ok(saved.questions.get(id).cloned());
        }
        self.saved.borrow_mut().take();
        let questions = refresh(self.store)?
            .into_iter()
            .map(|p| Ok((p.id.clone(), question_revision(&p)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let revision = questions.get(id).cloned();
        *self.saved.borrow_mut() = Some(Snapshot {
            data_version,
            questions,
        });
        Ok(revision)
    }

    pub(super) fn progress(&self, callback: impl FnOnce()) {
        let before = self.progress_token();
        callback();
        let after = self.progress_token();
        // SQLite includes rolled-back writes in total_changes. Invalidating
        // those conservatively is cheap. DDL needs separate main/temp schema
        // tokens: temp views can shadow main inputs without a counted row write.
        // Query failures also force a refresh.
        if !matches!((before, after), (Ok(before), Ok(after)) if before == after) {
            self.saved.borrow_mut().take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prediction::{
        DependencyKind,
        jobs::{self, JobInput, JobStatus, TaskKind},
        policy::{self, EffortPolicy},
    };
    use serde_json::{Value, json};
    use std::{cell::Cell, collections::BTreeSet};

    struct Fixture {
        _directory: tempfile::TempDir,
        store: Store,
        refreshes: Cell<usize>,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(&directory.path().join("run")).unwrap();
            store
                .write(|tx| {
                    jobs::freeze(tx, EffortPolicy::freeze(100, BTreeSet::new()))?;
                    tx.set("fictional-source-input", "original source")?;
                    tx.set(
                        "fresh_pipeline",
                        &json!({"inference_digest":"worker","model_digest":"model"}).to_string(),
                    )
                })
                .unwrap();
            Self {
                _directory: directory,
                store,
                refreshes: Cell::new(0),
            }
        }

        fn predictions(&self) -> Vec<Prediction> {
            let fixture: Value = serde_json::from_str(include_str!(
                "../../../contracts/predictive-dossier-v1.fixture.json"
            ))
            .unwrap();
            let first: Prediction =
                serde_json::from_value(fixture["predictions"][0].clone()).unwrap();
            ["first", "second", "third"]
                .into_iter()
                .map(|slot| {
                    let mut p = first.clone();
                    p.semantic_slot = slot.into();
                    p.id = p.semantic_id().unwrap();
                    p.derivation.input_hash =
                        fingerprint(&self.store.get("fictional-source-input").unwrap()).unwrap();
                    p.revision = p.analytical_revision().unwrap();
                    p
                })
                .collect()
        }

        fn refresh(&self, store: &Store) -> Result<Vec<Prediction>> {
            // Cache population must retain the existing under-writer boundary.
            assert!(store.edit().is_err());
            self.refreshes.set(self.refreshes.get() + 1);
            Ok(self.predictions())
        }

        fn input(&self, n: usize) -> JobInput {
            let p = self.predictions().remove(n);
            JobInput {
                task: TaskKind::Comparison,
                selected_input: json!({"fictional_question":p.id}),
                dependencies: BTreeSet::from([
                    Dependency {
                        id: format!("{QUESTION_PREFIX}{}", p.id),
                        revision: question_revision(&p).unwrap(),
                        kind: DependencyKind::Predicted,
                    },
                    Dependency {
                        id: PINS.into(),
                        revision: fingerprint(&("worker", "model")).unwrap(),
                        kind: DependencyKind::Policy,
                    },
                ]),
                source_id: None,
                stages: BTreeSet::new(),
                aliases: BTreeMap::new(),
                worker_version: "worker".into(),
                model_version: "model".into(),
                prompt_version: policy::COMPARISON.into(),
                policy_version: policy::EFFORT.into(),
            }
        }

        fn settle(&self, cache: &LiveRevisions<'_>, input: JobInput) -> JobStatus {
            let job = jobs::reserve(&self.store, input, false, 1).unwrap();
            jobs::save_prepared(&self.store, &job.id, json!({"fixture":"measured"})).unwrap();
            jobs::record_response(&self.store, &job.id, json!({"fixture":"received"})).unwrap();
            jobs::settle(&self.store, &job.id, 10, Ok(json!({})), false, |_, d| {
                cache.resolve(d, |store| self.refresh(store))
            })
            .unwrap()
            .status
        }
    }

    #[test]
    fn own_job_and_ledger_writes_reuse_one_refresh_including_recorded_replay() {
        let fixture = Fixture::new();
        let cache = LiveRevisions::new(&fixture.store);
        let data_version = cache.data_version().unwrap();
        assert_eq!(data_version, fixture.store.revision_token().unwrap().0);
        let changes = cache.progress_token().unwrap().0;
        for n in 0..2 {
            assert_eq!(fixture.settle(&cache, fixture.input(n)), JobStatus::Success);
        }
        assert_eq!(fixture.refreshes.get(), 1);
        assert_eq!(cache.data_version().unwrap(), data_version);
        assert!(cache.progress_token().unwrap().0 > changes);
        let recorded = jobs::reserve(&fixture.store, fixture.input(2), false, 1).unwrap();
        jobs::save_prepared(&fixture.store, &recorded.id, json!({"measured":true})).unwrap();
        jobs::record_response(&fixture.store, &recorded.id, json!({"body":{}})).unwrap();
        jobs::recover(&fixture.store).unwrap();
        let replayed = jobs::replay_recorded(
            &fixture.store,
            &recorded.id,
            Ok(json!({})),
            false,
            None,
            |_, d| cache.resolve(d, |store| fixture.refresh(store)),
            |_, _| Ok(()),
        )
        .unwrap();
        assert_eq!(replayed.status, JobStatus::Success);
        assert_eq!(replayed.attempts.len(), 1);
        assert_eq!(replayed.attempts[0].charged_ms, 360_000);
        assert_eq!(fixture.refreshes.get(), 1);
    }

    #[test]
    fn external_commit_refreshes_all_questions_and_rejects_stale_input() {
        let fixture = Fixture::new();
        let cache = LiveRevisions::new(&fixture.store);
        let stale = fixture.input(1);
        assert_eq!(fixture.settle(&cache, fixture.input(0)), JobStatus::Success);
        let before = cache.data_version().unwrap();
        let external = Store::open_live(&fixture.store.root).unwrap();
        external
            .write(|tx| tx.set("fictional-source-input", "changed source"))
            .unwrap();
        assert_ne!(cache.data_version().unwrap(), before);
        assert_ne!(stale.dependencies, fixture.input(1).dependencies);
        assert_eq!(fixture.settle(&cache, stale), JobStatus::Inapplicable);
        assert_eq!(fixture.refreshes.get(), 2);
        assert_eq!(fixture.settle(&cache, fixture.input(2)), JobStatus::Success);
        assert_eq!(fixture.refreshes.get(), 2);
    }

    #[test]
    fn progress_commits_and_rollbacks_invalidate_but_read_only_progress_does_not() {
        for rollback in [false, true] {
            let fixture = Fixture::new();
            let cache = LiveRevisions::new(&fixture.store);
            assert_eq!(fixture.settle(&cache, fixture.input(0)), JobStatus::Success);
            cache.progress(|| {
                let reader = fixture.store.snapshot().unwrap();
                assert!(
                    reader
                        .query_row("SELECT data_version FROM pragma_data_version", [], |r| r
                            .get::<_, i64>(0))
                        .is_ok()
                );
            });
            let stale = fixture.input(1);
            assert_eq!(fixture.settle(&cache, stale.clone()), JobStatus::Success);
            assert_eq!(fixture.refreshes.get(), 1);
            let stale = fixture.input(2);
            let before = cache.data_version().unwrap();
            cache.progress(|| {
                let writer = fixture.store.edit().unwrap();
                writer
                    .set("fictional-source-input", "progress changed source")
                    .unwrap();
                if rollback {
                    writer.rollback().unwrap();
                } else {
                    writer.commit().unwrap();
                }
            });
            assert_eq!(cache.data_version().unwrap(), before);
            assert_eq!(
                fixture.settle(&cache, stale),
                if rollback {
                    JobStatus::Success
                } else {
                    JobStatus::Inapplicable
                }
            );
            assert_eq!(fixture.refreshes.get(), 2);
        }
    }

    #[test]
    fn pins_are_read_live_even_when_question_snapshot_is_unchanged() {
        let fixture = Fixture::new();
        let cache = LiveRevisions::new(&fixture.store);
        let stale = fixture.input(1);
        assert_eq!(fixture.settle(&cache, fixture.input(0)), JobStatus::Success);
        fixture
            .store
            .write(|tx| {
                tx.set(
                    "fresh_pipeline",
                    &json!({"inference_digest":"new-worker","model_digest":"model"}).to_string(),
                )
            })
            .unwrap();
        assert_eq!(fixture.settle(&cache, stale), JobStatus::Inapplicable);
        assert_eq!(fixture.refreshes.get(), 1);
    }

    #[test]
    fn progress_ddl_invalidates_main_and_temp_schema_changes_without_row_writes() {
        for temporary in [false, true] {
            let fixture = Fixture::new();
            let cache = LiveRevisions::new(&fixture.store);
            let stale = fixture.input(1);
            assert_eq!(fixture.settle(&cache, fixture.input(0)), JobStatus::Success);
            let before = cache.progress_token().unwrap();
            let data_version = cache.data_version().unwrap();
            cache.progress(|| {
                fixture.store.write(|tx| {
                    if temporary {
                        tx.execute("CREATE TEMP VIEW state AS SELECT key, CASE WHEN key='fictional-source-input' THEN 'DDL changed source' ELSE value END AS value FROM main.state", [])?;
                    } else {
                        tx.execute("ALTER TABLE state RENAME TO original_state", [])?;
                        tx.execute("CREATE VIEW state AS SELECT key, CASE WHEN key='fictional-source-input' THEN 'DDL changed source' ELSE value END AS value FROM original_state", [])?;
                    }
                    Ok(())
                }).unwrap();
            });
            let after = cache.progress_token().unwrap();
            assert_eq!(before.0, after.0, "DDL is absent from total_changes");
            assert_eq!(cache.data_version().unwrap(), data_version);
            if temporary {
                assert_eq!(before.1, after.1);
                assert_ne!(before.2, after.2);
            } else {
                assert_ne!(before.1, after.1);
                assert_eq!(before.2, after.2);
            }
            assert_ne!(stale.dependencies, fixture.input(1).dependencies);
            assert_eq!(fixture.settle(&cache, stale), JobStatus::Inapplicable);
            assert_eq!(fixture.refreshes.get(), 2);
        }
    }

    #[test]
    fn shadowing_the_table_valued_pragma_cannot_hide_external_commits() {
        let fixture = Fixture::new();
        let cache = LiveRevisions::new(&fixture.store);
        assert_eq!(fixture.settle(&cache, fixture.input(0)), JobStatus::Success);
        cache.progress(|| {
            fixture
                .store
                .write(|tx| {
                    tx.execute(
                        "CREATE TEMP VIEW pragma_data_version AS SELECT 12345 AS data_version",
                        [],
                    )?;
                    Ok(())
                })
                .unwrap();
        });
        let shadowed: i64 = fixture
            .store
            .db
            .query_row("SELECT data_version FROM pragma_data_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(shadowed, 12345);
        assert_ne!(cache.data_version().unwrap(), shadowed);
        assert_eq!(fixture.settle(&cache, fixture.input(1)), JobStatus::Success);
        assert_eq!(fixture.refreshes.get(), 2);
        let stale = fixture.input(2);
        let external = Store::open_live(&fixture.store.root).unwrap();
        external
            .write(|tx| tx.set("fictional-source-input", "changed after shadowing"))
            .unwrap();
        assert_eq!(fixture.settle(&cache, stale), JobStatus::Inapplicable);
        assert_eq!(fixture.refreshes.get(), 3);
    }

    #[test]
    fn missing_questions_and_empty_results_cache_but_failed_refresh_does_not() {
        let fixture = Fixture::new();
        let cache = LiveRevisions::new(&fixture.store);
        let dependency = Dependency {
            id: format!("{QUESTION_PREFIX}missing"),
            revision: "none".into(),
            kind: DependencyKind::Predicted,
        };
        fixture
            .store
            .write(|_| {
                assert!(
                    cache
                        .resolve(&dependency, |_| anyhow::bail!("refresh failed"))
                        .is_err()
                );
                assert!(cache.saved.borrow().is_none());
                assert_eq!(
                    cache.resolve(&dependency, |store| fixture.refresh(store))?,
                    None
                );
                assert_eq!(
                    cache.resolve(&dependency, |_| panic!("Missing question is cached"))?,
                    None
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(fixture.refreshes.get(), 1);
        drop(cache);
        // A new pass never inherits the previous pass's snapshot.
        let cache = LiveRevisions::new(&fixture.store);
        fixture
            .store
            .write(|_| {
                assert_eq!(cache.resolve(&dependency, |_| Ok(vec![]))?, None);
                assert_eq!(
                    cache.resolve(&dependency, |_| panic!("Empty result is cached"))?,
                    None
                );
                Ok(())
            })
            .unwrap();
    }
}
