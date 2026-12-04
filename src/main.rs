use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use library_atlas::{
    evidence, grounding, inventory, profile, reconcile, report, sampling, scouting,
    store::{Store, atomic_write},
    visual,
    worker::Worker,
    workflow,
};
use serde_json::json;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Library Atlas: local photo-library analysis")]
struct Args {
    #[arg(long)]
    work: PathBuf,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Account for every archive member; safely resume the same input set.
    Import {
        archives: Vec<PathBuf>,
        #[arg(long)]
        native_worker: Option<PathBuf>,
        /// Stop at a checkpoint after this many new entries (useful for interruption tests).
        #[arg(long)]
        max_entries: Option<usize>,
    },
    /// Run or resume the complete versioned local pilot, including pre-freeze work.
    RunPilot {
        archives: Vec<PathBuf>,
        #[arg(long)]
        native_worker: PathBuf,
        #[arg(long)]
        inference_worker: PathBuf,
        #[arg(long)]
        model: PathBuf,
        #[arg(long, default_value_t = 1.0)]
        percent: f64,
        #[arg(long)]
        max_seconds: Option<u64>,
        /// Save a checkpoint after this phase (also useful for recovery validation).
        #[arg(long)]
        stop_after: Option<String>,
        /// Confirm the saved review checkpoint and continue to image selection.
        #[arg(long)]
        finish_face_review: bool,
    },
    PilotStatus,
    CompleteBootstrap,
    Status,
    Inventory,
    Profile,
    /// Read current connected claims and their literal document values.
    ConnectedProfile,
    /// Read the published profile's graph, map and timeline from saved evidence.
    PublishedProfile {
        /// Read a specific saved publication instead of the latest one.
        #[arg(long)]
        publication_id: Option<String>,
    },
    /// Extract explicit facts from relevant saved OCR with separately bounded local inference.
    BuildConnectedProfile {
        #[arg(long)]
        inference_worker: PathBuf,
        #[arg(long)]
        model: PathBuf,
    },
    /// Publish the local reader edition, preserving previous versions.
    ExportConnectedProfile,
    /// Preview a separately bounded pass for missing people and scene context.
    PreviewContextDiscovery,
    /// Read the resumable connected-profile workflow checkpoint.
    WorkflowStatus,
    /// Finish context discovery, saved document facts, and the connected report.
    FinishRun {
        #[arg(long)]
        native_worker: PathBuf,
        #[arg(long)]
        inference_worker: PathBuf,
        #[arg(long)]
        model: PathBuf,
    },
    /// Run/resume the frozen targeted pass; original sample and budgets stay fixed.
    DiscoverContext {
        #[arg(long)]
        native_worker: PathBuf,
        #[arg(long)]
        inference_worker: PathBuf,
        #[arg(long)]
        model: PathBuf,
    },
    /// Confirm, correct, reject, link a document subject, or undo a personal-profile edit.
    ReviewProfile {
        action: String,
        #[arg(long)]
        json: String,
    },
    Freeze,
    SampleStatus,
    /// Increase the frozen sample, retaining earlier selections and completed work.
    Expand {
        #[arg(long)]
        percent: f64,
        #[arg(long)]
        preview: bool,
    },
    /// Observe the frozen sample locally. Acceptance-quality gates remain open.
    Enrich {
        #[arg(long)]
        native_worker: PathBuf,
        #[arg(long)]
        inference_worker: PathBuf,
        #[arg(long)]
        model: PathBuf,
        /// Visual development runs default to 360 minutes; resumes retain their frozen budget.
        #[arg(long)]
        max_seconds: Option<u64>,
        /// Lower execution width within the frozen maximum; keeps all budgets/history.
        #[arg(long)]
        batch_width: Option<usize>,
        #[arg(long)]
        development: bool,
    },
    VisualStatus,
    /// Explicit one-time development completion allowance; original budgets stay recorded.
    ExtendCompletion {
        #[arg(long)]
        reason: String,
        #[arg(long)]
        development: bool,
    },
    /// Record a longer bounded findings allowance after image observations finish.
    ExtendFindings {
        #[arg(long)]
        reason: String,
        #[arg(long)]
        development: bool,
    },
    /// Preview balanced text-only synthesis packets without changing the run.
    PreviewSynthesis,
    /// Reconcile fixed source packets locally within a separate request/time budget.
    Reconcile {
        #[arg(long)]
        inference_worker: PathBuf,
        #[arg(long)]
        model: PathBuf,
        #[arg(long)]
        development: bool,
        #[arg(long)]
        refresh: bool,
    },
    /// Exclude a source from reports and every derived active aggregate.
    Exclude {
        asset: String,
        #[arg(long)]
        restore: bool,
        #[arg(long, default_value = "participant exclusion")]
        reason: String,
    },
    /// Record a supported capture or documentary-copy link without deleting facts.
    LinkSources {
        left: String,
        right: String,
        #[arg(long)]
        kind: String,
        #[arg(long)]
        basis: String,
        #[arg(long)]
        confirmed: bool,
    },
    Inspect {
        asset: String,
    },
    ValidateObservation {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        context: PathBuf,
    },
    /// Inspect the exact observation prompt/schema used by the engine.
    ObservationContract {
        #[arg(long, required_unless_present = "asset", conflicts_with = "asset")]
        context: Option<PathBuf>,
        #[arg(long)]
        asset: Option<String>,
    },
    /// Check a bounded set of uncertain OCR crops inside the frozen sample.
    VerifyText {
        #[arg(long)]
        native_worker: PathBuf,
    },
    Scout {
        #[arg(long)]
        native_worker: PathBuf,
    },
    People,
    /// Preview conservative regrouping of visible people; feedback auto_group applies it.
    RefinePeople,
    /// Suggest visually similar groups for participant review; no automatic merge.
    SuggestPeople {
        person: String,
    },
    Undo,
    Feedback {
        action: String,
        #[arg(long)]
        json: String,
    },
    Evidence {
        #[arg(long, default_value = "ocr")]
        stage: String,
    },
    Report {
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Freeze deterministic discovery pools. This does not invoke image inference.
    Candidates {
        #[arg(long, default_value_t = 1.0)]
        percent: f64,
        #[arg(long, default_value = "atlas-1")]
        seed: String,
        #[arg(long, default_value_t = 2)]
        face_multiplier: usize,
        #[arg(long, default_value_t = 2)]
        ocr_multiplier: usize,
    },
    /// Recover a source by stable asset ID, validating its content hash.
    Extract {
        asset: String,
        #[arg(long)]
        output: PathBuf,
    },
}

fn run() -> Result<()> {
    let args = Args::parse();
    let read = matches!(
        &args.command,
        Action::Status
            | Action::PilotStatus
            | Action::PreviewSynthesis
            | Action::Inventory
            | Action::Profile
            | Action::ConnectedProfile
            | Action::PublishedProfile { .. }
            | Action::PreviewContextDiscovery
            | Action::WorkflowStatus
            | Action::People
            | Action::RefinePeople
            | Action::SuggestPeople { .. }
            | Action::Evidence { .. }
            | Action::Inspect { .. }
            | Action::VisualStatus
            | Action::SampleStatus
            | Action::Extract { .. }
    );
    let review = matches!(
        &args.command,
        Action::Feedback { .. }
            | Action::ReviewProfile { .. }
            | Action::Undo
            | Action::Exclude { .. }
            | Action::LinkSources { .. }
    );
    let mut store = if read {
        Store::open_read_snapshot(&args.work)?
    } else if review {
        Store::open_live(&args.work)?
    } else {
        Store::open(&args.work)?
    };
    match args.command {
        Action::RunPilot {
            archives,
            native_worker,
            inference_worker,
            model,
            percent,
            max_seconds,
            stop_after,

            finish_face_review,
        } => {
            println!(
                "{}",
                library_atlas::workflow::pipeline::run(
                    &mut store,
                    library_atlas::workflow::pipeline::Options {
                        archives: &archives,
                        native: &native_worker,
                        inference: &inference_worker,
                        model: &model,
                        percent,
                        max_seconds,
                        stop_after: stop_after.as_deref()
                    },
                    finish_face_review,
                    |p| eprintln!("{}", serde_json::to_string(&p).unwrap())
                )?
            );
        }
        Action::PilotStatus => println!("{}", library_atlas::workflow::pipeline::status(&store)?),
        Action::CompleteBootstrap => println!("{}", sampling::complete_bootstrap(&store)?),
        Action::Import {
            archives,
            native_worker,
            max_entries,
        } => {
            inventory::enable_photo_only(&store)?;
            let mut native = native_worker
                .as_ref()
                .map(|p| Worker::start(p, &[]))
                .transpose()?;
            let inv =
                inventory::import(&mut store, &archives, native.as_mut(), max_entries, |p| {
                    eprintln!("{}", serde_json::to_string(&p).unwrap())
                })?;
            report::export(&store, &store.root.join("inventory.md"))?;
            println!(
                "{}",
                json!({"run_id":inv.run_id,"snapshot":inv.snapshot,"complete":inv.complete,"coverage":inv.coverage})
            );
        }
        Action::Status => {
            let inv = store.inventory().ok();
            println!(
                "{}",
                json!({"format":library_atlas::model::FORMAT,"run_id":store.run_id,"inventory":inv.as_ref().map(|i|json!({"snapshot":i.snapshot,"complete":i.complete,"coverage":i.coverage})),"candidate_plan":store.get("candidates")?,"excluded_ids":evidence::excluded(&store)?})
            );
        }
        Action::Inventory => println!("{}", serde_json::to_string(&store.inventory()?)?),
        Action::ConnectedProfile => println!(
            "{}",
            serde_json::to_string(&library_atlas::connected::build(&store)?)?
        ),
        Action::PublishedProfile { publication_id } => println!(
            "{}",
            library_atlas::connected::presentation::published_revision(
                &store,
                publication_id.as_deref()
            )?
        ),
        Action::BuildConnectedProfile {
            inference_worker,
            model,
        } => {
            let status = library_atlas::connected::extraction::run(
                &store,
                &inference_worker,
                &model,
                |p| eprintln!("{}", serde_json::to_string(&p).unwrap()),
            )?;
            let export = library_atlas::connected::export(&store)?;
            println!("{}", json!({"extraction":status,"export":export}));
        }
        Action::ExportConnectedProfile => println!("{}", library_atlas::connected::export(&store)?),
        Action::PreviewContextDiscovery => {
            println!(
                "{}",
                json!({"plan":library_atlas::connected::discovery::preview(&store)?,"status":library_atlas::connected::discovery::status(&store)?})
            );
        }
        Action::DiscoverContext {
            native_worker,
            inference_worker,
            model,
        } => {
            let status = library_atlas::connected::discovery::run(
                &store,
                &native_worker,
                &inference_worker,
                &model,
                |p| eprintln!("{}", serde_json::to_string(&p).unwrap()),
            )?;
            let export = library_atlas::connected::export(&store)?;
            println!("{}", json!({"discovery":status,"export":export}));
        }
        Action::WorkflowStatus => println!("{}", library_atlas::workflow::status(&store)?),
        Action::FinishRun {
            native_worker,
            inference_worker,
            model,
        } => {
            println!(
                "{}",
                library_atlas::workflow::finish(
                    &store,
                    &native_worker,
                    &inference_worker,
                    &model,
                    |p| eprintln!("{}", serde_json::to_string(&p).unwrap())
                )?
            );
        }
        Action::ReviewProfile { action, json: body } => println!(
            "{}",
            library_atlas::connected::review(&store, &action, &serde_json::from_str(&body)?)?
        ),
        Action::Profile => {
            let result = profile::preliminary(&store)?;
            atomic_write(
                &store.root.join("preliminary.json"),
                &serde_json::to_vec_pretty(&result)?,
            )?;
            println!("{result}");
        }
        Action::Freeze => println!("{}", serde_json::to_string(&profile::freeze(&store)?)?),
        Action::SampleStatus => println!("{}", library_atlas::expansion::status(&store)?),
        Action::Expand { percent, preview } => println!(
            "{}",
            serde_json::to_string(&if preview {
                library_atlas::expansion::plan(&store, percent)?
            } else {
                library_atlas::expansion::apply(&store, percent)?
            })?
        ),
        Action::Enrich {
            native_worker,
            inference_worker,
            model,
            max_seconds,
            batch_width,
            development,
        } => {
            if let Some(width) = batch_width {
                visual::set_batch_width_limit(&store, width)?;
            }
            println!(
                "{}",
                visual::enrich(
                    &store,
                    &native_worker,
                    &inference_worker,
                    &model,
                    max_seconds.unwrap_or(
                        store
                            .get("visual_config")?
                            .map(|s| serde_json::from_str::<visual::Config>(&s)
                                .map(|c| c.max_seconds))
                            .transpose()?
                            .unwrap_or(21600)
                    ),
                    development,
                    |p| eprintln!("{}", serde_json::to_string(&p).unwrap())
                )?
            )
        }
        Action::ExtendCompletion {
            reason,
            development,
        } => println!(
            "{}",
            serde_json::to_string(&library_atlas::completion::grant(
                &store,
                &reason,
                development
            )?)?
        ),
        Action::ExtendFindings {
            reason,
            development,
        } => println!(
            "{}",
            serde_json::to_string(&library_atlas::completion::grant_findings(
                &store,
                &reason,
                development
            )?)?
        ),
        Action::PreviewSynthesis => {
            let packets = reconcile::make_packets(&store)?;
            println!(
                "{}",
                json!({"contract":reconcile::contract_version(),"packets":packets,"requests":packets.iter().map(|p|reconcile::request_for(p,&p.id,false)).collect::<Vec<_>>()})
            );
        }
        Action::VisualStatus => println!("{}", visual::status(&store)?),
        Action::Reconcile {
            inference_worker,
            model,
            development,
            refresh,
        } => {
            ensure!(development, "Reconciliation is a development feature");
            if refresh {
                reconcile::refresh_plan(&store)?;
            }
            println!(
                "{}",
                reconcile::run(
                    &store,
                    &inference_worker,
                    &model,
                    development,
                    |p| eprintln!("{}", serde_json::to_string(&p).unwrap())
                )?
            );
        }
        Action::Exclude {
            asset,
            restore,
            reason,
        } => {
            evidence::exclude(&store, &asset, !restore, &reason)?;
            println!("{}", json!({"asset":asset,"excluded":!restore}));
        }
        Action::LinkSources {
            left,
            right,
            kind,
            basis,
            confirmed,
        } => {
            evidence::link(&store, &left, &right, &kind, &basis, confirmed)?;
            println!("{}", json!({"saved":true}));
        }
        Action::Inspect { asset } => {
            let inv = store.inventory()?;
            let source = inv
                .assets
                .iter()
                .find(|a| a.id == asset)
                .ok_or_else(|| anyhow::anyhow!("Unknown asset"))?;
            println!(
                "{}",
                json!({"asset":source,"excluded":evidence::excluded(&store)?.contains(&asset),"ocr":library_atlas::verification::records(&store)?.get(&asset),"original_ocr":scouting::records(&store,"ocr")?.get(&asset),"text_verification":library_atlas::verification::crop_records(&store)?.get(&asset),"visual":visual::records(&store)?.get(&asset),"capture_lineage":evidence::support(&store,std::slice::from_ref(&asset),"capture")?,"document_lineage":evidence::support(&store,std::slice::from_ref(&asset),"document")?})
            );
        }
        Action::ObservationContract { context, asset } => {
            let context = if let Some(path) = context {
                serde_json::from_slice(&std::fs::read(path)?)?
            } else {
                let asset = asset.expect("clap requires context or asset");
                ensure!(
                    store.inventory()?.assets.iter().any(|a| a.id == asset),
                    "Unknown source"
                );
                let faces = scouting::faces(&store)?
                    .into_iter()
                    .filter(|f| f.asset == asset)
                    .collect::<Vec<_>>();
                let ocr = library_atlas::verification::records(&store)?;
                grounding::context(&faces, ocr.get(&asset).unwrap_or(&json!({"ocr":[]})))
            };
            println!(
                "{}",
                json!({"version":grounding::VERSION,"context":context,"prompt":library_atlas::workflow::observation_prompt(&store,&context)?,"contract":library_atlas::workflow::observation_contract(&store)?,"schema":library_atlas::workflow::observation_schema(&store,&context)?})
            );
        }
        Action::VerifyText { native_worker } => {
            let sample = profile::freeze(&store)?;
            let excluded = evidence::excluded(&store)?;
            let ids = sample
                .selected
                .iter()
                .filter(|s| !excluded.contains(&s.asset))
                .map(|s| s.asset.clone())
                .collect::<Vec<_>>();
            let mut native = Worker::start(&native_worker, &[])?;
            scouting::run_selected(&store, &mut native, &ids, |_| {})?;
            scouting::run_selected(&store, &mut native, &ids, |_| {})?;
            println!(
                "{}",
                library_atlas::verification::run(&store, &mut native, None, |p| eprintln!(
                    "{}",
                    serde_json::to_string(&p).unwrap()
                ))?
            );
        }
        Action::ValidateObservation { input, context } => {
            let body = serde_json::from_slice(&std::fs::read(input)?)?;
            let context = serde_json::from_slice(&std::fs::read(context)?)?;
            println!(
                "{}",
                serde_json::to_string(&workflow::validate_observation(&store, &body, &context)?)?
            );
        }
        Action::Scout { native_worker } => {
            let mut worker = Worker::start(&native_worker, &[])?;
            println!(
                "{}",
                scouting::run(&store, &mut worker, |p| eprintln!(
                    "{}",
                    serde_json::to_string(&p).unwrap()
                ))?
            );
        }
        Action::RefinePeople => {
            let people = scouting::people(&store)?;
            let merges = scouting::refinement_plan(&store, &people)?;
            println!(
                "{}",
                json!({"groups_before":people.len(),"groups_after":people.len()-merges.iter().map(|m|m.members.len()-1).sum::<usize>(),"merges":merges,"version":library_atlas::face_clustering::VERSION})
            );
        }
        Action::People => println!("{}", serde_json::to_string(&scouting::people(&store)?)?),
        Action::SuggestPeople { person } => {
            println!("{}", scouting::merge_suggestions(&store, &person)?)
        }
        Action::Undo => {
            scouting::undo_last(&store)?;
            println!("{}", json!({"saved":true}));
        }
        Action::Feedback { action, json } => {
            scouting::feedback(&store, &action, serde_json::from_str(&json)?)?;
            println!("{}", json!({"saved":true}));
        }
        Action::Evidence { stage } => println!(
            "{}",
            serde_json::to_string(&if stage == "ocr" {
                library_atlas::verification::records(&store)?
            } else if stage == "original-ocr" {
                scouting::records(&store, "ocr")?
            } else {
                scouting::records(&store, &stage)?
            })?
        ),
        Action::Report { output } => {
            let output = output.unwrap_or(store.root.join("inventory.md"));
            report::export(&store, &output)?;
            println!("{}", json!({"output":output}));
        }
        Action::Candidates {
            percent,
            seed,
            face_multiplier,
            ocr_multiplier,
        } => {
            let plan = library_atlas::workflow::pipeline::freeze_candidates(
                &store,
                percent,
                &seed,
                face_multiplier,
                ocr_multiplier,
            )?;
            println!("{}", serde_json::to_string(&plan)?);
        }
        Action::Extract { asset, output } => {
            let inv = store.inventory()?;
            let a = inv
                .assets
                .iter()
                .find(|a| a.id == asset)
                .ok_or_else(|| anyhow::anyhow!("Unknown asset"))?;
            let temp = inventory::extract(&store, a)?;
            ensure!(!output.exists(), "Output already exists");
            std::fs::copy(temp.path(), &output)?;
            println!("{}", json!({"asset":asset,"output":output}));
        }
    }
    Ok(())
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--build-info") {
        println!(
            "{}",
            include_str!(concat!(env!("OUT_DIR"), "/engine-build.json"))
        );
        return;
    }
    if let Err(error) = library_atlas::worker::install_shutdown_handlers() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
    if let Err(e) = run() {
        eprintln!("{}", json!({"error":format!("{e:#}")}));
        std::process::exit(1);
    }
}
