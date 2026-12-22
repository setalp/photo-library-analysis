use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use library_atlas::{
    evidence, grounding, inventory, profile, report, sampling, scouting, store::Store, visual,
    worker::Worker, workflow,
};
use serde_json::json;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Library Atlas: local photo-library analysis")]
struct Args {
    #[arg(long)]
    work: Option<PathBuf>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(flatten)]
    AnalysisAssets(library_atlas::analysis_assets::Command),
    #[command(flatten)]
    Maps(library_atlas::maps::cli::MapCommand),
    #[command(flatten)]
    Animals(library_atlas::animals::cli::AnimalCommand),
    #[command(flatten)]
    Evaluation(library_atlas::prediction::evaluation::EvaluationCommand),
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
        /// Snapshot prepared shared assets for a fresh run; resumes retain saved pins.
        #[arg(long)]
        analysis_assets: Option<PathBuf>,
        #[arg(long, default_value_t = 1.0)]
        percent: f64,
        #[arg(long)]
        max_seconds: Option<u64>,
        /// Save a checkpoint after this phase (also useful for recovery validation).
        #[arg(long)]
        stop_after: Option<String>,
        /// Confirm the saved review checkpoint and continue to image selection.
        #[arg(long, alias = "finish-identity-review")]
        finish_face_review: bool,
        #[arg(long, requires = "finish_face_review")]
        expected_review: Option<String>,
    },
    /// Saved run status. Given the workers/model a resume would use, also
    /// reports live whether they still match the run's pins.
    PilotStatus {
        #[arg(long)]
        native_worker: Option<PathBuf>,
        #[arg(long)]
        inference_worker: Option<PathBuf>,
        #[arg(long)]
        model: Option<PathBuf>,
    },
    CompleteBootstrap,
    Status,
    Inventory,
    /// Read a coherent immutable predictive dossier without running inference.
    PublishedDossier {
        #[arg(long)]
        publication_id: Option<String>,
        /// Return the versioned desktop projection after full artifact verification.
        #[arg(long)]
        presentation: bool,
    },
    /// Discover committed reports independently of run completion or run-policy support.
    PublicationStatus,
    /// Build the filtered evidence pack for the optional cloud dossier. Offline and read-only.
    /// Writes the pack to --out (readable only by you) and prints counts only.
    CloudPack {
        /// The private choices file written by the app: today's date.
        #[arg(long)]
        choices: PathBuf,
        /// Where to write the pack.
        #[arg(long)]
        out: PathBuf,
        /// Also write exactly what the dossier request sends: instructions, then the pack.
        #[arg(long)]
        send: Option<PathBuf>,
        /// Also write the statement instructions.
        #[arg(long)]
        statements: Option<PathBuf>,
        /// Also write what each label stands for, for the owner's own screens. Never sent.
        #[arg(long)]
        legend: Option<PathBuf>,
        /// Also write the Google Maps requests that name each home's and workplace's
        /// building. Holds their positions: kept on this Mac, sent only to Google Maps.
        #[arg(long)]
        buildings: Option<PathBuf>,
        /// Also write the web research requests about the people the owner named, one per
        /// person, sent before the dossier.
        #[arg(long)]
        research: Option<PathBuf>,
    },
    /// Register a relocated original ZIP only after exact saved-source verification.
    LocatePublicationSource {
        publication: String,
        source: String,
        archive: PathBuf,
    },
    /// Save a new dossier revision from available evidence and validated results.
    ExportDossier,
    /// Read saved evidence, even when the original run policy cannot resume.
    PublicationEvidence {
        publication: String,
        prediction: String,
    },
    /// Inspect animal or place sources from an immutable publication.
    PublicationSourceEvidence {
        publication: String,
        #[arg(required = true)]
        sources: Vec<String>,
    },
    /// Extract the exact source bytes pinned by a saved publication.
    ExtractPublicationSource {
        publication: String,
        source: String,
        #[arg(long)]
        output: PathBuf,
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
    ReviewSnapshot,
    FaceThumbnails {
        #[arg(long)]
        json: String,
    },
    ReviewChange {
        #[arg(long)]
        json: String,
    },
    /// Preview conservative regrouping of visible people; feedback auto_group applies it.
    RefinePeople,
    /// Suggest visually similar groups for participant review; no automatic merge.
    SuggestPeople {
        person: String,
        #[arg(long)]
        expected_revision: Option<String>,
        #[arg(long)]
        separate: Option<String>,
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
    if let Action::AnalysisAssets(command) = args.command {
        println!("{}", library_atlas::analysis_assets::dispatch(command)?);
        return Ok(());
    }
    let work = args
        .work
        .context("--work is required for workspace commands")?;
    let read = matches!(
        &args.command,
        Action::Status
            | Action::PilotStatus { .. }
            | Action::Inventory
            | Action::PublishedDossier { .. }
            | Action::PublicationStatus
            | Action::CloudPack { .. }
            | Action::PublicationEvidence { .. }
            | Action::PublicationSourceEvidence { .. }
            | Action::ExtractPublicationSource { .. }
            | Action::People
            | Action::ReviewSnapshot
            | Action::FaceThumbnails { .. }
            | Action::RefinePeople
            | Action::SuggestPeople { .. }
            | Action::Evidence { .. }
            | Action::Inspect { .. }
            | Action::VisualStatus
            | Action::SampleStatus
            | Action::Extract { .. }
    ) || matches!(&args.command,Action::Maps(action) if action.read_only())
        || matches!(
            &args.command,
            Action::Animals(
                library_atlas::animals::cli::AnimalCommand::AnimalModelStatus
                    | library_atlas::animals::cli::AnimalCommand::AnimalReview
                    | library_atlas::animals::cli::AnimalCommand::AnimalReviewThumbnails { .. }
            )
        )
        || matches!(&args.command,Action::Evaluation(action) if action.read_only());
    let review = matches!(
        &args.command,
        Action::Feedback { .. }
            | Action::ReviewChange { .. }
            | Action::Undo
            | Action::LocatePublicationSource { .. }
            | Action::Animals(library_atlas::animals::cli::AnimalCommand::AnimalFeedback { .. })
    );
    let mut store = if read {
        Store::open_read_snapshot(&work)?
    } else if review {
        Store::open_live(&work)?
    } else {
        Store::open(&work)?
    };
    match args.command {
        Action::AnalysisAssets(_) => {
            unreachable!("asset-only commands dispatched before opening a workspace")
        }
        Action::Evaluation(action) => println!(
            "{}",
            library_atlas::prediction::evaluation::execute(&store, action)?
        ),
        Action::Animals(action) => {
            use library_atlas::{animals::cli::AnimalCommand, prediction::publication};
            let run_model = matches!(&action, AnimalCommand::RunAnimalModel { .. });
            let has_publication = run_model && store.get("dossier_latest")?.is_some();
            let result = library_atlas::animals::cli::dispatch(&store, action)?;
            if has_publication {
                publication::export(&store)?;
            }
            println!("{result}");
        }
        Action::Maps(action) => {
            use library_atlas::{
                maps::{self, cli::MapCommand},
                prediction::publication,
            };
            let mut rewritten_profile = None;
            let action = match action {
                MapCommand::PrepareMapWork {
                    publication: requested,
                    publication_id,
                    packs,
                    map_worker,
                    prepare_regions,
                    resume,
                    new_allowance,
                    inference_worker,
                    model,
                } => {
                    let requested = requested
                        .or(publication_id)
                        .or(store.get("dossier_latest")?)
                        .context("No saved dossier")?;
                    publication::load(&store, Some(&requested))?;
                    let renderer = publication::resolve_map_renderer(
                        &store,
                        map_worker.as_deref(),
                        Some(&requested),
                    )?
                    .context("Compatible local map renderer unavailable")?;
                    let mut root = library_atlas::analysis_assets::selection::resolve_for_maps(
                        &store,
                        packs.as_deref(),
                    )?;
                    if prepare_regions {
                        let outcome =
                            library_atlas::analysis_assets::regional::prepare_for_map_only(
                                &store,
                                &root,
                                |p| eprintln!("{}: {}/{}", p.stage, p.completed, p.total),
                            )?;
                        if outcome["cancelled"] == true {
                            let paused = maps::pause_map_preparation(&store, &requested)?;
                            println!("{}", serde_json::to_string(&paused)?);
                            return Ok(());
                        }
                        root = library_atlas::analysis_assets::selection::resolve_for_maps(
                            &store, None,
                        )?;
                    }
                    let plan = publication::prepare_maps_plan(&store, &root, Some(&renderer))?;
                    // The plan settles the place names. A place it renamed
                    // leaves the written profile stale: write it again now,
                    // before map work saves any report, so every report map
                    // work saves carries it. Saving a report first and then
                    // stopping during the rewrite (the window closed) would
                    // leave the latest report with no profile at all.
                    if let (Some(inference), Some(model)) = (&inference_worker, &model)
                        && library_atlas::prediction::narrative::written(&store)?
                    {
                        eprintln!("Updating the profile for renamed places: 0/1");
                        if let Some(rewritten) =
                            library_atlas::prediction::runtime::narrative_after_maps(
                                &store, inference, model,
                            )?
                        {
                            rewritten_profile = Some(rewritten);
                        }
                        eprintln!("Updating the profile for renamed places: 1/1");
                    }
                    MapCommand::PrepareMapWork {
                        publication: Some(plan.queue_id),
                        publication_id: None,
                        packs: Some(root),
                        map_worker: Some(renderer.path),
                        prepare_regions: false,
                        resume,
                        new_allowance,
                        inference_worker,
                        model,
                    }
                }
                other => other,
            };
            let mut saved_report = false;
            let mut result = maps::cli::execute_with_checkpoint(&store, action, |_, _, _| {
                let manifest = publication::export_with_checkpoint(&store, || Ok(()))?;
                saved_report = true;
                Ok(manifest["publication_id"].as_str().map(str::to_owned))
            })?;
            if let Some(rewritten) = rewritten_profile {
                // No map work saved a report (nothing to draw, or paused):
                // save the rewritten profile once here.
                if rewritten["state"] == "written" && !saved_report {
                    let manifest = publication::export(&store)?;
                    if let Some(id) = manifest["publication_id"].as_str() {
                        result["latest_map_publication_id"] = serde_json::json!(id);
                    }
                }
                result["narrative_after_maps"] = rewritten;
            }
            println!("{result}");
        }
        Action::RunPilot {
            archives,
            native_worker,
            inference_worker,
            model,
            analysis_assets,
            percent,
            max_seconds,
            stop_after,

            finish_face_review,
            expected_review,
        } => {
            let options = library_atlas::workflow::pipeline::Options {
                archives: &archives,
                native: &native_worker,
                inference: &inference_worker,
                model: &model,
                percent,
                max_seconds,
                stop_after: stop_after.as_deref(),
            };
            let result = library_atlas::workflow::pipeline::run_checked(
                &mut store,
                options,
                finish_face_review,
                expected_review.as_deref(),
                analysis_assets.as_deref(),
                library_atlas::model::progress_lines(),
            )?;
            println!("{result}");
        }
        Action::PilotStatus {
            native_worker,
            inference_worker,
            model,
        } => {
            let pins = library_atlas::workflow::pipeline::Pins {
                native: native_worker.as_deref(),
                inference: inference_worker.as_deref(),
                model: model.as_deref(),
            };
            println!(
                "{}",
                library_atlas::workflow::pipeline::status_with_pins(&store, pins)?
            );
        }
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
            let inv = inventory::import(
                &mut store,
                &archives,
                native.as_mut(),
                max_entries,
                library_atlas::model::progress_lines(),
            )?;
            report::export(&store, &store.root.join("inventory.md"))?;
            println!(
                "{}",
                json!({"run_id":inv.run_id,"snapshot":inv.snapshot,"complete":inv.complete,"coverage":inv.coverage})
            );
        }
        Action::Status => {
            // No import yet is a normal state; a damaged saved inventory is an error.
            let inv = match store.get("inventory")? {
                Some(_) => Some(store.inventory()?),
                None => None,
            };
            println!(
                "{}",
                json!({"format":library_atlas::model::FORMAT,"run_id":store.run_id,"inventory":inv.as_ref().map(|i|json!({"snapshot":i.snapshot,"complete":i.complete,"coverage":i.coverage})),"candidate_plan":store.get("candidates")?,"excluded_ids":evidence::excluded(&store)?})
            );
        }
        Action::Inventory => println!("{}", serde_json::to_string(&store.inventory()?)?),
        Action::PublicationStatus => println!(
            "{}",
            library_atlas::prediction::publication::status(&store)?
        ),
        Action::CloudPack {
            choices,
            out,
            send,
            statements,
            legend,
            buildings,
            research,
        } => {
            let choices = library_atlas::cloud_pack::Choices::read(&choices)?;
            let packs = library_atlas::maps::cli::default_packs_root().ok();
            let pack = library_atlas::cloud_pack::pack(&store, &choices, packs.as_deref())?;
            for (path, text) in [
                (Some(out), pack.text.as_str()),
                (send, pack.send.as_str()),
                (statements, pack.statements_prompt.as_str()),
                (legend, pack.legend.to_string().as_str()),
                (buildings, pack.buildings.to_string().as_str()),
                (research, pack.research.to_string().as_str()),
            ] {
                if let Some(path) = path {
                    library_atlas::cloud_pack::write_private(&path, text)?;
                }
            }
            println!("{}", pack.stats);
        }
        Action::LocatePublicationSource {
            publication,
            source,
            archive,
        } => {
            let saved = library_atlas::prediction::publication::load(&store, Some(&publication))?;
            let asset = saved
                .dossier
                .sources
                .get(&source)
                .context("Source not in publication")?;
            inventory::locate_saved(&store, asset, &archive)?;
            println!(
                "{}",
                json!({"schema_version":library_atlas::prediction::SCHEMA_VERSION,"publication_id":publication,"source_id":source,"located":true})
            );
        }
        Action::PublishedDossier {
            publication_id,
            presentation,
        } => {
            if presentation {
                let stdout = std::io::stdout();
                let mut output = std::io::BufWriter::new(stdout.lock());
                library_atlas::prediction::publication::write_presentation(
                    &store,
                    publication_id.as_deref(),
                    &mut output,
                )?;
                std::io::Write::write_all(&mut output, b"\n")?;
                std::io::Write::flush(&mut output)?;
            } else {
                println!(
                    "{}",
                    serde_json::to_string(&library_atlas::prediction::publication::load(
                        &store,
                        publication_id.as_deref()
                    )?)?
                );
            }
        }
        Action::ExportDossier => println!(
            "{}",
            library_atlas::prediction::publication::export(&store)?
        ),
        Action::PublicationEvidence {
            publication,
            prediction,
        } => println!(
            "{}",
            library_atlas::prediction::publication::evidence(&store, &publication, &prediction)?
        ),
        Action::PublicationSourceEvidence {
            publication,
            sources,
        } => println!(
            "{}",
            library_atlas::prediction::publication::source_evidence(
                &store,
                &publication,
                &sources
            )?
        ),
        Action::ExtractPublicationSource {
            publication,
            source,
            output,
        } => println!(
            "{}",
            library_atlas::prediction::publication::extract_source(
                &store,
                &publication,
                &source,
                &output
            )?
        ),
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
                    library_atlas::model::progress_lines()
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
        Action::VisualStatus => println!("{}", visual::status(&store)?),
        Action::Inspect { asset } => {
            let inv = store.inventory()?;
            let source = inv
                .assets
                .iter()
                .find(|a| a.id == asset)
                .ok_or_else(|| anyhow::anyhow!("Unknown asset"))?;
            let mut observations = visual::records(&store)?;
            observations.extend(library_atlas::prediction::discovery::records(&store)?);
            println!(
                "{}",
                json!({"asset":source,"excluded":evidence::excluded(&store)?.contains(&asset),"ocr":library_atlas::verification::records(&store)?.get(&asset),"original_ocr":scouting::records(&store,"ocr")?.get(&asset),"text_verification":library_atlas::verification::crop_records(&store)?.get(&asset),"visual":observations.get(&asset),"capture_lineage":evidence::support(&store,std::slice::from_ref(&asset),"capture")?,"document_lineage":evidence::support(&store,std::slice::from_ref(&asset),"document")?})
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
                let mut context = workflow::image_context(
                    &store,
                    &faces,
                    ocr.get(&asset).unwrap_or(&json!({"ocr":[]})),
                )?;
                library_atlas::animals::scene::context(&store, &asset, &mut context)?;
                context
            };
            println!(
                "{}",
                json!({"version":grounding::VERSION,"context":context,"prompt":library_atlas::workflow::observation_prompt(&context)?,"contract":library_atlas::workflow::observation_contract(&store)?,"schema":library_atlas::workflow::observation_schema(&context)?})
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
                json!({"groups_before":people.len(),"groups_after":people.len().saturating_sub(merges.iter().map(|m|m.members.len().saturating_sub(1)).sum::<usize>()),"merges":merges,"version":library_atlas::face_clustering::VERSION})
            );
        }
        Action::People => println!("{}", scouting::people_for_review(&store)?),
        Action::ReviewSnapshot => println!("{}", library_atlas::review::snapshot(&store)?),
        Action::ReviewChange { json } => println!(
            "{}",
            library_atlas::review::change(&store, serde_json::from_str(&json)?)?
        ),
        Action::FaceThumbnails { json } => println!(
            "{}",
            json!(scouting::review_thumbnails(
                &store,
                serde_json::from_str(&json)?
            )?)
        ),
        Action::SuggestPeople {
            person,
            expected_revision,
            separate,
        } => {
            let cuts: Vec<String> = separate
                .map(|s| serde_json::from_str(&s))
                .transpose()?
                .unwrap_or_default();
            println!(
                "{}",
                scouting::suggestions_for_review(
                    &store,
                    &person,
                    expected_revision.as_deref(),
                    &cuts
                )?
            )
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
            report::export_full(&store, &output)?;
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
            // Create atomically so a file appearing after a check is never overwritten.
            let mut target = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)
                .map_err(|e| match e.kind() {
                    std::io::ErrorKind::AlreadyExists => anyhow::anyhow!("Output already exists"),
                    _ => e.into(),
                })?;
            let copied = std::io::copy(&mut std::fs::File::open(temp.path())?, &mut target)
                .and_then(|_| target.sync_all());
            if let Err(error) = copied {
                drop(target);
                let _ = std::fs::remove_file(&output);
                return Err(error.into());
            }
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
