use super::*;
use std::io::Write;

#[test]
fn owner_only_photos_do_not_match_every_relationship_question() {
    let questions: Vec<_> = (0..20)
        .map(|n| Question {
            prediction_id: format!("q{n}"),
            revision: "r".into(),
            domain: "relationships".into(),
            subjects: BTreeSet::from(["owner".into(), format!("peer{n}")]),
            evidence_sources: BTreeSet::new(),
            competing_roles: vec![Predicate::FriendOf],
        })
        .collect();
    let score = |present: BTreeSet<String>| {
        questions
            .iter()
            .map(|q| question_match(q, Some(&present), Some("owner")))
            .sum::<usize>()
    };
    assert_eq!(score(BTreeSet::from(["owner".into()])), 0);
    assert!(
        score(BTreeSet::from(["owner".into(), "peer7".into()]))
            > score(BTreeSet::from(["peer7".into()]))
    );
    assert_eq!(score(BTreeSet::from(["unknown".into()])), 0);
    let mut place = questions[0].clone();
    place.domain = "places".into();
    assert!(
        question_match(
            &place,
            Some(&BTreeSet::from(["owner".into()])),
            Some("owner")
        ) > 0
    );
    assert_eq!(question_match(&place, None, Some("owner")), 0);
}

#[test]
fn a_focused_follow_up_only_fills_pairs_the_first_pass_could_not_cover() {
    let question = |other: &str, domain: &str| Question {
        prediction_id: format!("q-{other}"),
        revision: "r".into(),
        domain: domain.into(),
        subjects: BTreeSet::from(["owner".into(), other.into()]),
        evidence_sources: BTreeSet::new(),
        competing_roles: vec![Predicate::FriendOf],
    };
    let questions = vec![
        question("alex", "relationships"),
        question("sam", "relationships"),
        question("jordan", "places"),
    ];
    // Fictional Springfield photos: four analysed of the owner with Alex
    // Morgan, one with Sam Morgan, and one of Sam alone.
    let mut people = BTreeMap::<String, BTreeSet<String>>::new();
    for n in 0..4 {
        people.insert(
            format!("alex-{n}"),
            BTreeSet::from(["owner".into(), "alex".into()]),
        );
    }
    people.insert(
        "sam-1".into(),
        BTreeSet::from(["owner".into(), "sam".into()]),
    );
    people.insert("sam-alone".into(), BTreeSet::from(["sam".into()]));
    let observed: Vec<String> = people.keys().cloned().collect();
    let ranks = vec!["alex".to_string(), "sam".to_string(), "jordan".to_string()];
    let gaps = pair_gaps(&questions, observed.iter(), &people, "owner", &ranks);
    // Alex has a full share; Sam has one photo with the owner; Jordan's
    // question is not about a relationship.
    assert_eq!(gaps, BTreeSet::from(["sam".to_string()]));
    // Once Sam has a full share too, no follow-up round is needed.
    for n in 2..=4 {
        people.insert(
            format!("sam-{n}"),
            BTreeSet::from(["owner".into(), "sam".into()]),
        );
    }
    let observed: Vec<String> = people.keys().cloned().collect();
    assert!(pair_gaps(&questions, observed.iter(), &people, "owner", &ranks).is_empty());
    // Someone ranked past the first thirty is a gap only with no photo.
    let late: Vec<String> = (0..30)
        .map(|n| format!("other-{n}"))
        .chain(["alex".into(), "sam".into()])
        .collect();
    people.retain(|source, _| source.starts_with("alex") || source == "sam-1");
    let observed: Vec<String> = people.keys().cloned().collect();
    assert!(pair_gaps(&questions, observed.iter(), &people, "owner", &late).is_empty());
    people.remove("sam-1");
    let observed: Vec<String> = people.keys().cloned().collect();
    assert_eq!(
        pair_gaps(&questions, observed.iter(), &people, "owner", &late),
        BTreeSet::from(["sam".to_string()])
    );
}

fn fixture() -> (tempfile::TempDir, Store, String) {
    let root = tempfile::tempdir().unwrap();
    let zip = root.path().join("fixture.zip");
    let mut archive = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
    archive
        .start_file("fictional.jpg", zip::write::SimpleFileOptions::default())
        .unwrap();
    archive.write_all(b"fictional image bytes").unwrap();
    archive.finish().unwrap();
    let mut store = Store::open(&root.path().join("run")).unwrap();
    let inventory = crate::inventory::import(&mut store, &[zip], None, None, |_| {}).unwrap();
    let source = inventory.assets[0].id.clone();
    store
        .write(|tx| {
            jobs::freeze(
                tx,
                policy::EffortPolicy::freeze(10, BTreeSet::from([source.clone()])),
            )?;
            tx.set("scout_version", crate::animals::NATIVE)
        })
        .unwrap();
    jobs::checkpoint(&store, "initial", "fixture", true, None).unwrap();
    jobs::authorize_tranche(
        &store,
        Tranche {
            id: "fixture-tranche".into(),
            sources: BTreeSet::from([source.clone()]),
            broad_sources: BTreeSet::from([source.clone()]),
            broad_exhausted: false,
        },
    )
    .unwrap();
    (root, store, source)
}
fn envelope(source: &str) -> Value {
    let mut stages = serde_json::Map::new();
    for stage in ["faces", "ocr", "animals"] {
        stages.insert(stage.into(),json!({"status":"complete","schema_version":if stage=="animals"{"animal-detections-1"}else if stage=="faces"{"faces-1"}else{"ocr-1"},"payload":{stage:[],"detector_version":"fixture-r2"}}));
    }
    json!({"protocol":crate::animals::PROTOCOL,"source_hash":source.strip_prefix('A').unwrap_or(source),"orientation_policy":"exif-once","coordinate_space":"normalized-oriented-top-left","width":100,"height":100,"stages":stages})
}
#[test]
fn recorded_native_response_recovers_without_worker_or_new_attempt() {
    use crate::animals::scout;
    let (root, store, source) = fixture();
    let pending = scout::unfinished(
        &store,
        &source,
        crate::animals::NATIVE,
        &["faces", "ocr", "animals"],
    )
    .unwrap();
    let stages = pending
        .iter()
        .map(|s| s.stage.clone())
        .collect::<BTreeSet<_>>();
    let input = job_input(
        TaskKind::Probe,
        &source,
        json!({"source":source,"stages":stages,"generation":crate::animals::NATIVE}),
        "fixture",
        "none",
        stages,
    );
    let job = jobs::reserve_adopting(&store, input, false, 1, |tx, _| {
        scout::reserve_stages(tx, &source, crate::animals::NATIVE, &pending)
    })
    .unwrap();
    jobs::record_response(&store, &job.id, envelope(&source)).unwrap();
    jobs::recover(&store).unwrap();
    let charged = jobs::ledger(&store).unwrap().unwrap().followup_charged_ms;
    probe(&store, &source, &root.path().join("missing-native"), None).unwrap();
    let saved = jobs::load(&store, &job.id).unwrap().unwrap();
    assert_eq!(saved.status, JobStatus::Success);
    assert_eq!(saved.attempts.len(), 1);
    assert_eq!(saved.attempts[0].outcome, "success_replayed");
    assert_eq!(
        jobs::ledger(&store).unwrap().unwrap().followup_charged_ms,
        charged
    );
    native_outcome(&store, &source, crate::animals::NATIVE).unwrap();
}
#[test]
fn recorded_model_response_recovers_without_assets_or_redispatch() {
    let (root, store, source) = fixture();
    let config = visual::Config {
        version: "fixture".into(),
        contract: "fixture".into(),
        model_digest: "fixture".into(),
        worker_digest: "fixture".into(),
        sample: "fixture".into(),
        max_tokens: 1024,
        max_seconds: 300,
        max_repairs: 1,
        max_batch_width: 1,
        max_alignment_tokens: 100,
        max_input_tokens: 4096,
        mode: "fixture".into(),
    };
    let context = crate::workflow::image_context(&store, &[], &json!({"ocr":[]})).unwrap();
    let prompt = crate::workflow::observation_prompt(&context).unwrap();
    let schema = crate::workflow::observation_schema(&context).unwrap();
    let input = job_input(
        TaskKind::Observe,
        &source,
        json!({"source":source,"context":context,"prompt":prompt,"schema":schema}),
        &config.worker_digest,
        &config.model_digest,
        BTreeSet::new(),
    );
    let job = jobs::reserve(&store, input, false, 1).unwrap();
    jobs::record_response(&store,&job.id,json!({"results":[{"id":job.id,"body":{"medium":"photograph","layout":"single_scene","visible":[],"documentary":[],"uncertainties":[],"scene_context":{"settings":[]},"person_observations":[]}}]})).unwrap();
    jobs::recover(&store).unwrap();
    let charged = jobs::ledger(&store).unwrap().unwrap().followup_charged_ms;
    observe(
        &store,
        &source,
        &root.path().join("missing-inference"),
        &root.path().join("missing-model"),
        &config,
        &mut None,
        None,
    )
    .unwrap();
    assert_eq!(
        jobs::load(&store, &job.id).unwrap().unwrap().status,
        JobStatus::Success
    );
    assert_eq!(
        jobs::ledger(&store).unwrap().unwrap().followup_charged_ms,
        charged
    );
    assert_eq!(records(&store).unwrap().len(), 1);
}
#[cfg(unix)]
#[test]
fn partial_native_success_terminalizes_old_envelope_and_retries_only_failed_stage() {
    use std::os::unix::fs::PermissionsExt;
    let (root, store, source) = fixture();
    let path = root.path().join("native.py");
    std::fs::write(&path,r#"#!/usr/bin/python3
import json,sys
from pathlib import Path
log=Path(__file__).with_suffix('.calls')
print(json.dumps({'ready':'atlas-native-v4'}),flush=True)
for line in sys.stdin:
 r=json.loads(line); first=not log.exists()
 with log.open('a') as f:f.write(json.dumps(r['stages'])+'\n')
 stages={}
 for s in r['stages']:
  if s=='ocr' and first: stages[s]={'status':'failed','error':'fictional OCR failure'}
  else: stages[s]={'status':'complete','schema_version':'animal-detections-1' if s=='animals' else s+'-1','payload':{s:[],'detector_version':'fixture-r2'}}
 print(json.dumps({'protocol':r['protocol'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','coordinate_space':'normalized-oriented-top-left','width':100,'height':100,'stages':stages}),flush=True)
"#).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    probe(&store, &source, &path, None).unwrap();
    let calls = std::fs::read_to_string(path.with_extension("calls")).unwrap();
    let lines: Vec<_> = calls
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1], json!(["ocr"]));
    let jobs = persistence::list::<jobs::Job>(&store, RecordKind::Job).unwrap();
    assert_eq!(jobs.len(), 2);
    assert!(jobs.iter().all(|j| j.status.terminal()));
    let budget = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(budget.stage_attempts[&format!("{source}/faces")], 1);
    assert_eq!(budget.stage_attempts[&format!("{source}/ocr")], 2);
    native_outcome(&store, &source, crate::animals::NATIVE).unwrap();
}
#[test]
fn unavailable_native_provider_remains_an_explicit_gap() {
    let (root, store, source) = fixture();
    assert!(
        probe(&store, &source, &root.path().join("missing-native"), None)
            .unwrap_err()
            .to_string()
            .contains("unavailable")
    );
    assert!(
        persistence::list::<jobs::Job>(&store, RecordKind::Job)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn independent_gain_tracks_exact_values_without_counting_exported_copies() {
    let (_root, store, source) = fixture();
    let mut index = super::super::index::build(&store).unwrap();
    let mut copy = index.sources[&source].clone();
    copy.id = "copy-source".into();
    index.sources.insert(copy.id.clone(), copy.clone());
    // The excluded intermediate is intentionally absent from active sources.
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO lineage VALUES(?,?,'export','fixture',1)",
                rusqlite::params![source, "excluded-copy"],
            )?;
            tx.execute(
                "INSERT INTO lineage VALUES(?,?,'export','fixture',1)",
                rusqlite::params!["excluded-copy", copy.id],
            )?;
            Ok(())
        })
        .unwrap();
    let subject = SubjectRef {
        kind: SubjectKind::Person,
        id: "fictional-person".into(),
        generation: "fixture".into(),
        membership_revision: None,
    };
    let row = |source: &str, value: &str| EvidenceRecord {
        id: String::new(),
        feature: EvidenceFeature::LiteralField {
            field: "date_of_birth".into(),
            literal: value.into(),
            normalized: None,
            subject: subject.clone(),
            document_role: "holder".into(),
        },
        producer_version: "fixture".into(),
        sources: vec![SourceRegion {
            source_id: source.into(),
            region_id: None,
            bbox: None,
            utf8_span: None,
        }],
        root_sources: BTreeSet::from([source.into()]),
        copy_units: BTreeSet::from([source.into()]),
        episode_units: BTreeSet::from([format!("fixture/{source}")]),
        dependencies: BTreeSet::new(),
        binding: BindingReliability::SourceBound,
        transcription: TranscriptionQuality::LiteralSource,
        observed: Period::default(),
    };
    index.insert(row(&source, "1990-01-01")).unwrap();
    let original = independent_signals(&store, &index).unwrap();
    index.insert(row(&copy.id, "1990-01-01")).unwrap();
    assert_eq!(independent_signals(&store, &index).unwrap(), original);
    index.insert(row(&copy.id, "1991-01-01")).unwrap();
    assert!(independent_signals(&store, &index).unwrap().len() > original.len());
}

#[test]
fn recovered_partial_native_envelope_preserves_successful_stages_when_provider_missing() {
    use crate::animals::scout;
    let (root, store, source) = fixture();
    let pending = scout::unfinished(
        &store,
        &source,
        crate::animals::NATIVE,
        &["faces", "ocr", "animals"],
    )
    .unwrap();
    let stages = pending
        .iter()
        .map(|s| s.stage.clone())
        .collect::<BTreeSet<_>>();
    let input = job_input(
        TaskKind::Probe,
        &source,
        json!({"source":source,"stages":stages,"generation":crate::animals::NATIVE}),
        "fixture",
        "none",
        stages,
    );
    let job = jobs::reserve_adopting(&store, input, false, 1, |tx, _| {
        scout::reserve_stages(tx, &source, crate::animals::NATIVE, &pending)
    })
    .unwrap();
    let mut raw = envelope(&source);
    raw["stages"]["ocr"] = json!({"status":"failed","error":"fixture"});
    jobs::record_response(&store, &job.id, raw).unwrap();
    jobs::recover(&store).unwrap();
    assert!(probe(&store, &source, &root.path().join("missing-native"), None).is_err());
    assert_eq!(
        jobs::load(&store, &job.id).unwrap().unwrap().status,
        JobStatus::Failed
    );
    for stage in ["faces", "animals"] {
        let status: String = store
            .db
            .query_row(
                "SELECT status FROM observations WHERE asset=? AND stage=?",
                rusqlite::params![source, stage],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "done");
    }
    assert_eq!(
        jobs::ledger(&store).unwrap().unwrap().followup_charged_ms,
        policy::NATIVE_DEADLINE_MS
    );
}

fn scoped_fixture() -> (tempfile::TempDir, Store, String, String, String) {
    let (root, store, source) = fixture();
    let mut inventory = store.inventory().unwrap();
    let mut owner_asset = inventory.assets[0].clone();
    owner_asset.id = "fictional-owner-source".into();
    owner_asset.copies.clear();
    inventory.assets.push(owner_asset.clone());
    inventory.snapshot = "scoped-fixture".into();
    store.write(|tx| {
        tx.execute("INSERT INTO snapshots(id,body) VALUES(?,?)", rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?])?;
        tx.set("inventory", &inventory.snapshot)?;
        for (asset, embedding) in [(&owner_asset.id, vec![1.,0.]), (&source, vec![0.,1.])] {
            tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,body,attempts) VALUES(?,?,'faces',?,'done',?,1)", rusqlite::params![format!("faces-{asset}"),asset,crate::animals::NATIVE,json!({"faces":[{"box":[0.1,0.1,0.2,0.3],"detection_confidence":1.0,"embedding":embedding,"thumbnail":""}]}).to_string()])?;
        }
        Ok(())
    }).unwrap();
    scouting::freeze_identity_base(&store).unwrap();
    let people = scouting::people(&store).unwrap();
    let owner = people
        .iter()
        .find(|p| p.faces.iter().any(|f| f.asset == owner_asset.id))
        .unwrap()
        .id
        .clone();
    let named = people
        .iter()
        .find(|p| p.faces.iter().any(|f| f.asset == source))
        .unwrap()
        .id
        .clone();
    scouting::feedback(&store, "owner", json!({"person":owner})).unwrap();
    scouting::feedback(
        &store,
        "name",
        json!({"person":named,"label":"Fictional connection"}),
    )
    .unwrap();
    let mut current = index::build(&store).unwrap();
    scope::configure(&store, &mut current, &[]).unwrap();
    assert!(scope::allows_source(&current, &source));
    let revision = scope::identity_revision(&current).unwrap().unwrap();
    (root, store, source, named, revision)
}
fn config() -> visual::Config {
    visual::Config {
        version: "fixture".into(),
        contract: "fixture".into(),
        model_digest: "fixture".into(),
        worker_digest: "fixture".into(),
        sample: "fixture".into(),
        max_tokens: 1024,
        max_seconds: 300,
        max_repairs: 1,
        max_batch_width: 1,
        max_alignment_tokens: 100,
        max_input_tokens: 4096,
        mode: "fixture".into(),
    }
}
fn observation_input(store: &Store, source: &str, config: &visual::Config) -> JobInput {
    let faces: Vec<_> = scouting::faces(store)
        .unwrap()
        .into_iter()
        .filter(|f| f.asset == source)
        .collect();
    let mut context = crate::workflow::image_context(store, &faces, &json!({"ocr":[]})).unwrap();
    crate::animals::scene::context(store, source, &mut context).unwrap();
    let prompt = crate::workflow::observation_prompt(&context).unwrap();
    let schema = crate::workflow::observation_schema(&context).unwrap();
    job_input(
        TaskKind::Observe,
        source,
        json!({"source":source,"context":context,"prompt":prompt,"schema":schema}),
        &config.worker_digest,
        &config.model_digest,
        BTreeSet::new(),
    )
}
fn empty_observation(id: &str) -> Value {
    json!({"results":[{"id":id,"body":{"medium":"photograph","layout":"single_scene","visible":[],"documentary":[],"uncertainties":[],"scene_context":{"settings":[]},"person_observations":[]}}]})
}

#[test]
fn interrupted_observation_after_name_removal_is_terminal_without_redispatch_or_refund() {
    let (root, store, source, named, expected) = scoped_fixture();
    let config = config();
    let input = observation_input(&store, &source, &config);
    let job = jobs::reserve(&store, input.clone(), false, 1).unwrap();
    let raw = empty_observation(&job.id);
    jobs::record_response(&store, &job.id, raw.clone()).unwrap();
    jobs::recover(&store).unwrap();
    let before = jobs::ledger(&store).unwrap().unwrap();
    scouting::feedback(&store, "name", json!({"person":named,"label":""})).unwrap();
    assert_eq!(
        observation_input(&store, &source, &config).id().unwrap(),
        input.id().unwrap()
    );
    assert!(
        observe(
            &store,
            &source,
            &root.path().join("absent-worker"),
            &root.path().join("absent-model"),
            &config,
            &mut None,
            Some(&expected)
        )
        .is_err()
    );
    let saved = jobs::load(&store, &job.id).unwrap().unwrap();
    assert_eq!(saved.status, JobStatus::Inapplicable);
    assert_eq!(saved.attempts.len(), 1);
    assert_eq!(saved.attempts[0].raw_response, Some(raw));
    let after = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(before.followup_charged_ms, after.followup_charged_ms);
    assert_eq!(before.visual_sources, after.visual_sources);
    assert!(records(&store).unwrap().is_empty());
}

#[test]
fn changed_owner_stops_saved_tranche_before_any_native_or_model_reservation() {
    let (root, store, source, _named, expected) = scoped_fixture();
    store
        .write(|tx| tx.set("visual_config", &serde_json::to_string(&config())?))
        .unwrap();
    let budget = jobs::ledger(&store).unwrap().unwrap();
    let mut plan = Plan {
        schema_version: VERSION.into(),
        selection_policy: String::new(),
        id: "fixture-tranche".into(),
        input_revision: "fixture".into(),
        tranche: budget.active_tranche.clone().unwrap(),
        questions: vec![],
        reasons: BTreeMap::new(),
        independent_before: BTreeSet::new(),
        state: "pending".into(),
        completed_sources: BTreeSet::new(),
        failures: BTreeMap::new(),
        scope_revision: Some(expected),
    };
    scouting::feedback(&store, "owner", json!({"person":null})).unwrap();
    run_tranche(
        &store,
        &mut plan,
        &root.path().join("absent-native"),
        &root.path().join("absent-inference"),
        &root.path().join("absent-model"),
        |_| {},
    )
    .unwrap();
    assert_eq!(plan.state, "complete_with_gaps");
    assert!(plan.completed_sources.contains(&source));
    assert!(plan.failures[&source].contains("selection changed"));
    assert_eq!(jobs::ledger(&store).unwrap().unwrap(), budget);
    assert!(
        persistence::list::<jobs::Job>(&store, RecordKind::Job)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn unchanged_identity_dispatches_sources_the_partial_index_cannot_relate() {
    // Selection ranks sources over the complete evidence (relationship-photo,
    // place and animal evidence included). A source tied to a named person
    // only by that evidence must not be rejected at dispatch as a changed
    // selection while the owner and names are unchanged.
    let (root, store, _source, _named, expected) = scoped_fixture();
    let mut inventory = store.inventory().unwrap();
    let mut unlinked = inventory.assets[0].clone();
    unlinked.id = "fictional-unlinked-source".into();
    unlinked.copies.clear();
    inventory.assets.push(unlinked.clone());
    inventory.snapshot = "scoped-fixture-unlinked".into();
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO snapshots(id,body) VALUES(?,?)",
                rusqlite::params![inventory.snapshot, serde_json::to_string(&inventory)?],
            )?;
            tx.set("inventory", &inventory.snapshot)?;
            tx.set("visual_config", &serde_json::to_string(&config())?)
        })
        .unwrap();
    let mut current = index::build(&store).unwrap();
    scope::configure(&store, &mut current, &[]).unwrap();
    assert!(!scope::allows_source(&current, &unlinked.id));
    let budget = jobs::ledger(&store).unwrap().unwrap();
    let mut tranche = budget.active_tranche.clone().unwrap();
    tranche.sources = BTreeSet::from([unlinked.id.clone()]);
    let mut plan = Plan {
        schema_version: VERSION.into(),
        selection_policy: String::new(),
        id: "fixture-tranche".into(),
        input_revision: "fixture".into(),
        tranche,
        questions: vec![],
        reasons: BTreeMap::new(),
        independent_before: BTreeSet::new(),
        state: "pending".into(),
        completed_sources: BTreeSet::new(),
        failures: BTreeMap::new(),
        scope_revision: Some(expected),
    };
    run_tranche(
        &store,
        &mut plan,
        &root.path().join("absent-native"),
        &root.path().join("absent-inference"),
        &root.path().join("absent-model"),
        |_| {},
    )
    .unwrap();
    assert!(plan.completed_sources.contains(&unlinked.id));
    assert!(
        plan.failures
            .get(&unlinked.id)
            .is_none_or(|reason| !reason.contains("selection changed")),
        "{:?}",
        plan.failures
    );
}

#[test]
fn unnamed_only_evidence_and_additional_unnamed_faces_cannot_create_scoped_gain() {
    let (_root, store, source, named, _) = scoped_fixture();
    let mut index = index::build(&store).unwrap();
    scope::configure(&store, &mut index, &[]).unwrap();
    let owner = index.scope.as_ref().unwrap().owner.clone().unwrap();
    let named = index.entities[&named].subject.clone();
    let stranger = SubjectRef {
        id: "unnamed-person".into(),
        ..named.clone()
    };
    index.evidence.clear();
    let row = |feature| EvidenceRecord {
        id: String::new(),
        feature,
        producer_version: "fixture".into(),
        sources: vec![SourceRegion {
            source_id: source.clone(),
            region_id: None,
            bbox: None,
            utf8_span: None,
        }],
        root_sources: BTreeSet::from([source.clone()]),
        copy_units: BTreeSet::from([source.clone()]),
        episode_units: BTreeSet::from([source.clone()]),
        dependencies: BTreeSet::new(),
        binding: BindingReliability::SourceBound,
        transcription: TranscriptionQuality::LiteralSource,
        observed: Period::default(),
    };
    let context = |subjects| {
        row(EvidenceFeature::Context {
            feature: ContextFeature::Copresence,
            subjects,
            polarity: Polarity::Positive,
        })
    };
    index
        .insert(context(vec![owner.clone(), named.clone()]))
        .unwrap();
    let baseline = independent_signals(&store, &index).unwrap();
    assert_eq!(baseline.len(), 1);
    index
        .insert(context(vec![
            owner.clone(),
            named.clone(),
            stranger.clone(),
        ]))
        .unwrap();
    index
        .insert(context(vec![owner.clone(), stranger.clone()]))
        .unwrap();
    index
        .insert(row(EvidenceFeature::Context {
            feature: ContextFeature::ScenePresence,
            subjects: vec![stranger.clone()],
            polarity: Polarity::Positive,
        }))
        .unwrap();
    index
        .insert(row(EvidenceFeature::LiteralField {
            field: "name".into(),
            literal: "An unrelated unnamed identity".into(),
            normalized: None,
            subject: stranger,
            document_role: "holder".into(),
        }))
        .unwrap();
    assert_eq!(independent_signals(&store, &index).unwrap(), baseline);
    index
        .insert(row(EvidenceFeature::Statement {
            predicate: Predicate::FriendOf,
            subject: owner,
            object: Some(named),
            polarity: Polarity::Positive,
            literal: "An explicit fictional relationship".into(),
            speaker: None,
        }))
        .unwrap();
    assert!(independent_signals(&store, &index).unwrap().len() > baseline.len());
    index.scope.as_mut().unwrap().owner = None;
    assert!(independent_signals(&store, &index).unwrap().is_empty());
}

#[cfg(unix)]
fn feedback_during_worker(
    root: &Path,
    store: &Store,
    named: String,
) -> std::thread::JoinHandle<()> {
    let ready = root.join("request-ready");
    let resume = root.join("request-continue");
    let run = store.root.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() {
            assert!(Instant::now() < deadline, "Fixture worker did not start");
            std::thread::sleep(Duration::from_millis(5));
        }
        let other = Store::open_live(&run).unwrap();
        scouting::feedback(&other, "name", json!({"person":named,"label":""})).unwrap();
        std::fs::write(resume, b"continue").unwrap();
    })
}

#[cfg(unix)]
fn fixture_worker(root: &Path, native: bool) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join(if native { "native.py" } else { "inference.py" });
    let code = r#"#!/usr/bin/python3
import json,sys,time
from pathlib import Path
root=Path(__file__).parent
native=NATIVE_VALUE
print(json.dumps({'ready':'atlas-native-v4' if native else 'fixture-model'}),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 if 'measure' in r:
  print(json.dumps({'measurements':[{'id':x['id'],'input_tokens':300} for x in r['measure']]}),flush=True);continue
 (root/'request-ready').write_text('ready')
 deadline=time.monotonic()+10
 while not (root/'request-continue').exists():
  if time.monotonic()>deadline:sys.exit(2)
  time.sleep(.005)
 if native:
  stages={s:{'status':'complete','schema_version':'animal-detections-1' if s=='animals' else s+'-1','payload':{s:[],'detector_version':'fixture'}} for s in r['stages']}
  out={'protocol':r['protocol'],'source_hash':r['source_hash'],'orientation_policy':'exif-once','coordinate_space':'normalized-oriented-top-left','width':100,'height':100,'stages':stages}
 else:
  out={'results':[{'id':r['batch'][0]['id'],'body':{'medium':'photograph','layout':'single_scene','visible':[],'documentary':[],'uncertainties':[],'scene_context':{'settings':[]}}}]}
 print(json.dumps(out),flush=True)
"#.replace("NATIVE_VALUE",if native {"True"} else {"False"});
    std::fs::write(&path, code).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn name_change_during_model_response_preserves_raw_charge_but_rejects_adoption() {
    let (root, store, source, named, expected) = scoped_fixture();
    let worker = fixture_worker(root.path(), false);
    let model = root.path().join("model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(model.join("config.json"), b"{}").unwrap();
    let mut config = config();
    config.worker_digest = visual::file_digest(&worker).unwrap();
    config.model_digest =
        digest(&serde_json::to_vec(&visual::fingerprint_model(&model).unwrap()).unwrap());
    let writer = feedback_during_worker(root.path(), &store, named);
    let result = observe(
        &store,
        &source,
        &worker,
        &model,
        &config,
        &mut None,
        Some(&expected),
    );
    writer.join().unwrap();
    assert!(result.is_err());
    let saved = persistence::list::<jobs::Job>(&store, RecordKind::Job).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].status, JobStatus::Inapplicable);
    assert_eq!(saved[0].attempts.len(), 1);
    assert!(saved[0].attempts[0].raw_response.is_some());
    assert_eq!(
        jobs::ledger(&store).unwrap().unwrap().followup_charged_ms,
        saved[0].attempts[0].charged_ms
    );
    assert!(records(&store).unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn name_change_during_native_probe_prevents_observe_and_preserves_existing_faces() {
    let (root, store, source, named, expected) = scoped_fixture();
    let native = fixture_worker(root.path(), true);
    store
        .write(|tx| tx.set("visual_config", &serde_json::to_string(&config())?))
        .unwrap();
    let mut plan = Plan {
        schema_version: VERSION.into(),
        selection_policy: String::new(),
        id: "fixture-tranche".into(),
        input_revision: "fixture".into(),
        tranche: jobs::ledger(&store)
            .unwrap()
            .unwrap()
            .active_tranche
            .unwrap(),
        questions: vec![],
        reasons: BTreeMap::new(),
        independent_before: BTreeSet::new(),
        state: "pending".into(),
        completed_sources: BTreeSet::new(),
        failures: BTreeMap::new(),
        scope_revision: Some(expected),
    };
    let faces: String = store
        .db
        .query_row(
            "SELECT body FROM observations WHERE asset=? AND stage='faces'",
            [&source],
            |r| r.get(0),
        )
        .unwrap();
    let writer = feedback_during_worker(root.path(), &store, named);
    run_tranche(
        &store,
        &mut plan,
        &native,
        &root.path().join("absent-inference"),
        &root.path().join("absent-model"),
        |_| {},
    )
    .unwrap();
    writer.join().unwrap();
    assert!(plan.failures[&source].contains("selection changed"));
    let saved = persistence::list::<jobs::Job>(&store, RecordKind::Job).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].input.task, TaskKind::Probe);
    assert_eq!(saved[0].status, JobStatus::Inapplicable);
    assert_eq!(saved[0].attempts.len(), 1);
    assert!(saved[0].attempts[0].raw_response.is_some());
    let after: String = store
        .db
        .query_row(
            "SELECT body FROM observations WHERE asset=? AND stage='faces'",
            [&source],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(after, faces);
    assert!(records(&store).unwrap().is_empty());
}
