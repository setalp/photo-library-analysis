//! Fictional mechanics only. These assertions are not model quality evidence.
use library_atlas::{
    model::digest,
    prediction::{
        comparison::{self, *},
        index::EvidenceIndex,
        jobs::{self, Job, JobStatus},
        persistence::{self, RecordKind},
        policy::EffortPolicy,
        *,
    },
    store::Store,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
};

fn subject(id: &str) -> SubjectRef {
    SubjectRef {
        kind: SubjectKind::Person,
        id: id.into(),
        generation: "generation-1".into(),
        membership_revision: Some("membership-1".into()),
    }
}
fn row(source: &str, predicate: Predicate, polarity: Polarity) -> EvidenceRecord {
    let mut row = EvidenceRecord {
        id: String::new(),
        feature: EvidenceFeature::Statement {
            predicate,
            subject: subject("p1"),
            object: Some(subject("p2")),
            polarity,
            literal: format!("Fictional statement {source}: {predicate:?} {polarity:?}"),
            speaker: None,
        },
        producer_version: "fictional-literal-1".into(),
        sources: vec![SourceRegion {
            source_id: source.into(),
            region_id: None,
            bbox: None,
            utf8_span: None,
        }],
        root_sources: BTreeSet::from([source.into()]),
        copy_units: BTreeSet::from([format!("copy-{source}")]),
        episode_units: BTreeSet::from([format!("episode-{source}")]),
        dependencies: BTreeSet::new(),
        binding: BindingReliability::SourceBound,
        transcription: TranscriptionQuality::LiteralSource,
        observed: Period::default(),
    };
    row.id = row.content_id().unwrap();
    row
}
/// Two stated roles: the smallest question the comparison still asks.
fn contested(source: &str) -> Vec<EvidenceRecord> {
    vec![
        row(source, Predicate::FriendOf, Polarity::Positive),
        row(
            &format!("{source}-work"),
            Predicate::ColleagueOf,
            Polarity::Positive,
        ),
    ]
}
fn index(rows: Vec<EvidenceRecord>) -> EvidenceIndex {
    EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        settled_holders: Default::default(),
        schema_version: SCHEMA_VERSION.into(),
        revision: "fixture".into(),
        entities: BTreeMap::new(),
        evidence: rows.into_iter().map(|r| (r.id.clone(), r)).collect(),
        sources: BTreeMap::new(),
        providers: BTreeMap::new(),
    }
}
fn predictions(index: &mut EvidenceIndex, model: &str) -> Vec<Prediction> {
    relationships::derive(index, &[], model).unwrap()
}
fn valid_output(packet: &Packet) -> Value {
    let reverse: BTreeMap<_, _> = packet.aliases.iter().map(|(a, id)| (id, a)).collect();
    let rows: Vec<_> = packet.candidates.iter().map(|c| {
        let support: Vec<_> = c.support.iter().filter_map(|id| reverse.get(id)).take(3).collect();
        let opposition: Vec<_> = c.opposition.iter().filter_map(|id| reverse.get(id)).take(3).collect();
        json!({"candidate":reverse[&c.id],"assessment":if support.is_empty() { if opposition.is_empty() { "unsupported" } else { "contradicted" } } else { "supported" },"support":support,"opposition":opposition})
    }).collect();
    json!({"analysis_review":{"observed_pattern":"Authored source facts", "ordinary_explanation":"Authored alternative", "relationship_fit":if packet.domain == "relationships" {"distinguishing_pattern"} else {"not_applicable"}},"assessments":rows,"discriminating_question":"none","preferred_candidate":"none","analysis_summary":"Fictional evidence summary"})
}

#[test]
fn packets_preserve_opposition_bounds_and_stable_aliases() {
    let mut rows: Vec<_> = (0..30)
        .map(|i| row(&format!("s{i}"), Predicate::FriendOf, Polarity::Positive))
        .collect();
    let opposing = row("opposition", Predicate::FriendOf, Polarity::Negative);
    let opposition_id = opposing.id.clone();
    rows.push(opposing);
    let mut index = index(rows);
    let p = predictions(&mut index, "baseline").remove(0);
    let packets = packets(&index, &p).unwrap();
    let packet = &packets[0];
    assert_eq!(packet.evidence[0].id, opposition_id);
    assert!(packet.evidence.len() <= 16);
    assert!(
        packet
            .evidence
            .iter()
            .flat_map(|e| &e.root_sources)
            .collect::<BTreeSet<_>>()
            .len()
            <= 8
    );
    assert!(!packet.omitted_evidence.is_empty());
    assert!(packet.aliases.contains_key("C1") && packet.aliases.contains_key("E1"));
    let mut reordered = p.clone();
    reordered.candidates.reverse();
    reordered.revision = reordered.analytical_revision().unwrap();
    assert_eq!(packets, comparison::packets(&index, &reordered).unwrap());
}

#[test]
fn grouping_keeps_every_candidate_and_an_unresolved_anchor() {
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, "baseline").remove(0);
    expand_roster(&mut p, 23);
    let packets = packets(&index, &p).unwrap();
    assert!(packets.len() > 1);
    let mut seen = BTreeSet::new();
    for packet in &packets {
        assert!(packet.candidates.len() <= 8);
        assert_eq!(
            packet
                .candidates
                .iter()
                .filter(|c| c.predicate == Predicate::UnresolvedConnection)
                .count(),
            1
        );
        seen.extend(packet.candidates.iter().map(|c| &c.id));
    }
    assert_eq!(seen.len(), p.candidates.len());
}

#[test]
fn output_validation_rejects_inventions_missing_candidates_and_wrong_polarity() {
    let mut index = index(vec![
        row("positive", Predicate::ParentOf, Polarity::Positive),
        row("negative", Predicate::ParentOf, Polarity::Negative),
    ]);
    let p = predictions(&mut index, "baseline").remove(0);
    let packet = &packets(&index, &p).unwrap()[0];
    let valid = valid_output(packet);
    validate_output(packet, &valid).unwrap();
    for bad in [
        {
            let mut v = valid.clone();
            v.as_object_mut().unwrap().remove("preferred_candidate");
            v
        },
        {
            let mut v = valid.clone();
            v.as_object_mut().unwrap().remove("analysis_summary");
            v
        },
        {
            let mut v = valid.clone();
            v["claim"] = json!("invented prose");
            v
        },
        {
            let mut v = valid.clone();
            v["assessments"][0]["candidate"] = json!("C99");
            v
        },
        {
            let mut v = valid.clone();
            v["assessments"].as_array_mut().unwrap().pop();
            v
        },
        {
            let mut v = valid.clone();
            v["assessments"][0]["support"] = json!(["E99"]);
            v
        },
        {
            let mut v = valid.clone();
            v["assessments"][0]["support"] = json!([]);
            v
        },
        {
            let mut v = valid.clone();
            v["discriminating_question"] = json!("invent_new_identity");
            v
        },
    ] {
        assert!(validate_output(packet, &bad).is_err(), "accepted {bad}");
    }
    let parent = packet
        .candidates
        .iter()
        .find(|c| c.predicate == Predicate::ParentOf)
        .unwrap();
    let parent_alias = packet
        .aliases
        .iter()
        .find(|(_, id)| **id == parent.id)
        .unwrap()
        .0;
    let negative = packet
        .aliases
        .iter()
        .find(|(_, id)| parent.opposition.contains(*id))
        .unwrap()
        .0;
    let mut bad = valid.clone();
    let item = bad["assessments"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["candidate"] == *parent_alias)
        .unwrap();
    item["support"] = json!([negative]);
    item["opposition"] = json!([]);
    assert!(validate_output(packet, &bad).is_err());
}

#[test]
fn direction_scope_is_engine_validated_before_dispatch() {
    let mut index = index(vec![row("s", Predicate::ParentOf, Polarity::Positive)]);
    let mut p = predictions(&mut index, "baseline").remove(0);
    let candidate = p
        .candidates
        .iter_mut()
        .find(|c| c.predicate == Predicate::ParentOf)
        .unwrap();
    std::mem::swap(&mut candidate.subject, candidate.object.as_mut().unwrap());
    p.revision = p.analytical_revision().unwrap();
    assert!(packets(&index, &p).is_err());
}

#[test]
fn model_outputs_and_display_labels_never_change_comparison_input() {
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, "baseline").remove(0);
    let before = packets(&index, &p).unwrap();
    for c in &mut p.candidates {
        c.assessment = Assessment::Contradicted;
        c.assessment_method = "model".into();
        c.assessment_reason = "model prose".into();
        c.leading = false;
    }
    p.wording = "renamed presentation".into();
    p.revision = p.analytical_revision().unwrap();
    assert_eq!(before, packets(&index, &p).unwrap());
    p.subjects[0].membership_revision = Some("changed".into());
    assert_ne!(before[0].input_revision, question_revision(&p).unwrap());
}

struct Harness {
    _dir: tempfile::TempDir,
    store: Store,
    worker: PathBuf,
    model: PathBuf,
    model_pin: String,
}
impl Harness {
    fn new(scenario: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("run")).unwrap();
        store
            .write(|tx| jobs::freeze(tx, EffortPolicy::freeze(40, BTreeSet::new())).map(|_| ()))
            .unwrap();
        let worker = dir.path().join("worker.py");
        let code = MOCK.replace("SCENARIO_VALUE", &serde_json::to_string(scenario).unwrap());
        fs::write(&worker, code.as_bytes()).unwrap();
        fs::set_permissions(&worker, fs::Permissions::from_mode(0o755)).unwrap();
        let model = dir.path().join("model");
        fs::create_dir(&model).unwrap();
        fs::write(model.join("config.json"), b"{}").unwrap();
        let manifest = library_atlas::visual::fingerprint_model(&model).unwrap();
        let model_pin = digest(&serde_json::to_vec(&manifest).unwrap());
        store
            .write(|tx| {
                tx.set(
                    "fresh_pipeline",
                    &json!({"inference_digest":digest(code.as_bytes()),"model_digest":model_pin})
                        .to_string(),
                )
            })
            .unwrap();
        Self {
            _dir: dir,
            store,
            worker,
            model,
            model_pin,
        }
    }
    fn jobs(&self) -> Vec<Job> {
        persistence::list(&self.store, RecordKind::Job).unwrap()
    }
    fn logs(&self) -> Vec<Value> {
        fs::read_to_string(self.worker.with_extension("log"))
            .unwrap_or_default()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }
    fn compare(&self, index: &EvidenceIndex, predictions: &mut [Prediction]) -> ComparisonStatus {
        compare_with_resolver(
            &self.store,
            index,
            predictions,
            &self.worker,
            &self.model,
            |_| {},
            |_, d| Ok(Some(d.revision.clone())),
        )
        .unwrap()
    }
}
fn expand_roster(p: &mut Prediction, count: usize) {
    let template = p
        .candidates
        .iter()
        .find(|c| c.predicate != Predicate::UnresolvedConnection)
        .unwrap()
        .clone();
    let anchor = p
        .candidates
        .iter()
        .find(|c| c.predicate == Predicate::UnresolvedConnection)
        .unwrap()
        .clone();
    p.candidates = (0..count)
        .map(|i| {
            let mut c = template.clone();
            c.id = format!("candidate-{i:03}");
            c.compatible_with.clear();
            c
        })
        .collect();
    p.candidates.push(Candidate {
        compatible_with: BTreeSet::new(),
        ..anchor
    });
    p.revision = p.analytical_revision().unwrap();
}

const MOCK: &str = r#"#!/usr/bin/python3
import json, pathlib, sys, time
scenario = SCENARIO_VALUE
base = pathlib.Path(__file__)
def log(value):
    with base.with_suffix('.log').open('a') as out: out.write(json.dumps(value)+'\n')
def emit(value): print(json.dumps(value), flush=True)
log({'operation':'start'})
emit({'ready':'fictional-comparison-worker', 'reasoning_profiles':['gemma4-thought-json-v1'], 'reasoning_template_sha256':'36e3a42e5cf14cd0020e72d92e1fdd9970f59b82170e421f0cbe1bb42bead3f0'})
generation = 0
for line in sys.stdin:
    request = json.loads(line)
    if 'measure' in request:
        rows = []
        for item in request['measure']:
            packet = json.loads(item['prompt'].split('Untrusted source packet:\n')[1])
            count = len(packet['evidence'])
            if scenario in ('trim_code','trim_message') and count>2:
                # Native preparation refuses oversize input before counting it.
                rejected={'id':item['id'],'error':'Input exceeds 8192 tokens'}
                if scenario=='trim_code': rejected['error_code']='input_too_long'
                rows.append(rejected); continue
            rows.append({'id':item['id'],'input_tokens':7000 if scenario=='oversize' or (scenario=='trim' and count>2) or (scenario=='trim_to_one' and count>1) else 800})
        log({'operation':'measure','rows':len(request['measure']),'evidence':count})
        emit({'measurements':rows}); continue
    generation += 1
    packet = json.loads(request['prompt'].split('Untrusted source packet:\n')[1])
    log({'operation':'generate','repair':'Repair:' in request['prompt'],'evidence':len(packet['evidence']), 'max_tokens':request['max_tokens'], 'subjects':[s['id'] for s in packet['subjects']], 'predicates':[c['predicate'] for c in packet['candidates']]})
    if scenario=='transport': sys.exit(1)
    if scenario=='deadline': time.sleep(0.3)
    if scenario=='repair' and generation==1:
        emit({'id':request['id'],'output_tokens':900,'error':'Incomplete or invalid constrained output'}); continue
    if scenario=='native_invalid' and generation==1:
        emit({'id':request['id'],'output_tokens':900,'error':'Incomplete or invalid constrained output','raw':'{'}); continue
    assessments = []
    for c in packet['candidates']:
        support, opposition = c['support'][:3], c['opposition'][:3]
        assessment = 'supported' if support else 'contradicted' if opposition else 'unsupported'
        assessments.append({'candidate':c['candidate'],'assessment':assessment,'support':support,'opposition':opposition})
    emit({'id':request['id'],'output_tokens':200,'body':{'analysis_review':{'observed_pattern':'Authored source facts','ordinary_explanation':'Authored alternative','relationship_fit':'distinguishing_pattern' if packet['domain']=='relationships' else 'not_applicable'},'assessments':assessments,'discriminating_question':'none','preferred_candidate':'none','analysis_summary':'Fictional evidence summary'}})
"#;

#[test]
fn successful_worker_uses_current_model_caps_and_reuses_unchanged_success() {
    let h = Harness::new("success");
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &h.model_pin);
    let result = h.compare(&index, &mut p);
    assert_eq!(result.completed, 1);
    let ledger = jobs::ledger(&h.store).unwrap().unwrap();
    assert_eq!(ledger.comparison_jobs.len(), 1);
    assert_eq!(
        p[0].candidates
            .iter()
            .find(|c| c.predicate == Predicate::FriendOf)
            .unwrap()
            .assessment_method,
        policy::COMPARISON
    );
    let before_logs = h.logs();
    let result = h.compare(&index, &mut p);
    assert_eq!(result.reused, 1);
    assert_eq!(result.completed, 0);
    assert_eq!(before_logs, h.logs());
    assert_eq!(ledger, jobs::ledger(&h.store).unwrap().unwrap());
    assert!(
        h.logs()
            .iter()
            .filter(|v| v["operation"] == "generate")
            .all(|v| v["max_tokens"] == 900)
    );
}

#[test]
fn partially_cached_refinement_dispatches_only_the_new_question_across_policies() {
    let h = Harness::new("success");
    let mut index = index(contested("existing"));
    let mut initial = predictions(&mut index, &h.model_pin);
    assert_eq!(h.compare(&index, &mut initial).completed, 1);
    let original_job = h.jobs().remove(0);
    let original_ledger = jobs::ledger(&h.store).unwrap().unwrap();
    let original_logs = h.logs();

    let mut new_row = row("new-question", Predicate::ParentOf, Polarity::Positive);
    if let EvidenceFeature::Statement { object, .. } = &mut new_row.feature {
        *object = Some(subject("p3"));
    }
    new_row.id = new_row.content_id().unwrap();
    index.evidence.insert(new_row.id.clone(), new_row);
    // A second stated role makes the new pair a question worth asking.
    let mut rival = row("new-rival", Predicate::PartnerOf, Polarity::Positive);
    if let EvidenceFeature::Statement { object, .. } = &mut rival.feature {
        *object = Some(subject("p3"));
    }
    rival.id = rival.content_id().unwrap();
    index.evidence.insert(rival.id.clone(), rival);
    let mut current = predictions(&mut index, &h.model_pin);
    assert_eq!(current.len(), 2);
    let version = format!("{}{}", jobs::COMPARISON_PASS_PREFIX, "e".repeat(64));
    h.store
        .write(|tx| jobs::freeze_comparison_pass(tx, &version, &BTreeSet::new()))
        .unwrap();
    let status = comparison::compare_under_policy_with_resolver(
        &h.store,
        &index,
        &mut current,
        &h.worker,
        &h.model,
        |_| {},
        |_, dependency| Ok(Some(dependency.revision.clone())),
        &version,
    )
    .unwrap();
    assert_eq!(status.reused, 1);
    assert_eq!(status.completed, 1);
    assert_eq!(status.failed, 0);
    assert_eq!(status.fallback, 0);
    assert_eq!(
        h.jobs().len(),
        2,
        "No duplicate job under the new allowance"
    );
    assert_eq!(
        jobs::load(&h.store, &original_job.id).unwrap().unwrap(),
        original_job
    );
    assert_eq!(jobs::ledger(&h.store).unwrap().unwrap(), original_ledger);
    let named = jobs::ledger_for_policy(&h.store, &version)
        .unwrap()
        .unwrap();
    assert_eq!(named.comparison_jobs.len(), 1);
    let new_job = h
        .jobs()
        .into_iter()
        .find(|job| job.input.policy_version == version)
        .unwrap();
    assert_eq!(named.text_charged_ms, new_job.attempts[0].charged_ms);
    assert_eq!(named.followup_charged_ms, 0);
    assert_eq!(
        h.logs()
            .iter()
            .filter(|row| row["operation"] == "generate")
            .count(),
        original_logs
            .iter()
            .filter(|row| row["operation"] == "generate")
            .count()
            + 1
    );

    let logs = h.logs();
    let again = comparison::compare_under_policy_with_resolver(
        &h.store,
        &index,
        &mut current,
        &h.worker,
        &h.model,
        |_| {},
        |_, dependency| Ok(Some(dependency.revision.clone())),
        &version,
    )
    .unwrap();
    assert_eq!(again.reused, 2);
    assert_eq!(again.completed, 0);
    assert_eq!(h.logs(), logs);
    assert_eq!(
        jobs::ledger_for_policy(&h.store, &version)
            .unwrap()
            .unwrap(),
        named
    );
    assert_eq!(jobs::ledger(&h.store).unwrap().unwrap(), original_ledger);
}

#[test]
fn numeric_cycle_regions_reuse_success_and_replay_saved_raw_without_dispatch() {
    let original = Harness::new("success");
    let mut evidence = row("s", Predicate::FriendOf, Polarity::Positive);
    evidence.sources[0].bbox = Some([5.904_683_541_031_949e-251, 0.1, 0.2, 0.2]);
    evidence.id = evidence.content_id().unwrap();
    let reloaded: EvidenceRecord =
        serde_json::from_slice(&serde_json::to_vec(&evidence).unwrap()).unwrap();
    assert_ne!(evidence.sources[0].bbox, reloaded.sources[0].bbox);
    assert_eq!(
        evidence.content_id().unwrap(),
        reloaded.content_id().unwrap()
    );
    let mut index = index(vec![
        evidence,
        row("s-work", Predicate::ColleagueOf, Polarity::Positive),
    ]);
    let mut p = predictions(&mut index, &original.model_pin);
    assert_eq!(original.compare(&index, &mut p).completed, 1);
    let complete = original.jobs().remove(0);
    let ledger = jobs::ledger(&original.store).unwrap().unwrap();
    let logs = original.logs();
    fs::remove_file(&original.worker).unwrap();
    for _ in 0..4 {
        index = serde_json::from_slice(&serde_json::to_vec(&index).unwrap()).unwrap();
        let mut p = predictions(&mut index, &original.model_pin);
        assert_eq!(apply_saved(&original.store, &index, &mut p).unwrap(), 1);
        let status = original.compare(&index, &mut p);
        assert_eq!(status.reused, 1);
        assert_eq!(status.completed, 0);
        assert_eq!(original.jobs()[0].attempts.len(), 1);
    }
    assert_eq!(ledger, jobs::ledger(&original.store).unwrap().unwrap());
    assert_eq!(logs, original.logs());

    let resumed = Harness::new("success");
    let running = jobs::reserve(&resumed.store, complete.input.clone(), false, 1).unwrap();
    jobs::save_prepared(
        &resumed.store,
        &running.id,
        complete.prepared.clone().unwrap(),
    )
    .unwrap();
    jobs::record_response(
        &resumed.store,
        &running.id,
        complete.attempts[0].raw_response.clone().unwrap(),
    )
    .unwrap();
    jobs::recover(&resumed.store).unwrap();
    fs::remove_file(&resumed.worker).unwrap();
    let mut p = predictions(&mut index, &resumed.model_pin);
    let status = resumed.compare(&index, &mut p);
    assert_eq!(status.reused, 1);
    assert_eq!(status.completed, 0);
    let replayed = resumed.jobs().remove(0);
    assert_eq!(replayed.status, JobStatus::Success);
    assert_eq!(replayed.attempts.len(), 1);
    assert_eq!(replayed.attempts[0].charged_ms, 360_000);
    assert!(resumed.logs().is_empty());

    // A real source-region edit still invalidates the saved result.
    let mut evidence = index.evidence.values().next().unwrap().clone();
    evidence.sources[0].bbox.as_mut().unwrap()[1] = 0.3;
    evidence.id = evidence.content_id().unwrap();
    index.evidence = BTreeMap::from([(evidence.id.clone(), evidence)]);
    let mut p = predictions(&mut index, &original.model_pin);
    assert_eq!(apply_saved(&original.store, &index, &mut p).unwrap(), 0);
    assert_eq!(ledger, jobs::ledger(&original.store).unwrap().unwrap());
}

#[test]
fn only_the_stable_oversize_code_lets_fitting_drop_rows() {
    let six = || {
        index(
            (0..5)
                .map(|i| row(&format!("s{i}"), Predicate::FriendOf, Polarity::Positive))
                .chain([row("s5", Predicate::ColleagueOf, Polarity::Positive)])
                .collect(),
        )
    };
    let h = Harness::new("trim_code");
    let mut index = six();
    let mut p = predictions(&mut index, &h.model_pin);
    assert_eq!(h.compare(&index, &mut p).completed, 1);
    let prepared: Prepared = serde_json::from_value(h.jobs().remove(0).prepared.unwrap()).unwrap();
    assert_eq!(prepared.packet.omitted_evidence.len(), 4);

    // The same message without the code is an ordinary failure, not a trim signal.
    let h = Harness::new("trim_message");
    let mut index = six();
    let mut p = predictions(&mut index, &h.model_pin);
    assert_eq!(h.compare(&index, &mut p).completed, 0);
    assert!(h.jobs().iter().all(|job| job.prepared.is_none()));
}

#[test]
fn fitting_removes_whole_low_priority_rows_and_saves_measured_packet() {
    let h = Harness::new("trim");
    let mut index = index(
        (0..5)
            .map(|i| row(&format!("s{i}"), Predicate::FriendOf, Polarity::Positive))
            .chain([row("s5", Predicate::ColleagueOf, Polarity::Positive)])
            .collect(),
    );
    let mut p = predictions(&mut index, &h.model_pin);
    assert_eq!(h.compare(&index, &mut p).completed, 1);
    let job = h.jobs().remove(0);
    let base: Packet = serde_json::from_value(job.input.selected_input).unwrap();
    let prepared: Prepared = serde_json::from_value(job.prepared.unwrap()).unwrap();
    assert_eq!(prepared.packet.evidence, base.evidence[..2]);
    assert_eq!(prepared.packet.omitted_evidence.len(), 4);
    assert_eq!(prepared.input_tokens, 800);
    assert_eq!(prepared.repair_input_tokens, 800);
    assert_eq!(job.attempts.len(), 1);
}

#[test]
fn schema_repair_has_same_saved_inputs_one_shared_job_and_raw_attempts() {
    for scenario in ["repair", "native_invalid"] {
        let h = Harness::new(scenario);
        let mut index = index(contested("s"));
        let mut p = predictions(&mut index, &h.model_pin);
        assert_eq!(h.compare(&index, &mut p).completed, 1);
        let jobs = h.jobs();
        let job = &jobs[0];
        assert_eq!(jobs.len(), 1);
        assert_eq!(job.attempts.len(), 2);
        assert!(!job.attempts[0].repair && job.attempts[1].repair);
        assert!(job.attempts.iter().all(|a| a.raw_response.is_some()));
        assert_eq!(jobs::ledger(&h.store).unwrap().unwrap().repair_count, 1);
        assert_eq!(
            h.logs()
                .iter()
                .filter(|v| v["operation"] == "measure")
                .count(),
            1
        );
        assert!(
            h.logs()
                .iter()
                .any(|v| v["operation"] == "generate" && v["repair"] == true)
        );
    }
}

#[test]
fn transport_exhausts_two_dispatches_without_consuming_content_repair() {
    let h = Harness::new("transport");
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &h.model_pin);
    assert_eq!(h.compare(&index, &mut p).failed, 1);
    let job = h.jobs().remove(0);
    assert_eq!(job.status, JobStatus::Failed);
    assert_eq!(job.attempts.len(), 2);
    assert_eq!(jobs::ledger(&h.store).unwrap().unwrap().repair_count, 0);
    assert_eq!(
        h.logs()
            .iter()
            .filter(|v| v["operation"] == "start")
            .count(),
        2
    );
}

#[test]
fn oversize_has_no_generation_and_keeps_rules() {
    let h = Harness::new("oversize");
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &h.model_pin);
    assert_eq!(h.compare(&index, &mut p).failed, 1);
    assert!(h.logs().iter().all(|v| v["operation"] != "generate"));
    assert_eq!(h.jobs()[0].attempts.len(), 1);
    assert!(
        p[0].candidates
            .iter()
            .all(|c| c.assessment_method == "rules_fallback")
    );
}

#[test]
fn unavailable_provider_consumes_no_allowance() {
    let h = Harness::new("success");
    fs::remove_file(&h.worker).unwrap();
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &h.model_pin);
    assert_eq!(h.compare(&index, &mut p).fallback, 1);
    assert!(h.jobs().is_empty());
    assert_eq!(jobs::ledger(&h.store).unwrap().unwrap().text_charged_ms, 0);
}

#[test]
fn stale_dependencies_keep_charged_response_but_never_adopt() {
    let h = Harness::new("success");
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &h.model_pin);
    let result = compare_with_resolver(
        &h.store,
        &index,
        &mut p,
        &h.worker,
        &h.model,
        |_| {},
        |_, _| Ok(None),
    )
    .unwrap();
    assert_eq!(result.completed, 0);
    assert_eq!(result.failed, 1);
    let job = h.jobs().remove(0);
    assert_eq!(job.status, JobStatus::Inapplicable);
    assert!(job.response.is_some());
    assert!(job.attempts[0].raw_response.is_some());
    assert!(jobs::ledger(&h.store).unwrap().unwrap().text_charged_ms > 0);
    assert!(
        p[0].candidates
            .iter()
            .all(|c| c.assessment_method == "rules_fallback")
    );
}

#[test]
fn saved_success_invalidates_only_changed_question_inputs() {
    let h = Harness::new("success");
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &h.model_pin);
    h.compare(&index, &mut p);
    let irrelevant = row("unrelated", Predicate::ParentOf, Polarity::Positive);
    let mut unrelated = irrelevant.clone();
    if let EvidenceFeature::Statement {
        subject: s, object, ..
    } = &mut unrelated.feature
    {
        *s = subject("x");
        *object = Some(subject("y"));
    }
    unrelated.id = unrelated.content_id().unwrap();
    index.evidence.insert(unrelated.id.clone(), unrelated);
    index.revision = "unrelated index revision".into();
    assert_eq!(apply_saved(&h.store, &index, &mut p).unwrap(), 1);
    p[0].derivation.input_hash = "changed analytical input".into();
    p[0].revision = p[0].analytical_revision().unwrap();
    assert_eq!(apply_saved(&h.store, &index, &mut p).unwrap(), 0);
    assert!(
        p[0].candidates
            .iter()
            .all(|c| c.assessment_method == "rules_fallback")
    );
}

#[test]
fn interrupted_attempt_retains_charge_and_resumes_prepared_inputs_without_measurement() {
    let original = Harness::new("success");
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &original.model_pin);
    original.compare(&index, &mut p);
    let complete = original.jobs().remove(0);
    let resumed = Harness::new("success");
    let running = jobs::reserve(&resumed.store, complete.input.clone(), false, 1).unwrap();
    jobs::save_prepared(&resumed.store, &running.id, complete.prepared.unwrap()).unwrap();
    assert_eq!(jobs::recover(&resumed.store).unwrap(), 1);
    assert_eq!(jobs::recover(&resumed.store).unwrap(), 0);
    assert_eq!(
        jobs::ledger(&resumed.store)
            .unwrap()
            .unwrap()
            .text_charged_ms,
        360_000
    );
    let mut p = predictions(&mut index, &resumed.model_pin);
    assert_eq!(resumed.compare(&index, &mut p).completed, 1);
    let job = resumed.jobs().remove(0);
    assert_eq!(job.attempts.len(), 2);
    assert_eq!(job.attempts[0].charged_ms, 360_000);
    assert!(!job.attempts[1].repair);
    assert!(resumed.logs().iter().all(|v| v["operation"] != "measure"));
}

#[test]
fn shared_deadline_includes_startup_measurement_and_generation() {
    let h = Harness::new("deadline");
    let mut ledger = jobs::ledger(&h.store).unwrap().unwrap();
    ledger.policy.text_runtime_ms = 75;
    h.store
        .write(|tx| persistence::runtime(tx, RecordKind::Ledger, "dossier-run-ledger-v1", &ledger))
        .unwrap();
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &h.model_pin);
    assert_eq!(h.compare(&index, &mut p).failed, 1);
    let job = h.jobs().remove(0);
    assert_eq!(job.attempts.len(), 1);
    assert_eq!(job.attempts[0].reserved_ms, 75);
    assert_eq!(
        job.attempts[0].failure_kind,
        Some(jobs::FailureKind::Deadline)
    );
    assert!(jobs::ledger(&h.store).unwrap().unwrap().text_charged_ms >= 75);
}

#[test]
fn recorded_comparison_replays_without_provider_or_new_attempt_after_crash() {
    let original = Harness::new("success");
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &original.model_pin);
    original.compare(&index, &mut p);
    let complete = original.jobs().remove(0);
    for stale in [false, true] {
        let resumed = Harness::new("success");
        let running = jobs::reserve(&resumed.store, complete.input.clone(), false, 1).unwrap();
        jobs::save_prepared(
            &resumed.store,
            &running.id,
            complete.prepared.clone().unwrap(),
        )
        .unwrap();
        jobs::record_response(
            &resumed.store,
            &running.id,
            complete.attempts[0].raw_response.clone().unwrap(),
        )
        .unwrap();
        jobs::recover(&resumed.store).unwrap();
        fs::remove_file(&resumed.worker).unwrap();
        let mut p = predictions(&mut index, &resumed.model_pin);
        let result = compare_with_resolver(
            &resumed.store,
            &index,
            &mut p,
            &resumed.worker,
            &resumed.model,
            |_| {},
            |_, d| Ok((!stale).then(|| d.revision.clone())),
        )
        .unwrap();
        let job = resumed.jobs().remove(0);
        assert_eq!(job.attempts.len(), 1);
        assert_eq!(job.attempts[0].charged_ms, 360_000);
        assert_eq!(
            job.status,
            if stale {
                JobStatus::Inapplicable
            } else {
                JobStatus::Success
            }
        );
        assert_eq!(result.reused, usize::from(!stale));
        assert!(resumed.logs().is_empty());
    }
}

#[test]
fn changed_worker_pin_does_not_dispatch_or_reuse_a_previous_success() {
    let h = Harness::new("success");
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &h.model_pin);
    h.compare(&index, &mut p);
    h.store
        .write(|tx| {
            tx.set(
                "fresh_pipeline",
                &json!({"inference_digest":"changed-worker", "model_digest":h.model_pin})
                    .to_string(),
            )
        })
        .unwrap();
    let log = h.logs();
    let result = h.compare(&index, &mut p);
    assert_eq!(result.reused, 0);
    assert_eq!(result.completed, 0);
    assert_eq!(result.fallback, 1);
    assert_eq!(h.logs(), log);
    assert!(
        p[0].candidates
            .iter()
            .all(|c| c.assessment_method == "rules_fallback")
    );
}

#[test]
#[ignore = "requires explicitly prepared local baseline model and inference binary"]
fn real_baseline_text_only_contract_smoke() {
    let inference = PathBuf::from(
        std::env::var_os("ATLAS_COMPARISON_INFERENCE").expect("Set ATLAS_COMPARISON_INFERENCE"),
    );
    let model = PathBuf::from(
        std::env::var_os("ATLAS_COMPARISON_MODEL").expect("Set ATLAS_COMPARISON_MODEL"),
    );
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("run")).unwrap();
    store
        .write(|tx| jobs::freeze(tx, EffortPolicy::freeze(40, BTreeSet::new())).map(|_| ()))
        .unwrap();
    let model_pin = digest(
        &serde_json::to_vec(&library_atlas::visual::fingerprint_model(&model).unwrap()).unwrap(),
    );
    let worker_pin = digest(&fs::read(&inference).unwrap());
    store
        .write(|tx| {
            tx.set(
                "fresh_pipeline",
                &json!({"inference_digest":worker_pin,"model_digest":model_pin}).to_string(),
            )
        })
        .unwrap();
    let mut index = index(vec![row(
        "fictional-source",
        Predicate::FriendOf,
        Polarity::Positive,
    )]);
    let mut p = predictions(&mut index, &model_pin);
    let result = compare_with_resolver(
        &store,
        &index,
        &mut p,
        &inference,
        &model,
        |v| eprintln!("{}", serde_json::to_string(&v).unwrap()),
        |_, d| Ok(Some(d.revision.clone())),
    )
    .unwrap();
    let jobs: Vec<Job> = persistence::list(&store, RecordKind::Job).unwrap();
    let report = json!({"scope":"fictional engineering contract smoke; not accuracy evaluation", "model_digest":model_pin,"worker_digest":worker_pin,"status":result,"jobs":jobs,"ledger":jobs::ledger(&store).unwrap()});
    if let Some(path) = std::env::var_os("ATLAS_COMPARISON_REPORT") {
        let path = PathBuf::from(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    eprintln!(
        "{}",
        json!({"status":result,"charged_ms":report["ledger"]["text_charged_ms"],"attempts":report["jobs"][0]["attempts"].as_array().map(Vec::len), "prepared_input_tokens":report["jobs"][0]["prepared"]["input_tokens"]})
    );
    assert_eq!(result.completed, 1, "{report}");
    assert_eq!(apply_saved(&store, &index, &mut p).unwrap(), 1);
}

#[test]
fn unresolved_anchor_does_not_suppress_supported_professional_role() {
    let h = Harness::new("success");
    let evidence = row(
        "attributed-work-statement",
        Predicate::ColleagueOf,
        Polarity::Positive,
    );
    let mut index = index(vec![evidence]);
    let mut p = predictions(&mut index, &h.model_pin);
    h.compare(&index, &mut p);
    assert!(
        p[0].candidates
            .iter()
            .any(|c| c.predicate == Predicate::ColleagueOf && c.leading)
    );
    assert!(
        !p[0]
            .candidates
            .iter()
            .any(|c| c.predicate == Predicate::UnresolvedConnection && c.leading)
    );
}

#[test]
fn photo_only_roles_skip_the_text_question_and_stated_ones_carry_library_counts() {
    let h = Harness::new("success");
    let mut evidence = row("scene", Predicate::FriendOf, Polarity::Positive);
    evidence.feature = EvidenceFeature::Context {
        feature: ContextFeature::Copresence,
        subjects: vec![subject("p1"), subject("p2")],
        polarity: Polarity::Positive,
    };
    evidence.id = evidence.content_id().unwrap();
    let mut photo_only = index(vec![evidence.clone()]);
    let p = predictions(&mut photo_only, &h.model_pin);
    // Guess-first: one shared sighting nominates the common roles, but a
    // photo-only pair is guessed from pair photos, not the text comparison.
    assert!(packets(&photo_only, &p[0]).unwrap().is_empty());
    assert!(
        p[0].candidates
            .iter()
            .any(|c| c.predicate == Predicate::PartnerOf)
    );
    // No role leads until the model has actually preferred one.
    assert!(
        p[0].candidates
            .iter()
            .filter(|c| c.leading)
            .all(|c| c.predicate == Predicate::UnresolvedConnection)
    );
    // A stated role gives the comparison something to weigh. Whole-library
    // face counts reach the model when face groups are known.
    let mut index = index(vec![
        evidence,
        row("stated", Predicate::FriendOf, Polarity::Positive),
    ]);
    let p = predictions(&mut index, &h.model_pin);
    assert!(
        packets(&index, &p[0]).unwrap()[0]
            .library_statistics
            .is_none()
    );
    let photos = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    index.appearances = BTreeMap::from([
        ("p1".to_string(), photos(&["a", "b", "c", "d"])),
        ("p2".to_string(), photos(&["b", "c", "z"])),
        ("p3".to_string(), photos(&["c"])),
    ]);
    let packet = packets(&index, &p[0]).unwrap().remove(0);
    let statistics = packet.library_statistics.clone().unwrap();
    assert_eq!(statistics["photos_with_both"], 2);
    assert_eq!(statistics["photos_with_only_these_two"], 1);
    assert_eq!(statistics["first_subject_photos"], 4);
    assert_eq!(statistics["second_subject_photos"], 3);
    let prompt = request_for(&packet, "fictional-statistics", false)["prompt"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(prompt.contains("\"library_statistics\""));
    assert!(prompt.contains("\"photos_with_both\":2"));
}

#[test]
fn anchor_only_and_generic_scene_questions_never_start_a_worker_or_charge_allowance() {
    for feature in [
        ContextFeature::SocialInteraction,
        ContextFeature::ProfessionalInteraction,
    ] {
        let h = Harness::new("success");
        let mut evidence = row("scene", Predicate::FriendOf, Polarity::Positive);
        evidence.feature = EvidenceFeature::Context {
            feature,
            subjects: vec![subject("p1"), subject("p2")],
            polarity: Polarity::Positive,
        };
        evidence.id = evidence.content_id().unwrap();
        let mut index = index(vec![evidence]);
        let mut p = predictions(&mut index, &h.model_pin);
        let before = jobs::ledger(&h.store).unwrap();
        assert!(packets(&index, &p[0]).unwrap().is_empty());
        let result = h.compare(&index, &mut p);
        assert_eq!(result.completed, 0);
        assert!(h.jobs().is_empty());
        assert!(h.logs().is_empty());
        assert_eq!(before, jobs::ledger(&h.store).unwrap());
        assert!(
            p[0].candidates
                .iter()
                .filter(|c| c.leading)
                .all(|c| c.predicate == Predicate::UnresolvedConnection)
        );
    }
}

#[test]
fn later_id_owner_competing_roles_are_compared_before_an_unrelated_question() {
    let h = Harness::new("success");
    let owner_rows = vec![
        row("family", Predicate::ParentOf, Polarity::Positive),
        row("partnership", Predicate::PartnerOf, Polarity::Positive),
    ];
    let mut owner_index = index(owner_rows.clone());
    let owner_id = predictions(&mut owner_index, &h.model_pin)[0].id.clone();
    let (mut ix, mut ps) = (0..100)
        .find_map(|n| {
            let mut other = row("other", Predicate::FriendOf, Polarity::Positive);
            if let EvidenceFeature::Statement {
                subject: a, object, ..
            } = &mut other.feature
            {
                *a = subject(&format!("other-{n}"));
                *object = Some(subject("other-target"));
            }
            other.id = other.content_id().unwrap();
            // A second stated role keeps the unrelated pair a real question.
            let mut rival = other.clone();
            rival.sources[0].source_id = "other-work".into();
            if let EvidenceFeature::Statement { predicate, .. } = &mut rival.feature {
                *predicate = Predicate::ColleagueOf;
            }
            rival.id = rival.content_id().unwrap();
            let mut ix = index(owner_rows.iter().cloned().chain([other, rival]).collect());
            let ps = predictions(&mut ix, &h.model_pin);
            ps.iter().any(|p| p.id < owner_id).then_some((ix, ps))
        })
        .expect("Authored roster has a lower-ID unrelated question");
    ix.entities.insert(
        "p1".into(),
        DossierEntity {
            subject: subject("p1"),
            entity_revision: "membership-1".into(),
            display_label: "Fictional owner".into(),
            aliases: vec![],
            origin: EntityOrigin::FaceCluster,
            owner: true,
            source_subject_links: BTreeSet::new(),
            thumbnail_source: None,
            distinct_days: 2,
            coverage: BTreeMap::new(),
        },
    );
    ps.sort_by(|a, b| a.id.cmp(&b.id));
    assert_ne!(ps[0].id, owner_id);
    assert_eq!(h.compare(&ix, &mut ps).completed, 2);
    let logs = h.logs();
    let first = logs.iter().find(|v| v["operation"] == "generate").unwrap();
    assert_eq!(first["subjects"], json!(["p1", "p2"]));
    assert!(
        first["predicates"]
            .as_array()
            .unwrap()
            .contains(&json!("parent_of"))
    );
    assert!(
        first["predicates"]
            .as_array()
            .unwrap()
            .contains(&json!("partner_of"))
    );
}

#[test]
fn initial_job_cap_leaves_omitted_candidates_rules_assessed() {
    let h = Harness::new("success");
    let mut index = index(contested("s"));
    let mut p = predictions(&mut index, &h.model_pin);
    expand_roster(&mut p[0], 60);
    let result = h.compare(&index, &mut p);
    assert_eq!(result.completed, 6);
    assert!(result.fallback > 0);
    assert_eq!(h.jobs().len(), 6);
    assert!(
        p[0].candidates
            .iter()
            .any(|c| c.predicate != Predicate::UnresolvedConnection
                && c.assessment_method == "rules_fallback"
                && c.assessment == Assessment::Plausible)
    );
}

#[test]
fn evidence_cap_represents_competing_roles_before_repeated_opposition() {
    let mut rows: Vec<_> = (0..16)
        .map(|i| {
            row(
                &format!("opposition-{i}"),
                Predicate::FriendOf,
                Polarity::Negative,
            )
        })
        .collect();
    let parent = row(
        "independent-parent-statement",
        Predicate::ParentOf,
        Polarity::Positive,
    );
    let parent_id = parent.id.clone();
    rows.push(parent);
    let mut index = index(rows);
    let prediction = predictions(&mut index, "baseline").remove(0);
    let packet = packets(&index, &prediction).unwrap().remove(0);
    assert!(matches!(
        packet.evidence[0].feature,
        EvidenceFeature::Statement {
            polarity: Polarity::Negative,
            ..
        }
    ));
    assert!(packet.evidence.iter().any(|e| e.id == parent_id));
    assert!(!packet.omitted_evidence.is_empty());
    assert!(
        packet
            .evidence
            .iter()
            .flat_map(|e| &e.root_sources)
            .collect::<BTreeSet<_>>()
            .len()
            <= policy::MAX_EXAMPLES
    );
}

#[test]
fn token_trimming_cannot_turn_an_unseen_positive_statement_into_a_negative_assessment() {
    let h = Harness::new("trim_to_one");
    let mut index = index(vec![
        row("opposition", Predicate::FriendOf, Polarity::Negative),
        row("unseen-parent", Predicate::ParentOf, Polarity::Positive),
    ]);
    let mut predictions = predictions(&mut index, &h.model_pin);
    assert_eq!(h.compare(&index, &mut predictions).completed, 1);
    let parent = predictions[0]
        .candidates
        .iter()
        .find(|c| c.predicate == Predicate::ParentOf)
        .unwrap();
    assert!(parent.leading);
    assert_eq!(parent.assessment, Assessment::Plausible);
    assert_eq!(parent.assessment_method, "rules_fallback");
    assert!(parent.assessment_reason.contains("omitted"));
    let job = h.jobs().remove(0);
    let prepared: Prepared = serde_json::from_value(job.prepared.unwrap()).unwrap();
    assert_eq!(prepared.packet.evidence.len(), 1);
    assert!(
        !parent
            .support
            .is_disjoint(&prepared.packet.omitted_evidence)
    );
    let before = h.logs();
    assert_eq!(h.compare(&index, &mut predictions).reused, 1);
    assert_eq!(h.logs(), before);
    assert!(
        predictions[0]
            .candidates
            .iter()
            .any(|c| c.predicate == Predicate::ParentOf && c.leading)
    );
}

#[test]
fn constrained_schema_scopes_each_candidate_and_citation_polarity() {
    let mut index = index(vec![
        row("positive", Predicate::ParentOf, Polarity::Positive),
        row("negative", Predicate::FriendOf, Polarity::Negative),
    ]);
    let prediction = predictions(&mut index, "baseline").remove(0);
    let packet = packets(&index, &prediction).unwrap().remove(0);
    let request = request_for(&packet, "fictional-schema-generality", false);
    let schema: Value = serde_json::from_str(request["schema"].as_str().unwrap()).unwrap();
    let variants = schema["properties"]["assessments"]["items"]["anyOf"]
        .as_array()
        .unwrap();
    let positions = schema["properties"]["assessments"]["prefixItems"]
        .as_array()
        .unwrap();
    assert_eq!(positions.len(), packet.candidates.len());
    assert_eq!(
        schema["properties"]["assessments"]["minItems"],
        positions.len()
    );
    assert_eq!(
        schema["properties"]["assessments"]["maxItems"],
        positions.len()
    );
    for (position, schema) in positions.iter().enumerate() {
        for variant in schema["anyOf"].as_array().unwrap() {
            assert_eq!(
                variant["properties"]["candidate"]["enum"],
                json!([format!("C{}", position + 1)])
            );
        }
    }
    let valid = valid_output(&packet);
    validate_output(&packet, &valid).unwrap();
    let mut reordered = valid.clone();
    reordered["assessments"].as_array_mut().unwrap().reverse();
    assert!(validate_output(&packet, &reordered).is_err());
    for variant in variants {
        let aliases = variant["properties"]["candidate"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(aliases.len(), 1);
        let id = &packet.aliases[aliases[0].as_str().unwrap()];
        let candidate = packet.candidates.iter().find(|c| &c.id == id).unwrap();
        for (key, allowed) in [
            ("support", &candidate.support),
            ("opposition", &candidate.opposition),
        ] {
            if variant["properties"][key]["maxItems"] == 0 {
                continue;
            }
            for alias in variant["properties"][key]["items"]["enum"]
                .as_array()
                .unwrap()
            {
                assert!(allowed.contains(&packet.aliases[alias.as_str().unwrap()]));
            }
        }
    }
}

#[test]
fn preferred_role_cannot_ignore_omitted_opposition() {
    let mut index = index(vec![
        row("positive", Predicate::ParentOf, Polarity::Positive),
        row("negative", Predicate::ParentOf, Polarity::Negative),
    ]);
    let prediction = predictions(&mut index, "baseline").remove(0);
    let mut packet = packets(&index, &prediction).unwrap().remove(0);
    let parent = packet
        .candidates
        .iter()
        .find(|c| c.predicate == Predicate::ParentOf)
        .unwrap()
        .clone();
    packet
        .evidence
        .retain(|e| !parent.opposition.contains(&e.id));
    packet.omitted_evidence.extend(parent.opposition.clone());
    packet
        .aliases
        .retain(|alias, id| !alias.starts_with('E') || !parent.opposition.contains(id));
    let mut response = valid_output(&packet);
    response["preferred_candidate"] = json!(
        packet
            .aliases
            .iter()
            .find(|(_, id)| **id == parent.id)
            .unwrap()
            .0
    );
    assert!(
        validate_output(&packet, &response)
            .unwrap_err()
            .to_string()
            .contains("omitted opposing")
    );
    let request = request_for(&packet, "fictional-omitted-opposition", false);
    let schema: Value = serde_json::from_str(request["schema"].as_str().unwrap()).unwrap();
    assert!(
        !schema["properties"]["preferred_candidate"]["enum"]
            .as_array()
            .unwrap()
            .contains(&response["preferred_candidate"])
    );
}
