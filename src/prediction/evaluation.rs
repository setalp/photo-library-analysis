//! Annotation-blind evaluation projection. This adapter replays a saved evidence
//! boundary; it never pretends replay latency is full-pipeline or model latency.
use super::{index::EvidenceIndex, *};
use crate::{
    model::{Asset, Metadata, digest},
    store::{Store, atomic_write},
};
use anyhow::{Result, ensure};
use clap::{Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

pub const VERSION: &str = "atlas-evidence-adapter-v1";
fn source_hash(id: &str) -> String {
    id.strip_prefix('A')
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or(id)
        .to_owned()
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Ablation {
    Baseline,
    ModelOnly,
    ReasoningOnly,
    DiscoveryOnly,
    Combined,
    AnimalEvidence,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Components {
    pub comparison: bool,
    pub enrichment: bool,
    pub discovery: bool,
    pub animal_identity: bool,
}
impl Components {
    fn for_ablation(ablation: Ablation) -> Self {
        let reasoning = matches!(
            ablation,
            Ablation::ReasoningOnly | Ablation::Combined | Ablation::AnimalEvidence
        );
        Self {
            comparison: reasoning,
            enrichment: reasoning,
            discovery: matches!(
                ablation,
                Ablation::DiscoveryOnly | Ablation::Combined | Ablation::AnimalEvidence
            ),
            animal_identity: matches!(ablation, Ablation::AnimalEvidence),
        }
    }
}
pub fn components(store: &Store) -> Result<Components> {
    if let Some(value) = store.get_json::<Value>("evaluation_components")? {
        let fields: Components = serde_json::from_value(value["components"].clone())?;
        ensure!(
            value["schema_version"] == "evaluation-components-v1"
                && value["reference"] == "current_rules"
                && value["revision"]
                    == fingerprint(&(&value["request_sha256"], &value["ablation"], &fields))?,
            "Invalid pinned evaluation component policy"
        );
        return Ok(fields);
    }
    Ok(Components {
        comparison: true,
        enrichment: true,
        discovery: true,
        animal_identity: true,
    })
}
#[derive(Debug, Subcommand)]
pub enum EvaluationCommand {
    /// Freeze explicit evaluation component switches before an isolated pipeline run.
    PrepareEvaluationRun {
        request: PathBuf,
        #[arg(long, value_enum)]
        ablation: Ablation,
    },
    /// Execute bounded comparisons on a frozen evidence boundary in an isolated work directory.
    RunEvaluationReasoning {
        request: PathBuf,
        #[arg(long)]
        fixed_evidence: PathBuf,
        #[arg(long)]
        fixed_evidence_sha256: String,
        #[arg(long)]
        inference_worker: PathBuf,
        #[arg(long)]
        model: PathBuf,
        #[arg(long, value_enum, default_value = "reasoning-only")]
        ablation: Ablation,
    },
    /// Project a pinned saved evidence boundary; no inference or annotation input.
    EvaluateDossier {
        request: PathBuf,
        #[arg(long)]
        fixed_evidence: Option<PathBuf>,
        #[arg(long, requires = "fixed_evidence")]
        fixed_evidence_sha256: Option<String>,
        #[arg(long, value_enum, default_value = "baseline")]
        ablation: Ablation,
    },
    /// Export verified current observations/occurrences for fixed-evidence studies.
    ExportEvaluationEvidence { output: PathBuf },
    /// Write authored fictional mechanics inputs, never a representative dataset.
    EvaluationFixture { output: PathBuf },
}
impl EvaluationCommand {
    pub fn read_only(&self) -> bool {
        !matches!(
            self,
            Self::EvaluationFixture { .. }
                | Self::RunEvaluationReasoning { .. }
                | Self::PrepareEvaluationRun { .. }
        )
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeOccurrence {
    pub source_sha256: String,
    pub region: [f64; 4],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedEvidence {
    pub schema_version: String,
    pub data_class: String,
    pub model_version: String,
    pub index: EvidenceIndex,
    pub source_hashes: BTreeMap<String, String>,
    pub occurrences: BTreeMap<String, Vec<RuntimeOccurrence>>,
    #[serde(default)]
    pub geographic_values: BTreeMap<String, Value>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    sha256: String,
    path: String,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema_version: String,
    library_id: String,
    local_root: PathBuf,
    sources: Vec<Source>,
    selected_inputs: Vec<String>,
    experiment: Value,
    #[serde(default)]
    adapter_arguments_sha256: Option<String>,
}

fn source_identity(
    entity: &DossierEntity,
    index: &EvidenceIndex,
    hashes: &BTreeMap<String, String>,
) -> Result<Option<String>> {
    let mut anchors = BTreeSet::new();
    for row in index.evidence.values() {
        if let EvidenceFeature::Context {
            feature: ContextFeature::GeographicRecurrence,
            subjects,
            polarity: Polarity::Positive,
        } = &row.feature
            && entity.subject.kind == SubjectKind::Place
            && subjects.contains(&entity.subject)
        {
            for source in &row.root_sources {
                if let Some(hash) = hashes.get(source)
                    && let Some(coordinate) = index
                        .sources
                        .get(source)
                        .and_then(|asset| asset.gps.filter(|_| !asset.gps_conflict))
                {
                    anchors.insert(fingerprint(&("source-coordinate-v1", hash, coordinate))?);
                }
            }
        }
        let literal = match &row.feature {
            EvidenceFeature::LiteralField {
                field,
                literal,
                subject,
                ..
            } if *subject == entity.subject && field == "name" => Some(literal),
            _ if entity.source_subject_links.iter().any(|d| d.id == row.id) => match &row.feature {
                EvidenceFeature::LiteralField { literal, .. } => Some(literal),
                _ => None,
            },
            _ => None,
        };
        if let Some(literal) = literal {
            for region in &row.sources {
                if let Some(hash) = hashes.get(&region.source_id) {
                    anchors.insert(fingerprint(&(
                        hash,
                        &region.region_id,
                        &region.utf8_span,
                        literal,
                    ))?);
                }
            }
        }
    }
    if anchors.is_empty() {
        return Ok(None);
    }
    Ok(Some(fingerprint(&(
        "source-identity-v1",
        entity.subject.kind,
        anchors,
    ))?))
}
fn date_period(date: &DateValue) -> Value {
    match date {
        DateValue::Day {
            year, month, day, ..
        } => {
            json!({"precision":"day","start":format!("{year:04}-{month:02}-{day:02}"),"end":format!("{year:04}-{month:02}-{day:02}")})
        }
        DateValue::Month { year, month, .. } => {
            json!({"precision":"month","start":format!("{year:04}-{month:02}"),"end":format!("{year:04}-{month:02}")})
        }
        DateValue::Year { year, .. } => {
            json!({"precision":"year","start":format!("{year:04}"),"end":format!("{year:04}")})
        }
        DateValue::RecurringWindow {
            start,
            end,
            wraps_year,
            calendar,
            ..
        } => {
            json!({"precision":"recurring_window","start":format!("{:02}-{:02}",start.month,start.day),"end":format!("{:02}-{:02}",end.month,end.day),"wraps_year":wraps_year,"calendar":calendar})
        }
        _ => json!({"precision":"unknown","start":null,"end":null}),
    }
}
fn period(value: &Period) -> Value {
    let dates: Vec<_> = [&value.start, &value.end]
        .into_iter()
        .flatten()
        .map(date_period)
        .collect();
    let Some(first) = dates.first() else {
        return json!({"precision":"unknown","start":null,"end":null});
    };
    if dates.iter().any(|v| v["precision"] != first["precision"])
        || first["precision"] == "recurring_window"
    {
        return json!({"precision":"unknown","start":null,"end":null});
    }
    json!({"precision":first["precision"],"start":value.start.as_ref().map(|d|date_period(d)["start"].clone()),"end":value.end.as_ref().map(|d|date_period(d)["end"].clone())})
}
fn domain<'a>(p: &'a Prediction, c: &Candidate) -> &'a str {
    if p.domain == "work_education" {
        if matches!(
            c.predicate,
            Predicate::EnrolledAt | Predicate::Qualification | Predicate::StudiesAtSite
        ) || p.semantic_slot.contains("education")
            || p.semantic_slot == "institution"
        {
            "education"
        } else {
            "employment"
        }
    } else {
        &p.domain
    }
}
fn slot(c: &Candidate, p: &Prediction) -> String {
    if p.domain == "relationships" {
        c.role_group.clone()
    } else {
        p.semantic_slot.clone()
    }
}

pub fn project(
    fixed: &FixedEvidence,
    predictions: &[Prediction],
    library: &str,
    elapsed: f64,
    ablation: Ablation,
) -> Result<Value> {
    let mut entities = vec![];
    for entity in fixed.index.entities.values() {
        let occurrences = fixed
            .occurrences
            .get(&entity.subject.id)
            .cloned()
            .unwrap_or_default();
        for occurrence in &occurrences {
            let [x, y, w, h] = occurrence.region;
            ensure!(
                [x, y, w, h].iter().all(|n| n.is_finite())
                    && x >= 0.
                    && y >= 0.
                    && w > 0.
                    && h > 0.
                    && x + w <= 1.
                    && y + h <= 1.,
                "Invalid runtime occurrence region"
            );
        }
        entities.push(json!({"id":entity.subject.id,"kind":entity.subject.kind,"source_identity":if occurrences.is_empty(){source_identity(entity,&fixed.index,&fixed.source_hashes)?}else{None},"occurrences":occurrences}));
    }
    let mut rows = vec![];
    for p in predictions {
        ensure!(
            !p.derivation
                .dependencies
                .iter()
                .any(|d| d.kind == DependencyKind::UserCorrection),
            "Automatic benchmark cannot include user-corrected answers"
        );
        for (rank, c) in p
            .candidates
            .iter()
            .filter(|c| c.predicate != Predicate::UnresolvedConnection)
            .enumerate()
        {
            let subjects: Vec<_> = std::iter::once(&c.subject)
                .chain(c.object.iter())
                .map(|s| &s.id)
                .collect();
            // Citations are the evidence offered for the claim; opposing rows
            // are not citations and must not count as wrong sources.
            let sources: BTreeSet<_> = c
                .support
                .iter()
                .filter_map(|id| fixed.index.evidence.get(id))
                .flat_map(|r| &r.root_sources)
                .map(|s| {
                    fixed
                        .source_hashes
                        .get(s)
                        .cloned()
                        .unwrap_or_else(|| s.clone())
                })
                .collect();
            let (value, predicted_period) = match &c.value {
                CandidateValue::Date { value } => (Value::Null, date_period(value)),
                CandidateValue::Literal { value, .. } => {
                    (json!(value), period(&p.period.effective))
                }
                _ => (
                    c.object
                        .as_ref()
                        .and_then(|s| fixed.geographic_values.get(&s.id))
                        .cloned()
                        .unwrap_or(Value::Null),
                    period(&p.period.effective),
                ),
            };
            rows.push(json!({"id":c.id,"domain":domain(p,c),"slot":slot(c,p),"subjects":subjects,
                "directed":!matches!(c.predicate,Predicate::PartnerOf|Predicate::SpouseOf|Predicate::SiblingOf|Predicate::RelativeOf|Predicate::FriendOf|Predicate::ColleagueOf|Predicate::SameSubjectAs),
                "predicate":c.predicate,"value":value,"period":predicted_period,"leading":c.leading,"rank":rank+1,"source_sha256s":sources}));
        }
    }
    Ok(
        json!({"library_id":library,"outcome":"complete","publication_revision":fingerprint(&(VERSION,predictions))?,"attempt_outcomes":[],
        "entities":entities,"predictions":rows,"audits":[],"cancellation_resume":null,
        "metrics":{"elapsed_seconds":elapsed,"cold_seconds":null,"warm_seconds":null,"startup_seconds":null,"peak_aggregate_memory_bytes":null,"swap_growth_bytes":null},
        "adapter":{"version":VERSION,"execution_scope":"saved_evidence_replay_no_inference","data_class":fixed.data_class,"ablation":ablation,
            "limitations":["Replay does not measure extraction, discovery, model latency, full-pipeline quality or aggregate application memory","Truth annotations are not adapter inputs"]}}),
    )
}
fn saved(store: &Store) -> Result<FixedEvidence> {
    let plan = store
        .get_json::<Value>("fresh_pipeline")?
        .unwrap_or(Value::Null);
    let model = plan["model_digest"].as_str().unwrap_or("unavailable");
    let (mut index, _, animals) = publication::analytical(store, &[], model)?;
    let geographic = geographic::augment(store, &mut index)?;
    let geographic_values = geographic.sites.iter().filter_map(|site| {
        let coordinate = site.extent.coordinate?;
        Some((site.subject.id.clone(), json!({"latitude_deg":coordinate.latitude_deg,"longitude_deg":coordinate.longitude_deg,
            "granularity":site.resolution.precision,"measured_accuracy_m":site.extent.measured_accuracy_m})))
    }).collect();
    let mut occurrences = BTreeMap::<String, Vec<RuntimeOccurrence>>::new();
    for person in crate::scouting::people(store)? {
        for face in person.faces {
            if let Ok(region) = <[f64; 4]>::try_from(face.box_normalized) {
                occurrences
                    .entry(person.id.clone())
                    .or_default()
                    .push(RuntimeOccurrence {
                        source_sha256: source_hash(&face.asset),
                        region,
                    });
            }
        }
    }
    for animal in animals {
        occurrences.entry(animal.subject.id).or_default().extend(
            animal.occurrences.into_iter().map(|o| RuntimeOccurrence {
                source_sha256: source_hash(&o.source_id),
                region: o.bbox,
            }),
        );
    }
    Ok(FixedEvidence {
        schema_version: VERSION.into(),
        data_class: "private".into(),
        model_version: plan["model_digest"]
            .as_str()
            .unwrap_or("unavailable")
            .into(),
        source_hashes: index
            .sources
            .keys()
            .map(|id| (id.clone(), source_hash(id)))
            .collect(),
        index,
        occurrences,
        geographic_values,
    })
}
fn evaluate(
    store: &Store,
    request: Request,
    mut fixed: FixedEvidence,
    ablation: Ablation,
    replay: bool,
    inference: Option<(&Path, &Path)>,
) -> Result<Value> {
    let started = Instant::now();
    ensure!(
        request.schema_version == "atlas-evaluation-adapter-request-1"
            && fixed.schema_version == VERSION,
        "Unsupported evaluation adapter schema"
    );
    let track = request.experiment["track"].as_str().unwrap_or("");
    ensure!(
        matches!(
            track,
            "fixed_evidence_reasoning" | "fixed_input_extraction" | "full_pipeline"
        ),
        "Unknown evaluation track"
    );
    ensure!(
        replay == (track == "fixed_evidence_reasoning"),
        "Only fixed-evidence reasoning accepts an imported evidence boundary"
    );
    let root = request.local_root.canonicalize()?;
    let mut allowed = BTreeSet::new();
    for source in request.sources {
        let path = root.join(source.path).canonicalize()?;
        ensure!(
            path.starts_with(&root),
            "Evaluation source escapes local root"
        );
        ensure!(
            crate::visual::file_digest(&path)? == source.sha256,
            "Evaluation source bytes changed"
        );
        allowed.insert(source.sha256);
    }
    let selected: BTreeSet<_> = request.selected_inputs.iter().cloned().collect();
    ensure!(
        selected.len() == request.selected_inputs.len() && selected.is_subset(&allowed),
        "Invalid selected evaluation inputs"
    );
    if let Some(hash) = request.adapter_arguments_sha256 {
        ensure!(hash.len() == 64, "Invalid adapter argument pin");
    }
    ensure!(
        fixed.model_version == request.experiment["model_sha256"].as_str().unwrap_or(""),
        "Fixed evidence model pin changed"
    );
    let active = if track == "full_pipeline" {
        &allowed
    } else {
        &selected
    };
    if !replay {
        let inventory = crate::evidence::active_inventory(store)?;
        let inventory_sources: BTreeSet<_> = inventory
            .assets
            .iter()
            .map(|a| source_hash(&a.id))
            .collect();
        ensure!(
            inventory_sources.is_subset(&allowed),
            "Pipeline imported undeclared source bytes"
        );
        if track == "fixed_input_extraction" {
            let sample_path = store.root.join("visual-sample.json");
            let sample: crate::profile::VisualSample =
                serde_json::from_slice(&fs::read(sample_path)?)?;
            let actual: BTreeSet<_> = sample
                .selected
                .iter()
                .map(|s| source_hash(&s.asset))
                .collect();
            ensure!(
                actual == selected && inventory_sources == selected,
                "Fixed-input extraction must process exactly the frozen selected inputs"
            );
        }
    }
    fixed.index.evidence.retain(|_, r| {
        r.root_sources.iter().all(|id| {
            fixed
                .source_hashes
                .get(id)
                .is_some_and(|h| active.contains(h))
        })
    });
    fixed.index.sources.retain(|id, _| {
        fixed
            .source_hashes
            .get(id)
            .is_some_and(|h| active.contains(h))
    });
    for rows in fixed.occurrences.values_mut() {
        rows.retain(|r| active.contains(&r.source_sha256));
    }
    for row in fixed.index.evidence.values() {
        row.validate()?;
    }
    let mut predictions = if replay {
        let mut predictions = domains::derive(&mut fixed.index, &[], &fixed.model_version)?;
        predictions.extend(relationships::derive(
            &mut fixed.index,
            &[],
            &fixed.model_version,
        )?);
        predictions
    } else {
        let (index, predictions, _) = publication::analytical(store, &[], &fixed.model_version)?;
        fixed.index = index;
        predictions
    };
    let mut inference_status = Value::Null;
    if let Some((worker, model)) = inference {
        ensure!(
            track == "fixed_evidence_reasoning",
            "Comparison execution requires fixed evidence"
        );
        let questions: BTreeMap<_, _> = predictions
            .iter()
            .map(|p| Ok((p.id.clone(), comparison::question_revision(p)?)))
            .collect::<Result<_>>()?;
        let pins = comparison::saved_pins(store)?
            .map(|pins| fingerprint(&pins))
            .transpose()?;
        let resolver = |_: &Store, dependency: &Dependency| -> Result<Option<String>> {
            if dependency.id == "comparison-runtime-pins" {
                return Ok(pins.clone());
            }
            Ok(dependency
                .id
                .strip_prefix("comparison-question/")
                .and_then(|id| questions.get(id))
                .cloned())
        };
        jobs::recover(store)?;
        let first = comparison::compare_with_resolver(
            store,
            &fixed.index,
            &mut predictions,
            worker,
            model,
            |_| {},
            resolver,
        )?;
        jobs::checkpoint(
            store,
            "fixed-evaluation-initial",
            &fixed.index.revision,
            true,
            None,
        )?;
        let second = comparison::compare_with_resolver(
            store,
            &fixed.index,
            &mut predictions,
            worker,
            model,
            |_| {},
            resolver,
        )?;
        inference_status = json!({"passes":[first,second]});
    }
    if track == "full_pipeline" || matches!(ablation, Ablation::ReasoningOnly | Ablation::Combined)
    {
        comparison::apply_saved(store, &fixed.index, &mut predictions)?;
        domains::refresh_wording(&fixed.index, &mut predictions);
    }
    // Score what the reader is shown: the published guess passes run here too.
    publication::apply_guesses(store, &fixed.index, &mut predictions)?;
    animal_domain::refresh_wording(&fixed.index, &mut predictions)?;
    // Fixed evidence keeps the selected set identical for every ablation. With
    // no saved changed model/discovery results those variants remain no-ops.
    let mut result = project(
        &fixed,
        &predictions,
        &request.library_id,
        started.elapsed().as_secs_f64(),
        ablation,
    )?;
    result["adapter"]["track"] = json!(track);
    result["adapter"]["components"] = if replay {
        Value::Null
    } else {
        serde_json::to_value(components(store)?)?
    };
    result["adapter"]["reference"] = json!("current_rules");
    if inference.is_some() {
        result["adapter"]["components"] = serde_json::to_value(Components {
            comparison: true,
            enrichment: false,
            discovery: false,
            animal_identity: false,
        })?;
        result["adapter"]["execution_scope"] = json!("fixed_evidence_reasoning_inference");
        result["adapter"]["limitations"] = json!([
            "Fixed verified evidence; no extraction, sampling or discovery improvement is measured",
            "Aggregate app memory and swap require independent measurement"
        ]);
        result["comparison_execution"] = inference_status;
        let saved_jobs = persistence::list::<jobs::Job>(store, persistence::RecordKind::Job)?;
        result["attempt_outcomes"] = serde_json::to_value(saved_jobs)?;
        result["dossier_ledger"] = serde_json::to_value(jobs::ledger(store)?)?;
    }
    if !replay {
        result["adapter"]["execution_scope"] = json!(track);
        result["adapter"]["limitations"] = json!([
            "Aggregate app RSS, swap growth and cancellation/resume acceptance require separate measured probes",
            "Truth annotations are not adapter inputs"
        ]);
        result["extraction"] = serde_json::to_value(&fixed.index.evidence)?;
        result["pipeline"] = store
            .get_json::<Value>("fresh_pipeline")?
            .unwrap_or(Value::Null);
        result["dossier_ledger"] = serde_json::to_value(jobs::ledger(store)?)?;
        let attempts: Vec<_> = persistence::list::<jobs::Job>(store, persistence::RecordKind::Job)?
            .into_iter()
            .flat_map(|j| {
                j.attempts
                    .into_iter()
                    .map(move |a| json!({"job_id":j.id,"task":j.input.task,"attempt":a}))
            })
            .collect();
        result["attempt_outcomes"] = json!(attempts);
        let startup_ms: Option<f64> = store.db.query_row(
            "SELECT sum(elapsed_ms) FROM runtime_ledger WHERE phase LIKE '%startup%'",
            [],
            |row| row.get(0),
        )?;
        result["metrics"]["startup_seconds"] = json!(startup_ms.map(|ms| ms / 1000.));
        if let Ok(publication) = publication::load(store, None) {
            result["publication_revision"] = json!(publication.manifest.publication_id);
        }
    }
    Ok(result)
}
pub fn execute(store: &Store, command: EvaluationCommand) -> Result<Value> {
    match command {
        EvaluationCommand::PrepareEvaluationRun { request, ablation } => {
            let bytes = fs::read(request)?;
            let request: Request = serde_json::from_slice(&bytes)?;
            ensure!(
                request.experiment["ablation"] == serde_json::to_value(ablation)?
                    && matches!(
                        request.experiment["track"].as_str(),
                        Some("full_pipeline" | "fixed_input_extraction")
                    ),
                "Component policy differs from execution experiment"
            );
            let fields = Components::for_ablation(ablation);
            let request_hash = digest(&bytes);
            let ablation = serde_json::to_value(ablation)?;
            let marker = json!({"schema_version":"evaluation-components-v1","reference":"current_rules","request_sha256":request_hash,"ablation":ablation,"components":fields,"revision":fingerprint(&(&json!(request_hash),&ablation,&fields))?});
            let prior = store.get_json::<Value>("evaluation_components")?;
            ensure!(
                prior.as_ref().is_none_or(|p| p == &marker),
                "Evaluation components are frozen for this workspace"
            );
            ensure!(
                prior.is_some()
                    || (store.get("fresh_pipeline")?.is_none()
                        && store.get("inventory")?.is_none()
                        && jobs::ledger(store)?.is_none()),
                "Evaluation component switches require an empty isolated workspace"
            );
            store.write(|tx| tx.set("evaluation_components", &marker.to_string()))?;
            components(store)?;
            Ok(marker)
        }
        EvaluationCommand::RunEvaluationReasoning {
            request,
            fixed_evidence,
            fixed_evidence_sha256,
            inference_worker,
            model,
            ablation,
        } => {
            let request: Request = serde_json::from_slice(&fs::read(request)?)?;
            let bytes = fs::read(fixed_evidence)?;
            ensure!(
                digest(&bytes) == fixed_evidence_sha256,
                "Frozen evidence content pin changed"
            );
            let mut fixed: FixedEvidence = serde_json::from_slice(&bytes)?;
            let evidence_model = fixed.model_version.clone();
            let worker_pin = crate::visual::file_digest(&inference_worker)?;
            let model_pin = digest(&serde_json::to_vec(&crate::visual::fingerprint_model(
                &model,
            )?)?);
            ensure!(
                request.experiment["model_sha256"] == model_pin
                    && request.experiment["worker_sha256"] == worker_pin,
                "Reasoning model/worker differs from experiment pins"
            );
            let total = request.experiment["budget_limits"]["total_timeout_seconds"]
                .as_u64()
                .filter(|n| *n > 0 && *n <= 43200)
                .ok_or_else(|| {
                    anyhow::anyhow!("Reasoning execution needs a frozen total allowance")
                })?;
            let identity = fingerprint(&(
                VERSION,
                &fixed_evidence_sha256,
                &request.experiment,
                &request.selected_inputs,
            ))?;
            let existing = store.get("fixed_evaluation_request")?;
            ensure!(
                existing.is_some()
                    || (store.get("fresh_pipeline")?.is_none()
                        && store.get("inventory")?.is_none()
                        && jobs::ledger(store)?.is_none()),
                "Reasoning experiments require an empty isolated workspace; existing runs are preserved"
            );
            ensure!(
                existing.as_ref().is_none_or(|v| v == &identity),
                "Evaluation workspace belongs to another frozen request"
            );
            let mut policy =
                policy::EffortPolicy::freeze(request.selected_inputs.len(), BTreeSet::new());
            policy.text_runtime_ms = policy.text_runtime_ms.min(total * 1000);
            store.write(|tx| {
                tx.set("fixed_evaluation_request",&identity)?;
                tx.set("fresh_pipeline",&json!({"version":policy::PIPELINE,"model_digest":model_pin,"inference_digest":worker_pin}).to_string())?;
                jobs::freeze(tx,policy).map(|_|())
            })?;
            fixed.model_version = model_pin;
            let mut result = evaluate(
                store,
                request,
                fixed,
                ablation,
                true,
                Some((&inference_worker, &model)),
            )?;
            result["adapter"]["frozen_evidence_model_version"] = json!(evidence_model);
            Ok(result)
        }
        EvaluationCommand::EvaluateDossier {
            request,
            fixed_evidence,
            fixed_evidence_sha256,
            ablation,
        } => {
            let request: Request = serde_json::from_slice(&fs::read(request)?)?;
            let replay = fixed_evidence.is_some();
            let fixed = if let Some(path) = fixed_evidence {
                let bytes = fs::read(path)?;
                ensure!(
                    Some(digest(&bytes)) == fixed_evidence_sha256,
                    "Fixed evidence SHA-256 required and must match"
                );
                serde_json::from_slice(&bytes)?
            } else {
                saved(store)?
            };
            evaluate(store, request, fixed, ablation, replay, None)
        }
        EvaluationCommand::ExportEvaluationEvidence { output } => {
            let fixed = saved(store)?;
            let bytes = serde_json::to_vec_pretty(&fixed)?;
            atomic_write(&output, &bytes)?;
            Ok(json!({"path":output,"sha256":digest(&bytes),"schema_version":VERSION}))
        }
        EvaluationCommand::EvaluationFixture { output } => {
            let bytes = serde_json::to_vec_pretty(&fictional_fixture()?)?;
            atomic_write(&output, &bytes)?;
            Ok(
                json!({"path":output,"sha256":digest(&bytes),"data_class":"fictional","accuracy_evidence":false}),
            )
        }
    }
}
pub fn fictional_fixture() -> Result<FixedEvidence> {
    let mut index = EvidenceIndex {
        scope: None,
        appearances: Default::default(),
        settled_holders: Default::default(),
        schema_version: SCHEMA_VERSION.into(),
        revision: String::new(),
        entities: BTreeMap::new(),
        evidence: BTreeMap::new(),
        sources: BTreeMap::new(),
        providers: BTreeMap::new(),
    };
    let subjects: Vec<_> = (0..2)
        .map(|i| SubjectRef {
            kind: SubjectKind::Person,
            id: format!("runtime-{}", if i == 0 { "a" } else { "b" }),
            generation: "fictional".into(),
            membership_revision: Some("fictional-membership".into()),
        })
        .collect();
    for s in &subjects {
        index.entities.insert(
            s.id.clone(),
            DossierEntity {
                subject: s.clone(),
                entity_revision: "fictional".into(),
                display_label: s.id.clone(),
                aliases: vec![],
                origin: EntityOrigin::FaceCluster,
                owner: false,
                source_subject_links: BTreeSet::new(),
                thumbnail_source: None,
                distinct_days: 3,
                coverage: BTreeMap::new(),
            },
        );
    }
    let mut occurrences = BTreeMap::<String, Vec<RuntimeOccurrence>>::new();
    for i in 0..3 {
        let source = digest(format!("source{i}").as_bytes());
        index.sources.insert(
            source.clone(),
            Asset {
                id: source.clone(),
                kind: "image".into(),
                copies: vec![],
                metadata: Metadata::default(),
                capture_day: Some(format!("2020-0{}-01", i + 1)),
                capture_utc: None,
                date_conflict: false,
                gps: None,
                gps_conflict: false,
                origin: "fictional".into(),
            },
        );
        for (i, s) in subjects.iter().enumerate() {
            occurrences
                .entry(s.id.clone())
                .or_default()
                .push(RuntimeOccurrence {
                    source_sha256: source.clone(),
                    region: if i == 0 {
                        [0., 0., 0.4, 0.4]
                    } else {
                        [0.5, 0.5, 0.4, 0.4]
                    },
                });
        }
        let feature = if i == 0 {
            EvidenceFeature::Statement {
                predicate: Predicate::ParentOf,
                subject: subjects[0].clone(),
                object: Some(subjects[1].clone()),
                polarity: Polarity::Positive,
                literal: "Fictional A is the parent of fictional B".into(),
                speaker: None,
            }
        } else {
            EvidenceFeature::Context {
                feature: if i == 1 {
                    ContextFeature::ProfessionalInteraction
                } else {
                    ContextFeature::Copresence
                },
                subjects: subjects.clone(),
                polarity: Polarity::Positive,
            }
        };
        index.insert(EvidenceRecord {
            id: String::new(),
            feature,
            producer_version: "fictional-mechanics-v1".into(),
            sources: vec![SourceRegion {
                source_id: source.clone(),
                region_id: None,
                bbox: None,
                utf8_span: None,
            }],
            root_sources: BTreeSet::from([source.clone()]),
            copy_units: BTreeSet::from([source.clone()]),
            episode_units: BTreeSet::from([format!("episode-{i}")]),
            dependencies: BTreeSet::new(),
            binding: BindingReliability::SourceBound,
            transcription: TranscriptionQuality::LiteralSource,
            observed: Period::default(),
        })?;
    }
    index.revision = index.analytical_revision()?;
    Ok(FixedEvidence {
        schema_version: VERSION.into(),
        data_class: "fictional".into(),
        model_version: digest(b"fictional"),
        source_hashes: index
            .sources
            .keys()
            .map(|id| (id.clone(), id.clone()))
            .collect(),
        index,
        occurrences,
        geographic_values: BTreeMap::new(),
    })
}
