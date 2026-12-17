use library_atlas::{
    model::{Asset, Metadata, digest},
    prediction::{
        enrichment::*,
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
};

fn index(text: &str) -> EvidenceIndex {
    let mut index = EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        schema_version: SCHEMA_VERSION.into(),
        revision: String::new(),
        entities: BTreeMap::new(),
        evidence: BTreeMap::new(),
        sources: BTreeMap::from([(
            "source".into(),
            Asset {
                id: "source".into(),
                kind: "image".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: None,
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "fictional".into(),
            },
        )]),
        providers: BTreeMap::new(),
    };
    index
        .insert(EvidenceRecord {
            id: String::new(),
            feature: EvidenceFeature::SourceText {
                literal: text.into(),
                source_kind: "caption".into(),
            },
            producer_version: "fictional-source-v1".into(),
            sources: vec![SourceRegion {
                source_id: "source".into(),
                region_id: Some("T1".into()),
                bbox: None,
                utf8_span: None,
            }],
            root_sources: BTreeSet::from(["source".into()]),
            copy_units: BTreeSet::from(["copy".into()]),
            episode_units: BTreeSet::from(["episode".into()]),
            dependencies: BTreeSet::new(),
            binding: BindingReliability::SourceBound,
            transcription: TranscriptionQuality::LiteralSource,
            observed: Period::default(),
        })
        .unwrap();
    index
}
fn mention(
    id: &str,
    kind: &str,
    field: Option<&str>,
    subject: Option<&str>,
    quote: &str,
    text: &str,
) -> Value {
    let start = text.find(quote).unwrap();
    json!({"id":id,"kind":kind,"field":field,"subject":subject,"document_role":"holder","span":"S1","start":start,"end":start+quote.len(),"quote":quote})
}
fn output(text: &str) -> Value {
    let quote = "Riley Park's father is Morgan Park.";
    let start = text.find(quote).unwrap();
    json!({"mentions":[mention("M1","person",None,None,"Riley Park",text),mention("M2","person",None,None,"Morgan Park",text)],
        "statements":[{"predicate":"parent_of","subject":"M2","object":"M1","speaker":null,"polarity":"positive","span":"S1","start":start,"end":start+quote.len(),"quote":quote}],"dates":[],"normalizations":[]})
}

#[test]
fn named_parent_without_a_face_becomes_navigable_with_exact_statement_source() {
    let text = "Riley Park's father is Morgan Park.";
    let mut index = index(text);
    let packet = packets(&index).remove(0);
    let out = validate(&packet, &output(text)).unwrap();
    assert_eq!(
        adopt(&mut index, &packet, &out, "fictional-enrichment").unwrap(),
        3
    );
    assert_eq!(index.entities.len(), 2);
    assert!(
        index
            .entities
            .values()
            .all(|e| e.subject.membership_revision.is_none()
                && e.origin == EntityOrigin::Documentary)
    );
    let parent = index
        .entities
        .values()
        .find(|e| e.display_label == "Morgan Park")
        .unwrap()
        .subject
        .clone();
    let child = index
        .entities
        .values()
        .find(|e| e.display_label == "Riley Park")
        .unwrap()
        .subject
        .clone();
    assert!(index.evidence.values().any(|r| matches!(&r.feature, EvidenceFeature::Statement { predicate: Predicate::ParentOf, subject, object: Some(object), .. } if *subject == parent && *object == child)));
    let p = relationships::derive(&mut index, &[], "baseline").unwrap();
    assert!(p.iter().any(|p| {
        p.candidates
            .iter()
            .any(|c| c.predicate == Predicate::ParentOf && c.leading)
    }));
}

#[test]
fn validation_rejects_wrong_utf8_spans_invented_digits_unbound_pronouns_and_new_roles() {
    let text = "सीमा शर्मा. Riley Park's father is Morgan Park.";
    let index = index(text);
    let packet = packets(&index).remove(0);
    let valid = output(text);
    validate(&packet, &valid).unwrap();
    for bad in [
        {
            let mut v = valid.clone();
            v["mentions"][0]["start"] = json!(1);
            v
        },
        {
            let mut v = valid.clone();
            v["mentions"][0]["quote"] = json!("invented");
            v
        },
        {
            let mut v = valid.clone();
            v["statements"][0]["speaker"] = json!("M1");
            v
        },
        {
            let mut v = valid.clone();
            v["statements"][0]["subject"] = json!("M9");
            v
        },
        {
            let mut v = valid.clone();
            v["statements"][0]["predicate"] = json!("same_subject_as");
            v
        },
        {
            let mut v = valid.clone();
            v["statements"][0]["confidence"] = json!(0.99);
            v
        },
    ] {
        assert!(validate(&packet, &bad).is_err(), "accepted {bad}");
    }
    let multilingual = json!({"mentions":[mention("M1","person",None,None,"सीमा शर्मा",text)],"statements":[],"dates":[],"normalizations":[{"mention":"M1","kind":"name"}]});
    validate(&packet, &multilingual).unwrap();
}

#[test]
fn text_only_enrichment_keeps_the_reading_but_needs_corroboration_for_sensitive_values() {
    let text = "Name: Riley Park. Identifier: AB12345. Date of birth: 04/05/1990";
    let mut index = index(text);
    let (_, mut span) = index.evidence.pop_first().unwrap();
    span.feature = EvidenceFeature::SourceText {
        literal: text.into(),
        source_kind: "ocr_text_only".into(),
    };
    span.transcription = TranscriptionQuality::SupportedOcr;
    index.insert(span).unwrap();
    let packet = packets(&index).remove(0);
    let value = json!({
        "mentions":[
            mention("M1","person",None,None,"Riley Park",text),
            mention("M2","field",Some("identifier_value"),Some("M1"),"AB12345",text),
            mention("M3","field",Some("date_of_birth"),Some("M1"),"04/05/1990",text)
        ],
        "statements":[],"dates":[{"mention":"M3","role":"date_of_birth"}],"normalizations":[]
    });
    let out = validate(&packet, &value).unwrap();
    adopt(&mut index, &packet, &out, "fixture").unwrap();
    let predictions = domains::derive(&mut index, &[], "baseline").unwrap();
    for slot in ["date_of_birth", "identifier_value"] {
        let question = predictions
            .iter()
            .find(|p| p.semantic_slot.starts_with(slot))
            .unwrap();
        assert!(question.candidates.iter().all(|c| !c.leading));
    }
}

#[test]
fn enrichment_checks_all_printed_holders_and_their_own_ocr_rows() {
    let text = "Name: Alex Morgan";
    let dob = "Date of birth: 1980-05-12";
    for (holder_kind, second) in [
        ("ocr", None),
        ("ocr_text_only", None),
        ("ocr", Some("Full name: Riley Park")),
        ("ocr_text_only", Some("姓名：Riley Park")),
    ] {
        let mut idx = index(text);
        let (_, mut row) = idx.evidence.pop_first().unwrap();
        for (i, literal) in [Some(text), Some(dob), second]
            .into_iter()
            .flatten()
            .enumerate()
        {
            row.id.clear();
            row.feature = EvidenceFeature::SourceText {
                literal: literal.into(),
                source_kind: if i == 0 { holder_kind } else { "ocr" }.into(),
            };
            row.transcription = TranscriptionQuality::SupportedOcr;
            row.sources[0].region_id = Some(format!("T{}", i + 1));
            idx.insert(row.clone()).unwrap();
        }
        let packet = packets(&idx).remove(0);
        let mut field = mention(
            "M2",
            "field",
            Some("date_of_birth"),
            Some("M1"),
            "1980-05-12",
            dob,
        );
        field["span"] = json!("S2");
        let reply = json!({"mentions":[mention("M1","person",None,None,"Alex Morgan",text),field],
            "statements":[],"dates":[{"mention":"M2","role":"date_of_birth"}],"normalizations":[]});
        let result = validate(&packet, &reply);
        if second.is_some() {
            assert!(result.is_err());
            // Token trimming can hide the conflicting holder from the model.
            let mut trimmed = packet;
            trimmed
                .omitted_spans
                .insert(trimmed.spans.pop().unwrap().id);
            trimmed.aliases.remove("S3");
            let answer = validate(&trimmed, &reply).unwrap();
            assert_eq!(adopt(&mut idx, &trimmed, &answer, "fixture").unwrap(), 1);
            assert!(!idx.evidence.values().any(|r|
                matches!(&r.feature, EvidenceFeature::LiteralField { field, .. } if field == "date_of_birth")));
            continue;
        }
        adopt(&mut idx, &packet, &result.unwrap(), "fixture").unwrap();
        let predictions = domains::derive(&mut idx, &[], "fixture").unwrap();
        let date = predictions
            .iter()
            .find(|p| p.semantic_slot == "date_of_birth")
            .unwrap();
        assert_eq!(date.candidates[0].leading, holder_kind == "ocr");
        let source = &idx.evidence[date.candidates[0].support.first().unwrap()];
        assert!(
            source
                .sources
                .iter()
                .any(|r| r.region_id.as_deref() == Some("T1"))
        );
        assert!(
            source
                .sources
                .iter()
                .any(|r| r.region_id.as_deref() == Some("T2"))
        );
    }
}

#[test]
fn a_name_in_a_caption_cannot_replace_the_printed_holders_ocr_quality() {
    let text = "Alex Morgan";
    let mut idx = index(text);
    let mut row = idx.evidence.values().next().unwrap().clone();
    let dob = "Date of birth: 1980-05-12";
    for (id, literal, kind) in [
        ("T2", "Name: Alex Morgan", "ocr_text_only"),
        ("T3", dob, "ocr"),
    ] {
        row.id.clear();
        row.feature = EvidenceFeature::SourceText {
            literal: literal.into(),
            source_kind: kind.into(),
        };
        row.transcription = TranscriptionQuality::SupportedOcr;
        row.sources[0].region_id = Some(id.into());
        idx.insert(row.clone()).unwrap();
    }
    let packet = packets(&idx).remove(0);
    let mut field = mention(
        "M2",
        "field",
        Some("date_of_birth"),
        Some("M1"),
        "1980-05-12",
        dob,
    );
    field["span"] = json!("S3");
    let reply = json!({"mentions":[mention("M1","person",None,None,text,text),field],
        "statements":[],"dates":[{"mention":"M2","role":"date_of_birth"}],"normalizations":[]});
    let answer = validate(&packet, &reply).unwrap();
    adopt(&mut idx, &packet, &answer, "fixture").unwrap();
    let record = idx.evidence.values().find(|row|
        matches!(&row.feature, EvidenceFeature::LiteralField {field,..} if field=="date_of_birth")).unwrap();
    assert_eq!(record.transcription, TranscriptionQuality::UncertainOcr);
    assert!(
        record
            .sources
            .iter()
            .any(|r| r.region_id.as_deref() == Some("T2"))
    );
}

#[test]
fn fields_preserve_partial_literals_and_date_normalization_stays_engine_owned() {
    let text = "Name: Riley Park. Identifier: AB12…. Date of birth: 04/05/1990";
    let mut index = index(text);
    let packet = packets(&index).remove(0);
    let value = json!({"mentions":[mention("M1","person",None,None,"Riley Park",text),mention("M2","field",Some("identifier_value"),Some("M1"),"AB12…",text),mention("M3","field",Some("date_of_birth"),Some("M1"),"04/05/1990",text)],"statements":[],"dates":[{"mention":"M3","role":"date_of_birth"}],"normalizations":[]});
    let out = validate(&packet, &value).unwrap();
    adopt(&mut index, &packet, &out, "fictional-enrichment").unwrap();
    let p = domains::derive(&mut index, &[], "baseline").unwrap();
    assert!(p.iter().any(|p| {
        p.candidates
            .iter()
            .any(|c| matches!(&c.value,CandidateValue::Literal { value,.. } if value=="AB12…"))
    }));
    assert!(p.iter().any(|p| p.candidates.iter().any(|c| matches!(
        &c.value,
        CandidateValue::Date {
            value: DateValue::Day {
                year: 1990,
                month: 5,
                day: 4,
                ..
            }
        }
    ))));
    let mut wrong = value;
    wrong["dates"][0]["role"] = json!("wedding_date");
    assert!(validate(&packet, &wrong).is_err());
}

#[test]
fn aggregate_quotes_and_span_counts_are_bounded_without_literal_truncation() {
    let text = "x".repeat(257);
    let index = index(&text);
    let packet = packets(&index).remove(0);
    let value = json!({"mentions":[mention("M1","person",None,None,&text,&text)],"statements":[],"dates":[],"normalizations":[]});
    assert!(validate(&packet, &value).is_err());
    let request = request_for(&packet, "fixture", false);
    assert_eq!(request["max_tokens"], 1400);
    assert!(request["prompt"].as_str().unwrap().contains(&text));
}

#[test]
fn exact_quotes_cannot_launder_wrong_relationship_direction_or_issuer_contacts() {
    let text = "Riley Park's father is Morgan Park.";
    let packet = packets(&index(text)).remove(0);
    let mut reversed = output(text);
    reversed["statements"][0]["subject"] = json!("M1");
    reversed["statements"][0]["object"] = json!("M2");
    assert!(validate(&packet, &reversed).is_err());
    let text = "Riley Park and Morgan Park are colleagues.";
    let packet = packets(&index(text)).remove(0);
    let wrong = json!({"mentions":[mention("M1","person",None,None,"Riley Park",text),mention("M2","person",None,None,"Morgan Park",text)],"statements":[{"predicate":"parent_of","subject":"M1","object":"M2","speaker":null,"polarity":"positive","span":"S1","start":0,"end":text.len(),"quote":text}],"dates":[],"normalizations":[]});
    assert!(validate(&packet, &wrong).is_err());
    let text = "Name: Riley Park\nIssuer phone: 000-123-4567";
    let packet = packets(&index(text)).remove(0);
    let footer = json!({"mentions":[mention("M1","person",None,None,"Riley Park",text),mention("M2","field",Some("phone"),Some("M1"),"000-123-4567",text)],"statements":[],"dates":[],"normalizations":[]});
    assert!(validate(&packet, &footer).is_err());
    let text = "It is not true that Riley Park's father is Morgan Park.";
    let packet = packets(&index(text)).remove(0);
    assert!(validate(&packet, &output(text)).is_err());
}

#[test]
fn canonical_offsets_require_a_unique_exact_quote_and_preserve_raw_values() {
    let text = "Riley Park's father is Morgan Park.";
    let packet = packets(&index(text)).remove(0);
    let mut raw = output(text);
    raw["mentions"][0]["end"] = json!(999);
    raw["statements"][0]["end"] = json!(1);
    let canonical = canonicalize_offsets(&packet, &raw).unwrap();
    validate(&packet, &canonical).unwrap();
    assert_eq!(raw["mentions"][0]["end"], 999);
    assert_eq!(canonical["mentions"][0]["end"], 10);
    let repeated = "Riley Park. Riley Park's father is Morgan Park.";
    let packet = packets(&index(repeated)).remove(0);
    let mut ambiguous = output(repeated);
    ambiguous["mentions"][0]["start"] = json!(1);
    ambiguous["mentions"][0]["end"] = json!(3);
    assert!(canonicalize_offsets(&packet, &ambiguous).is_err());
    let mut invented = output(text);
    invented["mentions"][0]["quote"] = json!("Jamie Fictional");
    assert!(canonicalize_offsets(&packets(&index(text)).remove(0), &invented).is_err());
}

#[test]
fn hindi_directed_roles_preserve_marks_polarity_and_explicit_attribution() {
    let a = "आदित्य शर्मा";
    let b = "निशा शर्मा";
    assert_eq!(domains::normalize_name(b), b);
    let cases = [
        (
            format!("{a}, {b} के पिता हैं।"),
            "parent_of",
            "M1",
            "M2",
            "positive",
        ),
        (
            format!("{b} {a} की बेटी है।"),
            "parent_of",
            "M1",
            "M2",
            "positive",
        ),
        (
            format!("{a} {b} के पिता नहीं हैं।"),
            "parent_of",
            "M1",
            "M2",
            "negative",
        ),
        (
            format!("{a} {b} के पति हैं।"),
            "spouse_of",
            "M1",
            "M2",
            "positive",
        ),
        (
            format!("{a} और {b} सहकर्मी हैं।"),
            "colleague_of",
            "M1",
            "M2",
            "positive",
        ),
        (
            format!("नाम: {b}\nपिता: {a}"),
            "parent_of",
            "M1",
            "M2",
            "positive",
        ),
    ];
    for (text, predicate, subject, object, polarity) in cases {
        let packet = packets(&index(&text)).remove(0);
        let value = json!({"mentions":[mention("M1","person",None,None,a,&text),mention("M2","person",None,None,b,&text)],
            "statements":[{"predicate":predicate,"subject":subject,"object":object,"speaker":null,"polarity":polarity,"span":"S1","start":0,"end":text.len(),"quote":text}],"dates":[],"normalizations":[]});
        assert!(validate(&packet, &value).is_ok(), "{text}");
        if predicate == "parent_of" {
            let mut reversed = value.clone();
            reversed["statements"][0]["subject"] = json!("M2");
            reversed["statements"][0]["object"] = json!("M1");
            assert!(validate(&packet, &reversed).is_err(), "Reversed: {text}");
        }
        if polarity == "negative" {
            let mut wrong = value.clone();
            wrong["statements"][0]["polarity"] = json!("positive");
            assert!(validate(&packet, &wrong).is_err());
        }
        let mut speaker = value;
        speaker["statements"][0]["speaker"] = json!("M1");
        assert!(validate(&packet, &speaker).is_err());
    }
    for text in [
        format!("क्या {a} {b} के पिता हैं?"),
        format!("अफवाह है कि {a} {b} के पिता हैं।"),
    ] {
        let packet = packets(&index(&text)).remove(0);
        let value = json!({"mentions":[mention("M1","person",None,None,a,&text),mention("M2","person",None,None,b,&text)],
            "statements":[{"predicate":"parent_of","subject":"M1","object":"M2","speaker":null,"polarity":"positive","span":"S1","start":0,"end":text.len(),"quote":text}],"dates":[],"normalizations":[]});
        assert!(validate(&packet, &value).is_err());
    }
}

fn run_mock(
    scenario: &str,
    stale: bool,
) -> (tempfile::TempDir, Store, EvidenceIndex, EnrichmentStatus) {
    run_mock_with_region(scenario, stale, None)
}

fn index_with_region(text: &str, bbox: Option<[f64; 4]>) -> EvidenceIndex {
    let mut index = index(text);
    let mut row = index.evidence.values().next().unwrap().clone();
    row.sources[0].bbox = bbox;
    row.id = row.content_id().unwrap();
    index.evidence = BTreeMap::from([(row.id.clone(), row)]);
    index
}

fn run_mock_with_region(
    scenario: &str,
    stale: bool,
    bbox: Option<[f64; 4]>,
) -> (tempfile::TempDir, Store, EvidenceIndex, EnrichmentStatus) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("run")).unwrap();
    store
        .write(|tx| jobs::freeze(tx, EffortPolicy::freeze(40, BTreeSet::new())).map(|_| ()))
        .unwrap();
    let worker = dir.path().join("worker.py");
    let code = MOCK.replace("SCENARIO_VALUE", &serde_json::to_string(scenario).unwrap());
    fs::write(&worker, &code).unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o755)).unwrap();
    let model = dir.path().join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), b"{}").unwrap();
    let model_pin = digest(
        &serde_json::to_vec(&library_atlas::visual::fingerprint_model(&model).unwrap()).unwrap(),
    );
    store
        .write(|tx| {
            if scenario.starts_with("legacy") {
                tx.set("dossier_enrichment_contract", policy::ENRICHMENT)?;
            }
            tx.set(
                "fresh_pipeline",
                &json!({"inference_digest":digest(code.as_bytes()),"model_digest":model_pin})
                    .to_string(),
            )
        })
        .unwrap();
    let mut index = index_with_region("Riley Park's father is Morgan Park.", bbox);
    let status = run_index_with_resolver(
        &store,
        &mut index,
        &worker,
        &model,
        |_| {},
        |_, d| Ok((!stale).then(|| d.revision.clone())),
    )
    .unwrap();
    (dir, store, index, status)
}
const MOCK: &str = r#"#!/usr/bin/python3
import json, sys
scenario=SCENARIO_VALUE
print(json.dumps({'ready':'fictional-enrichment'}),flush=True)
calls=0
for line in sys.stdin:
 r=json.loads(line)
 if scenario.startswith('legacy'):
  prompts=r['measure'] if 'measure' in r else [r]
  assert all('EMPTY OUTPUT IS CORRECT' not in p['prompt'] for p in prompts)
 if 'measure' in r:
  print(json.dumps({'measurements':[{'id':p['id'],'input_tokens':7000 if scenario=='oversize' else 1200} for p in r['measure']]}),flush=True); continue
 calls+=1
 body={'mentions':[],'statements':[],'dates':[],'normalizations':[]}
 text=json.loads(r['prompt'].split('Untrusted source spans:\n')[1])['spans'][0]['text']
 for i,name in enumerate(['Riley Park','Morgan Park']):
  start=text.index(name); body['mentions'].append({'id':'M'+str(i+1),'kind':'person','field':None,'subject':None,'document_role':'holder','span':'S1','start':start,'end':start+len(name),'quote':name})
 body['statements']=[{'predicate':'parent_of','subject':'M2','object':'M1','speaker':None,'polarity':'positive','span':'S1','start':0,'end':len(text),'quote':text}]
 if scenario=='repair' and calls==1: body['mentions'][0]['quote']='invented'
 if scenario=='legacy_failed': body['mentions'][0]['quote']='invented'
 print(json.dumps({'id':r['id'],'output_tokens':280,'body':body}),flush=True)
"#;

#[test]
fn worker_repair_consumes_one_j_one_repair_and_reuses_success() {
    let (dir, store, mut index, status) = run_mock("repair", false);
    assert_eq!(status.completed, 1);
    assert_eq!(index.entities.len(), 2);
    let jobs: Vec<Job> = persistence::list(&store, RecordKind::Job).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].attempts.len(), 2);
    assert!(jobs[0].attempts[1].repair);
    let before = jobs::ledger(&store).unwrap().unwrap();
    assert_eq!(before.enrichment_jobs.len(), 1);
    assert_eq!(before.repair_count, 1);
    assert_eq!(before.comparison_jobs.len(), 0);
    let status = run_index_with_resolver(
        &store,
        &mut index,
        &dir.path().join("worker.py"),
        &dir.path().join("model"),
        |_| {},
        |_, d| Ok(Some(d.revision.clone())),
    )
    .unwrap();
    assert_eq!(status.reused, 1);
    assert_eq!(status.completed, 0);
    assert_eq!(before, jobs::ledger(&store).unwrap().unwrap());
}

#[test]
fn numeric_cycle_regions_reuse_enrichment_and_replay_saved_raw_without_dispatch() {
    let text = "Riley Park's father is Morgan Park.";
    let bbox = Some([5.904_683_541_031_949e-251, 0.1, 0.2, 0.2]);
    let (dir, original, _, status) = run_mock_with_region("success", false, bbox);
    assert_eq!(status.completed, 1);
    let complete = persistence::list::<Job>(&original, RecordKind::Job)
        .unwrap()
        .remove(0);
    let ledger = jobs::ledger(&original).unwrap().unwrap();
    fs::remove_file(dir.path().join("worker.py")).unwrap();
    let base = index_with_region(text, bbox);
    let mut current = base.clone();
    for _ in 0..4 {
        let previous = current.clone();
        current = serde_json::from_slice(&serde_json::to_vec(&current).unwrap()).unwrap();
        assert_ne!(
            previous.evidence.values().next().unwrap().sources[0].bbox,
            current.evidence.values().next().unwrap().sources[0].bbox
        );
        assert_eq!(
            fingerprint(&previous).unwrap(),
            fingerprint(&current).unwrap()
        );
        let mut adopted = current.clone();
        let status = run_index_with_resolver(
            &original,
            &mut adopted,
            &dir.path().join("worker.py"),
            &dir.path().join("model"),
            |_| {},
            |_, d| Ok(Some(d.revision.clone())),
        )
        .unwrap();
        assert_eq!(status.reused, 1);
        assert_eq!(status.completed, 0);
        assert_eq!(adopted.entities.len(), 2);
        assert_eq!(
            persistence::list::<Job>(&original, RecordKind::Job).unwrap()[0]
                .attempts
                .len(),
            1
        );
    }
    assert_eq!(ledger, jobs::ledger(&original).unwrap().unwrap());

    let directory = tempfile::tempdir().unwrap();
    let resumed = Store::open(&directory.path().join("work")).unwrap();
    resumed.write(|tx| {
        jobs::freeze(tx, EffortPolicy::freeze(40, BTreeSet::new()))?;
        tx.set("fresh_pipeline", &json!({"inference_digest":complete.input.worker_version,"model_digest":complete.input.model_version}).to_string())
    }).unwrap();
    let running = jobs::reserve(&resumed, complete.input.clone(), false, 1).unwrap();
    jobs::save_prepared(&resumed, &running.id, complete.prepared.clone().unwrap()).unwrap();
    jobs::record_response(
        &resumed,
        &running.id,
        complete.attempts[0].raw_response.clone().unwrap(),
    )
    .unwrap();
    jobs::recover(&resumed).unwrap();
    let status = run_index_with_resolver(
        &resumed,
        &mut current,
        &directory.path().join("absent-worker"),
        &directory.path().join("absent-model"),
        |_| {},
        |_, d| Ok(Some(d.revision.clone())),
    )
    .unwrap();
    assert_eq!(status.reused, 1);
    assert_eq!(status.completed, 0);
    assert_eq!(current.entities.len(), 2);
    let replayed = jobs::load(&resumed, &running.id).unwrap().unwrap();
    assert_eq!(replayed.status, JobStatus::Success);
    assert_eq!(replayed.attempts.len(), 1);
    assert_eq!(replayed.attempts[0].charged_ms, 360_000);

    let mut changed = index_with_region(text, Some([5.904_683_541_031_949e-251, 0.3, 0.2, 0.2]));
    assert_eq!(apply_saved(&original, &mut changed).unwrap(), 0);
    assert!(changed.entities.is_empty());
    assert_eq!(ledger, jobs::ledger(&original).unwrap().unwrap());
}

#[test]
fn stale_or_oversized_enrichment_preserves_literals_without_adopting_people() {
    for (scenario, stale) in [("oversize", false), ("success", true)] {
        let (_dir, store, index, status) = run_mock(scenario, stale);
        assert_eq!(status.completed, 0);
        assert_eq!(status.failed, 1);
        assert!(index.entities.is_empty());
        assert_eq!(index.evidence.len(), 1);
        let jobs: Vec<Job> = persistence::list(&store, RecordKind::Job).unwrap();
        assert_eq!(
            jobs[0].status,
            if stale {
                JobStatus::Inapplicable
            } else {
                JobStatus::Failed
            }
        );
        assert_eq!(jobs[0].attempts.len(), 1);
    }
}

#[test]
fn recorded_enrichment_replays_without_provider_and_preserves_crash_charge() {
    let (_original_dir, original, _, _) = run_mock("success", false);
    let complete: Job = persistence::list::<Job>(&original, RecordKind::Job)
        .unwrap()
        .remove(0);
    for stale in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(&directory.path().join("work")).unwrap();
        store.write(|tx| {
            jobs::freeze(tx, EffortPolicy::freeze(40, BTreeSet::new()))?;
            tx.set("fresh_pipeline", &json!({"inference_digest":complete.input.worker_version,"model_digest":complete.input.model_version}).to_string())
        }).unwrap();
        let job = jobs::reserve(&store, complete.input.clone(), false, 1).unwrap();
        jobs::save_prepared(&store, &job.id, complete.prepared.clone().unwrap()).unwrap();
        jobs::record_response(
            &store,
            &job.id,
            complete.attempts[0].raw_response.clone().unwrap(),
        )
        .unwrap();
        jobs::recover(&store).unwrap();
        let mut index = index("Riley Park's father is Morgan Park.");
        let result = run_index_with_resolver(
            &store,
            &mut index,
            &directory.path().join("absent-worker"),
            &directory.path().join("absent-model"),
            |_| {},
            |_, d| Ok((!stale).then(|| d.revision.clone())),
        )
        .unwrap();
        let job = jobs::load(&store, &job.id).unwrap().unwrap();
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
        assert_eq!(index.entities.len(), if stale { 0 } else { 2 });
    }
}

#[test]
#[ignore = "requires explicitly prepared baseline weights and Metal access"]
fn real_baseline_enrichment_contract_and_maximum_output_token_examples() {
    use std::{path::PathBuf, time::Duration};
    let inference =
        PathBuf::from(std::env::var_os("ATLAS_COMPARISON_INFERENCE").expect("Set inference path"));
    let model = PathBuf::from(std::env::var_os("ATLAS_COMPARISON_MODEL").expect("Set model path"));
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
    let mut ix = index("Riley Park's father is Morgan Park.");
    let status = run_index_with_resolver(
        &store,
        &mut ix,
        &inference,
        &model,
        |p| eprintln!("{}", serde_json::to_string(&p).unwrap()),
        |_, d| Ok(Some(d.revision.clone())),
    )
    .unwrap();
    let jobs: Vec<Job> = persistence::list(&store, RecordKind::Job).unwrap();
    let mut report = json!({"scope":"fictional contract mechanics; not accuracy evaluation","model_digest":model_pin,"worker_digest":worker_pin,"status":status,"jobs":jobs,"ledger":jobs::ledger(&store).unwrap()});
    // Full canonical examples at item/ref bounds, measured with a deliberately
    // extra chat/schema wrapper. This is a conservative concrete-fit check.
    let comparison = json!({"analysis_review":{"observed_pattern":"The supplied sources describe recurring shared activity during the recorded period.","ordinary_explanation":"A shared task can account for the interaction without establishing a durable personal role.","relationship_fit":"nondiscriminating"},"assessments":(1..=8).map(|i|json!({"candidate":format!("C{i}"),"assessment":"contradicted","support":["E10","E11","E12"],"opposition":["E13","E14","E15"]})).collect::<Vec<_>>(),"discriminating_question":"professional_or_social","preferred_candidate":"none","analysis_summary":"Fictional bounded evidence summary"});
    let mut mentions = vec![];
    for i in 0..4 {
        mentions.push(json!({"id":format!("M{}",i+1),"kind":"person","field":null,"subject":null,"document_role":"named_person","span":"S16","start":1000000+i,"end":1000001+i,"quote":char::from(b'A'+i as u8).to_string()}));
        mentions.push(json!({"id":format!("M{}",i+5),"kind":"field","field":"anniversary_celebration","subject":format!("M{}",i+1),"document_role":"holder","span":"S16","start":1000000+i,"end":1000010+i,"quote":"2020-01-01"}));
    }
    let enrichment = json!({"mentions":mentions,"statements":(0..8).map(|i|json!({"predicate":"colleague_of","subject":"M1","object":"M2","speaker":null,"polarity":"positive","span":"S16","start":1000000+i,"end":1000022+i,"quote":"A and B are colleagues"})).collect::<Vec<_>>(),"dates":(5..=8).map(|i|json!({"mention":format!("M{i}"),"role":"anniversary_celebration"})).collect::<Vec<_>>(),"normalizations":(1..=4).map(|i|json!({"mention":format!("M{i}"),"kind":"name"})).collect::<Vec<_>>()});
    let mut unicode = enrichment.clone();
    for (i, name) in ["अ", "ब", "स", "द"].iter().enumerate() {
        unicode["mentions"][i * 2]["quote"] = json!(name);
    }
    for (i, statement) in unicode["statements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        statement["quote"] = json!(format!(
            "अ और ब सहकर्मी नहीं हैं।{}",
            "।".repeat(if i < 4 { 2 } else { 3 })
        ));
        statement["polarity"] = json!("negative");
    }
    let quoted: usize = unicode["mentions"]
        .as_array()
        .unwrap()
        .iter()
        .chain(unicode["statements"].as_array().unwrap())
        .map(|r| r["quote"].as_str().unwrap().chars().count())
        .sum();
    assert_eq!(quoted, 256);
    let mut worker = library_atlas::worker::Worker::start_bounded(
        &inference,
        &["--model".into(), model.to_string_lossy().into_owned()],
        Duration::from_secs(240),
    )
    .unwrap();
    let requests = [
        ("comparison", comparison, 900),
        ("enrichment", enrichment, 1400),
        ("enrichment_hindi_256_chars", unicode, 1400),
    ];
    let measure=worker.request_bounded(&json!({"measure":requests.iter().map(|(id,body,_)|json!({"id":id,"prompt":body.to_string(),"schema":"{\"type\":\"object\",\"properties\":{}}","max_tokens":64})).collect::<Vec<_>>()}),Duration::from_secs(60)).unwrap();
    report["maximum_output_examples_wrapped_token_measurements"] = measure.clone();
    if let Some(path) = std::env::var_os("ATLAS_COMPARISON_REPORT") {
        let path = PathBuf::from(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    eprintln!(
        "{}",
        json!({"status":status,"maximum_examples":measure,"charged_ms":report["ledger"]["text_charged_ms"]})
    );
    assert_eq!(status.completed, 1);
    assert!(ix.entities.len() >= 2);
    assert!(ix.evidence.values().any(|r| matches!(
        r.feature,
        EvidenceFeature::Statement {
            predicate: Predicate::ParentOf,
            ..
        }
    )));
    for (i, (_, _, limit)) in requests.iter().enumerate() {
        assert!(
            measure["measurements"][i]["input_tokens"].as_u64().unwrap() <= *limit,
            "{measure}"
        );
    }
}

fn snippet_index(spans: &[&str]) -> EvidenceIndex {
    let mut result = index(spans[0]);
    result.evidence.clear();
    for (i, text) in spans.iter().enumerate() {
        let mut row = index(text).evidence.into_values().next().unwrap();
        row.id.clear();
        row.feature = EvidenceFeature::SourceText {
            literal: (*text).into(),
            source_kind: "ocr".into(),
        };
        row.transcription = TranscriptionQuality::SupportedOcr;
        row.sources[0].region_id = Some(format!("T{}", i + 1));
        result.insert(row).unwrap();
    }
    result
}

#[test]
fn non_person_snippets_accept_empty_or_entity_only_and_reject_role_placeholders() {
    let empty = json!({"mentions":[],"statements":[],"dates":[],"normalizations":[]});
    let packet = packets(&snippet_index(&["West Pavilion"])).remove(0);
    assert!(validate(&packet, &empty).is_ok());
    let mut entity = json!({"mentions":[mention("M1","place",None,None,"West Pavilion","West Pavilion")],"statements":[],"dates":[],"normalizations":[{"mention":"M1","kind":"place"}]});
    entity["mentions"][0]["document_role"] = json!("unknown");
    assert!(validate(&packet, &entity).is_ok());
    entity["statements"] = json!([{"subject":"M1","object":null,"predicate":"works_at_site","speaker":null,"polarity":"neutral","span":"S1","start":0,"end":13,"quote":"West Pavilion"}]);
    assert!(validate(&packet, &entity).is_err());
    entity["mentions"] = json!([]);
    assert!(validate(&packet, &entity).is_err());
    let booking = packets(&snippet_index(&[
        "CourtBook",
        "Forwarded booking confirmation",
        "Tennis court reserved for 25 April",
        "Venue: Eastside Sports Hall",
    ]))
    .remove(0);
    assert!(validate(&booking, &empty).is_ok());
    let request = request_for(&booking, "test", true);
    let schema: Value = serde_json::from_str(request["schema"].as_str().unwrap()).unwrap();
    assert_eq!(
        schema["properties"]["statements"]["items"]["properties"]["polarity"]["enum"],
        json!(["positive", "negative"])
    );
    assert!(
        request["prompt"]
            .as_str()
            .unwrap()
            .contains("statements MUST be []")
    );
}

#[test]
fn legacy_success_without_new_marker_is_reused_and_terminal_work_is_not_reset() {
    let (directory, store, mut index, status) = run_mock("legacy", false);
    assert_eq!(status.completed, 1);
    let before = jobs::ledger(&store).unwrap().unwrap();
    let old_jobs: Vec<Job> = persistence::list(&store, RecordKind::Job).unwrap();
    assert_eq!(old_jobs[0].input.prompt_version, policy::ENRICHMENT);
    store
        .write(|tx| {
            tx.execute(
                "DELETE FROM state WHERE key='dossier_enrichment_contract'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(contract(&store).unwrap(), policy::ENRICHMENT);
    fs::remove_file(directory.path().join("worker.py")).unwrap();
    let status = run_index_with_resolver(
        &store,
        &mut index,
        &directory.path().join("worker.py"),
        &directory.path().join("model"),
        |_| {},
        |_, d| Ok(Some(d.revision.clone())),
    )
    .unwrap();
    assert_eq!(status.reused, 1);
    assert_eq!(status.completed, 0);
    assert_eq!(before, jobs::ledger(&store).unwrap().unwrap());
    assert_eq!(
        old_jobs,
        persistence::list::<Job>(&store, RecordKind::Job).unwrap()
    );
}

#[test]
#[ignore = "requires explicitly prepared local baseline and Metal; fictional packaged failure reproductions"]
fn real_baseline_source_snippets_under_current_contract() {
    use std::path::PathBuf;
    let worker = PathBuf::from(std::env::var_os("ATLAS_COMPARISON_INFERENCE").expect("Set worker"));
    let model = PathBuf::from(std::env::var_os("ATLAS_COMPARISON_MODEL").expect("Set model"));
    let model_pin = digest(
        &serde_json::to_vec(&library_atlas::visual::fingerprint_model(&model).unwrap()).unwrap(),
    );
    let worker_pin = digest(&fs::read(&worker).unwrap());
    let cases = [
        ("venue", vec!["West Pavilion"]),
        (
            "booking",
            vec![
                "CourtBook",
                "Forwarded booking confirmation",
                "Tennis court reserved for 25 April",
                "Venue: Eastside Sports Hall",
            ],
        ),
        ("court", vec!["Juniper Court"]),
        ("named_parent", vec!["Riley Park's father is Morgan Park."]),
        (
            "negated_parent",
            vec!["Elena Reed is not Mateo Reed's parent."],
        ),
        ("inverse_child", vec!["Noah Finch is Mira Finch's son."]),
    ];
    let mut reports = vec![];
    for (name, spans) in cases {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        store
            .write(|tx| {
                jobs::freeze(tx, EffortPolicy::freeze(40, BTreeSet::new()))?;
                tx.set(
                    "fresh_pipeline",
                    &json!({"model_digest":model_pin,"inference_digest":worker_pin}).to_string(),
                )
            })
            .unwrap();
        let mut index = snippet_index(&spans);
        let status = run_index_with_resolver(
            &store,
            &mut index,
            &worker,
            &model,
            |p| eprintln!("{}", serde_json::to_string(&p).unwrap()),
            |_, d| Ok(Some(d.revision.clone())),
        )
        .unwrap();
        let jobs: Vec<Job> = persistence::list(&store, RecordKind::Job).unwrap();
        let expected = match name {
            "named_parent" => {
                json!({"predicate":"parent_of","subject":"Morgan Park","object":"Riley Park","polarity":"positive"})
            }
            "negated_parent" => {
                json!({"predicate":"parent_of","subject":"Elena Reed","object":"Mateo Reed","polarity":"negative"})
            }
            "inverse_child" => {
                json!({"predicate":"parent_of","subject":"Mira Finch","object":"Noah Finch","polarity":"positive"})
            }
            _ => Value::Null,
        };
        let statements:Vec<_>=index.evidence.values().filter_map(|r| if let EvidenceFeature::Statement{predicate,subject,object:Some(object),polarity,..}=&r.feature {
            Some(json!({"predicate":predicate,"subject":index.entities[&subject.id].display_label,"object":index.entities[&object.id].display_label,"polarity":polarity}))
        }else{None}).collect();
        reports.push(json!({"case":name,"status":status,"jobs":jobs,"ledger":jobs::ledger(&store).unwrap(),"entity_count":index.entities.len(),"statement_count":statements.len(),"statements":statements,"expected_statement":expected}));
        if let Some(path) = std::env::var_os("ATLAS_COMPARISON_REPORT") {
            let path = PathBuf::from(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path,serde_json::to_vec_pretty(&json!({"scope":"bounded corrective contract on fictional packaged source snippets and named controls; no representative quality claim","contract":CURRENT_CONTRACT,"worker_digest":worker_pin,"model_digest":model_pin,"cases":reports})).unwrap()).unwrap();
        }
    }
    eprintln!(
        "{}",
        json!({"cases":reports.iter().map(|r|json!({"case":r["case"],"status":r["status"],"charged_ms":r["ledger"]["text_charged_ms"]})).collect::<Vec<_>>()})
    );
    for case in &reports {
        assert_eq!(case["status"]["completed"], 1, "{case}");
        if case["expected_statement"].is_null() {
            assert_eq!(case["statement_count"], 0, "{case}");
        } else {
            assert_eq!(case["statement_count"], 1, "{case}");
            assert_eq!(case["statements"][0], case["expected_statement"], "{case}");
        }
    }
}

#[test]
fn legacy_terminal_failure_does_not_receive_a_v2_job_or_new_retry() {
    let (directory, store, mut index, status) = run_mock("legacy_failed", false);
    assert_eq!(status.failed, 1);
    let before = jobs::ledger(&store).unwrap().unwrap();
    let old_jobs: Vec<Job> = persistence::list(&store, RecordKind::Job).unwrap();
    assert_eq!(old_jobs[0].attempts.len(), 2);
    assert_eq!(old_jobs[0].status, JobStatus::Failed);
    store
        .write(|tx| {
            tx.execute(
                "DELETE FROM state WHERE key='dossier_enrichment_contract'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let status = run_index_with_resolver(
        &store,
        &mut index,
        &directory.path().join("worker.py"),
        &directory.path().join("model"),
        |_| {},
        |_, d| Ok(Some(d.revision.clone())),
    )
    .unwrap();
    assert_eq!(status.completed, 0);
    assert_eq!(status.deferred, 1);
    assert_eq!(before, jobs::ledger(&store).unwrap().unwrap());
    assert_eq!(
        old_jobs,
        persistence::list::<Job>(&store, RecordKind::Job).unwrap()
    );
    assert_eq!(contract(&store).unwrap(), policy::ENRICHMENT);
}

#[test]
fn relationships_are_read_in_many_languages_and_denials_never_count() {
    // Fictional people. (sentence, predicate, first mention, second mention)
    let a = "Ana Lima";
    let b = "João Lima";
    let accepted = [
        (
            format!("{a} é casada com {b}, ou seja, {b} é marido dela."),
            "spouse_of",
        ),
        (format!("{a} und {b} sind Geschwister."), "sibling_of"),
        (format!("{a} est une amie de {b}."), "friend_of"),
        (
            format!("{a} es colega de {b} en la oficina."),
            "colleague_of",
        ),
        (format!("{a} ist die Mutter von {b}."), "relative_of"),
        (format!("{a}と{b}は同僚です。"), "colleague_of"),
        (format!("{a}은 {b}의 친구입니다."), "friend_of"),
        (format!("{a} — сестра {b}."), "sibling_of"),
        (format!("Nome: {b}\nNome da mãe: {a}"), "parent_of"),
    ];
    let rejected = [
        // Denials, questions and hearsay, and a directed parent edge from
        // free text, which names no direction any parser could check.
        (format!("{a} não é irmã de {b}."), "sibling_of"),
        (
            format!("{a} ist nicht die Schwester von {b}."),
            "sibling_of",
        ),
        (format!("¿Es {a} la hermana de {b}?"), "sibling_of"),
        (format!("Dicen que {a} es la esposa de {b}."), "spouse_of"),
        (format!("{a} ist die Mutter von {b}."), "parent_of"),
        // No relationship word at all.
        (format!("{a} und {b} waren im Urlaub."), "friend_of"),
    ];
    for (cases, ok) in [(&accepted[..], true), (&rejected[..], false)] {
        for (text, predicate) in cases {
            let packet = packets(&index(text)).remove(0);
            let value = json!({"mentions":[mention("M1","person",None,None,a,text),mention("M2","person",None,None,b,text)],
                "statements":[{"predicate":predicate,"subject":"M1","object":"M2","speaker":null,"polarity":"positive","span":"S1","start":0,"end":text.len(),"quote":text}],"dates":[],"normalizations":[]});
            assert_eq!(validate(&packet, &value).is_ok(), ok, "{predicate}: {text}");
        }
    }
}

/// Whether a positive statement between the two fictional mentions validates.
fn world_relation_accepted(text: &str, a: &str, b: &str, predicate: &str) -> bool {
    let packet = packets(&index(text)).remove(0);
    let value = json!({"mentions":[mention("M1","person",None,None,a,text),mention("M2","person",None,None,b,text)],
        "statements":[{"predicate":predicate,"subject":"M1","object":"M2","speaker":null,"polarity":"positive","span":"S1","start":0,"end":text.len(),"quote":text}],"dates":[],"normalizations":[]});
    validate(&packet, &value).is_ok()
}

#[test]
fn relationship_words_must_belong_to_the_named_pair_and_false_friends_never_count() {
    // Fictional people.
    let a = "Ana Lima";
    let b = "Bea Souza";
    let rejected = [
        // The word describes a third person.
        (
            format!("{a} und {b} besuchten Carlas Bruder."),
            "sibling_of",
        ),
        // Ordinary words that only look like relationship words.
        (format!("{a} and {b} look familiar."), "relative_of"),
        (format!("{a} e {b} prima erano a casa."), "relative_of"),
        (format!("{a} ve {b} hala burada."), "relative_of"),
        (format!("{a} ve {b} sevgili dostlar."), "partner_of"),
        (format!("{a} és {b}, ami szép."), "friend_of"),
        (format!("{a} dan {b}, mari makan."), "spouse_of"),
        (format!("{a} dan {b}, saudara harus datang."), "sibling_of"),
        (format!("Ibu {a} dan {b}."), "relative_of"),
        (format!("{a}と{b}は大丈夫です。"), "spouse_of"),
        (format!("{a}와 {b}는 딸기를 좋아해요."), "relative_of"),
        (format!("{a} и {b} любят друг друга."), "friend_of"),
    ];
    for (text, predicate) in &rejected {
        assert!(
            !world_relation_accepted(text, a, b, predicate),
            "{predicate}: {text}"
        );
    }
    let accepted = [
        (format!("{a} es la hermana de {b}."), "sibling_of"),
        (format!("{a}是{b}的丈夫。"), "spouse_of"),
        (format!("{a}는 {b}의 딸입니다."), "relative_of"),
    ];
    for (text, predicate) in &accepted {
        assert!(
            world_relation_accepted(text, a, b, predicate),
            "{predicate}: {text}"
        );
    }
}

#[test]
fn a_surname_label_never_names_the_child_of_a_labelled_parent() {
    // Fictional people.
    let parent = "Ana Lima";
    for label in [
        "Surname",
        "Apellidos",
        "Apellido",
        "Cognome",
        "Nom de famille",
        "Nachname",
        "Soyadı",
        "Фамилия",
    ] {
        let text = format!("{label}: Souza\nNombre de la madre: {parent}");
        assert!(
            !world_relation_accepted(&text, parent, "Souza", "parent_of"),
            "{text}"
        );
    }
    let text = format!("Nombre: Bea Souza\nNombre de la madre: {parent}");
    assert!(world_relation_accepted(
        &text,
        parent,
        "Bea Souza",
        "parent_of"
    ));
}
