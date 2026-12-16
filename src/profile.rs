use crate::{
    model::{Asset, digest},
    sampling, scouting,
    store::{Store, atomic_write},
};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Selected {
    pub asset: String,
    pub reason: String,
    #[serde(default)]
    pub coverage_tags: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VisualSample {
    pub version: String,
    pub snapshot: String,
    pub candidate_plan: String,
    pub evidence_revision: String,
    pub target: usize,
    pub selected: Vec<Selected>,
    pub quota: Vec<usize>,
    pub cap_relaxed: bool,
    pub validation: String,
    #[serde(default)]
    pub allocation: Value,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub percent: Option<f64>,
    #[serde(default)]
    pub reserve: Vec<String>,
    #[serde(default)]
    pub selection_basis: Value,
}

fn occasion(a: &Asset) -> Option<String> {
    let day = a.capture_day.as_ref()?;
    let place = a
        .gps
        .map(|p| {
            let lat = ((p[0] + 90.0) * 111.195 / 5.0).floor();
            let center = (lat + 0.5) * 5.0 / 111.195 - 90.0;
            let lon = ((p[1] + 180.0) * 111.195 * center.to_radians().cos() / 5.0).floor();
            format!("{lat}/{lon}")
        })
        .unwrap_or_else(|| "location-unknown".into());
    Some(format!("{day}/{place}"))
}

pub fn revision(store: &Store) -> Result<String> {
    let _snapshot = store.snapshot()?;
    let mut rows = vec![
        json!({"inventory":store.get("inventory")?,"source_policy":crate::evidence::revision(store)?}),
    ];
    let mut q = store
        .db
        .prepare("SELECT request_id,status,body FROM observations ORDER BY request_id")?;
    for row in q.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })? {
        rows.push(serde_json::to_value(row?)?);
    }
    for row in store.feedback_rows()? {
        rows.push(serde_json::to_value(row)?);
    }
    Ok(digest(&serde_json::to_vec(&rows)?))
}

/// Recorded in each frozen selection basis; unchanged so saved bases stay comparable.
const CONTEXT_POLICY: &str = "atlas-context-workflow-2";

pub fn freeze(store: &Store) -> Result<VisualSample> {
    // Inside a run, the main sample waits for people/pet feedback.
    if let Some(run) = crate::workflow::pipeline::saved(store)? {
        ensure!(
            run.completed
                .contains(&crate::workflow::state::PipelineStage::FaceReview),
            "Finish face review before selecting the main sample"
        );
    }
    if let Some(id) = store.get("visual_sample")? {
        let body: String = store.sample_body(&id)?;
        return Ok(serde_json::from_str(&body)?);
    }
    // Persist the adaptive tranche before checking its required scouting rows.
    sampling::complete_bootstrap(store)?;
    let inv = store.inventory()?;
    let plan = scouting::plan(store)?;
    ensure!(
        inv.snapshot == plan.snapshot,
        "Inventory no longer matches candidate plan"
    );
    for (stage, ids) in [
        ("faces", &plan.faces),
        ("ocr", &plan.ocr),
        ("animals", &plan.animals),
    ] {
        for id in ids {
            let terminal:i64=store.db.query_row("SELECT count(*) FROM observations WHERE asset=? AND stage=? AND (status IN ('done','blocked') OR (status='failed' AND attempts>=2))",params![id,stage],|r|r.get(0))?;
            ensure!(
                terminal == 1,
                "Finish or exhaust bounded scouting retries before freezing the visual sample"
            );
        }
    }
    scouting::freeze_identity_base(store)?;
    // Reviews may be written by a live app connection while the pipeline owns
    // its workspace lock. Freeze membership, exclusions, selection and revision
    // in one short write snapshot, after the separate identity/bootstrap commits.
    let tx = store.edit()?;
    let excluded = crate::evidence::excluded(store)?;
    let mut inv = inv;
    inv.assets.retain(|asset| !excluded.contains(&asset.id));
    let reserve: Vec<_> = plan
        .reserve
        .iter()
        .filter(|s| !excluded.contains(*s))
        .cloned()
        .collect();
    let frame: BTreeSet<_> = plan.eligible_assets.iter().collect();
    let target = plan.target.min(
        inv.assets
            .iter()
            .filter(|asset| asset.kind == "still" && frame.contains(&asset.id))
            .count(),
    );
    // The sample size the person chose; follow-up work is sized from it, not
    // from the smaller focused sample analysed below.
    let chosen = target;
    let basis = selection_basis(store, &inv, &plan, "original discovery at initial freeze")?;
    // Photos of the owner with named people come first: they carry most of
    // the relationship evidence. Up to a third of the sample.
    let frame_assets: Vec<_> = inv
        .assets
        .iter()
        .filter(|a| a.kind == "still" && frame.contains(&a.id))
        .collect();
    let people = scouting::people(store)?;
    let all_pairs = sampling::owner_pairs(
        &frame_assets,
        &people,
        target / OWNER_PAIR_DIVISOR,
        |_| usize::MAX,
        &plan.seed,
    );
    // Measured on a real run, only these photos changed the dossier: the
    // rest of a full-percentage sample (unnamed people, place periods,
    // documents, reserve) fed no finding. Analyse the owner-with-named
    // photos plus a small share for dated occasions, not the whole share.
    // Documents are read by the separate text step from the text scan, so
    // they are not sent to the photo model.
    // A focused sample gives each named person their best few photos with
    // the owner, by rank in photos shared with the owner: four for the first
    // twelve, two for the next eighteen, one for everyone after. These are
    // the photos the pair-photo guess asks about; in testing, the follow-up
    // rounds that fetched more for open questions added nothing. People with fewer photos get all of theirs.
    let focused_pairs = sampling::owner_pairs(
        &frame_assets,
        &people,
        target / OWNER_PAIR_DIVISOR,
        sampling::pair_quota,
        &plan.seed,
    );
    // Focus as soon as anyone named shares photos with the owner; the
    // focused size never drops under a third of the share (up to 84), so one
    // named person cannot shrink the sample to a handful, and going from one
    // percentage to the next never jumps from a focused to a full sample.
    // A library where no one is named keeps the full share.
    let focus = focused(focused_pairs.len(), target);
    let pairs = if focus { focused_pairs } else { all_pairs };
    let pairs: Vec<Selected> = pairs
        .into_iter()
        .map(|asset| Selected {
            asset,
            reason: "owner-with-named".into(),
            coverage_tags: vec!["recurring-person".into()],
        })
        .collect();
    let focused = if focus {
        focused_size(pairs.len(), target)
    } else {
        target
    };
    let reserve_used: &[String] = if focus { &[] } else { &reserve };
    let (selected, quota, cap_relaxed, mut allocation) = allocate(
        &inv,
        &plan,
        &basis,
        focused,
        &pairs,
        reserve_used,
        &excluded,
        focus,
    )?;
    allocation["owner_with_named"] = json!(pairs.len());
    allocation["focused_target"] = json!(focused);
    let target = selected.len();
    // The percentage share; a focused sample analyses fewer.
    allocation["requested_target"] = json!(plan.target);
    allocation["excluded_reserve"] = json!(
        plan.reserve
            .iter()
            .filter(|s| excluded.contains(*s))
            .collect::<Vec<_>>()
    );
    allocation["available_target"] = json!(target);
    let sample = VisualSample {version:"atlas-visual-development-4".into(),snapshot:inv.snapshot,candidate_plan:store.get("candidates")?.context("Candidates must be frozen before the visual sample")?,evidence_revision:revision(store)?,target,selected,quota,cap_relaxed,allocation,
        parent:None,percent:Some(plan.percent),reserve:reserve_used.to_vec(),selection_basis:basis,
        validation:"Weighted coverage, the owner-with-named focus, reserve credits and quota transfers are explicit development defaults. Pilot calibration and independent acceptance remain required.".into()};
    let (_, body) = save_rows(&tx, &sample)?;
    if crate::animals::enabled(store)? {
        let selected: BTreeSet<_> = sample.selected.iter().map(|s| s.asset.clone()).collect();
        let eligible = plan
            .eligible_assets
            .iter()
            .filter(|s| !selected.contains(*s) && !excluded.contains(*s))
            .cloned()
            .collect();
        let policy = crate::prediction::policy::EffortPolicy::freeze(chosen, eligible);
        // A focused first pass already holds each named person's best photos
        // with the owner, so follow-ups only fill gaps it left.
        let policy = if focus { policy.focused() } else { policy };
        crate::prediction::jobs::freeze(&tx, policy)?;
    }
    tx.commit()?;
    atomic_write(&store.root.join("visual-sample.json"), body.as_bytes())?;
    Ok(sample)
}

pub(crate) fn selection_basis(
    store: &Store,
    inv: &crate::model::Inventory,
    plan: &sampling::CandidatePlan,
    origin: &str,
) -> Result<Value> {
    // Sets, not the plan's lists: a large library scans up to 20,000 faces.
    let scanned_faces: BTreeSet<&String> = plan.faces.iter().collect();
    let scanned_text: BTreeSet<&String> = plan.ocr.iter().collect();
    let probed_animals: BTreeSet<&String> = plan.animals.iter().collect();
    let people = scouting::people(store)?;
    let text = scouting::records(store, "ocr")?;
    let face = scouting::records(store, "faces")?;
    let recurring: BTreeSet<_> = people
        .iter()
        .filter(|p| {
            p.faces
                .iter()
                .filter(|f| scanned_faces.contains(&f.asset))
                .map(|f| &f.asset)
                .collect::<BTreeSet<_>>()
                .len()
                >= 2
        })
        .flat_map(|p| {
            p.faces
                .iter()
                .filter(|f| scanned_faces.contains(&f.asset))
                .map(|f| f.asset.clone())
        })
        .collect();
    let docs: BTreeSet<_> = text
        .iter()
        .filter(|(id, body)| {
            scanned_text.contains(id) && {
                body["ocr"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t["text"].as_str())
                    .map(str::len)
                    .sum::<usize>()
                    >= 24
            }
        })
        .map(|(id, _)| id.clone())
        .collect();
    // Personal documents (identity cards, statements, certificates) are read
    // by the text step only; they never fill a photo category.
    let personal_docs: BTreeSet<&String> = text
        .iter()
        .filter(|(id, body)| {
            docs.contains(*id) && {
                let joined = body["ocr"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                crate::connected::document_policy::identity_card(&joined)
            }
        })
        .map(|(id, _)| id)
        .collect();
    let face_images: BTreeSet<_> = face
        .iter()
        .filter(|(id, body)| {
            scanned_faces.contains(id) && body["faces"].as_array().is_some_and(|v| !v.is_empty())
        })
        .map(|(id, _)| id.clone())
        .collect();
    let candidate_ids: BTreeSet<_> = plan.faces.iter().chain(&plan.ocr).cloned().collect();
    let frame: BTreeSet<_> = plan.eligible_assets.iter().collect();
    let assets: Vec<_> = inv
        .assets
        .iter()
        .filter(|a| a.kind == "still" && frame.contains(&a.id))
        .collect();
    let automatic = crate::animals::enabled(store)?;
    let animals = if automatic {
        crate::animals::detections(store)?
    } else {
        Vec::new()
    };
    let animal_sources: BTreeSet<_> = animals
        .iter()
        .filter(|d| probed_animals.contains(&d.source_id))
        .map(|d| d.source_id.as_str())
        .collect();
    let mut buckets = vec![Vec::new(); if automatic { 6 } else { 5 }];
    let preview = crate::workflow::preview::records(store)?;
    let clues = crate::workflow::document_clues(store, &crate::verification::records(store)?)?;
    let named_sources: BTreeSet<_> = people
        .iter()
        .filter(|p| p.label.is_some())
        .flat_map(|p| p.faces.iter().map(|f| &f.asset))
        .collect();
    let caption_events: BTreeSet<_> = assets
        .iter()
        .filter(|a| crate::connected::occasions::caption_event(a))
        .map(|a| &a.id)
        .collect();
    for asset in &assets {
        if personal_docs.contains(&asset.id) {
            buckets[3].push(*asset);
            continue;
        }
        if automatic && animal_sources.contains(asset.id.as_str()) {
            buckets[5].push(*asset);
        }
        // Metadata coverage is not restricted to the first native candidate
        // pool. Selected unseen sources receive bounded native preparation
        // in the normal observation stage.
        if asset.gps.is_some()
            && asset.capture_day.is_some()
            && !asset.gps_conflict
            && !asset.date_conflict
        {
            buckets[1].push(*asset);
        }
        if asset.capture_day.is_some() && !asset.date_conflict {
            buckets[2].push(*asset);
        }
        if candidate_ids.contains(&asset.id) {
            if recurring.contains(&asset.id) || named_sources.contains(&asset.id) {
                buckets[0].push(*asset);
            }
            if docs.contains(&asset.id) || clues.contains_key(&asset.id) {
                buckets[3].push(*asset);
            }
            if !docs.contains(&asset.id) && !face_images.contains(&asset.id) {
                buckets[4].push(*asset);
            }
        }
    }
    let mut reasons = vec![
        "recurring-person",
        "place-period",
        "dated-occasion",
        "document-text",
        "general-scene",
    ];
    if automatic {
        reasons.push("animals");
    }
    let result = json!({"version":if automatic { crate::animals::SELECTION } else { "atlas-selection-basis-1" },"origin":origin,"context_policy":CONTEXT_POLICY,"ordered_buckets":buckets.iter().enumerate().map(|(i,b)| {
        let seed = format!("{}/{}",plan.seed,reasons[i]);
        let mut ordered = if i == 5 { crate::animals::selection_order(b,&animals,&seed) } else { sampling::context_order(i,b,inv,&people,&seed) };
        {
            let priority = |id: &String| match i {
                0 => named_sources.contains(id),
                1 => preview.get(id).and_then(|v|serde_json::from_value::<crate::grounding::Grounded>(v.clone()).ok())
                    .is_some_and(|g| !crate::context_observation::signals(&g).is_empty()),
                2 => caption_events.contains(id) || clues.get(id).is_some_and(|rows| rows.iter().any(|v| v["kind"] == "event"))
                    || preview.get(id).is_some_and(|v| v["observation"]["person_observations"].as_array()
                        .is_some_and(|rows| rows.iter().any(|r| crate::connected::occasions::kind(r["action"].as_str().unwrap_or("")).is_some()))),
                3 => clues.contains_key(id),
                _ => preview.get(id).is_some_and(|v| v["observation"]["medium"] == "photograph"),
            };
            // Recurring-person order already puts named people's best photos
            // first; alternating it with others would dilute that.
            if i != 0 {
                let (leading, other):(Vec<_>,Vec<_>) = ordered.into_iter().partition(priority);
                ordered = sampling::interleave(vec![leading,other]);
            }
        }
        ordered
    }).collect::<Vec<_>>()});
    Ok(result)
}

/// Beyond the owner-with-named photos, a focused sample adds a twentieth of
/// the share for dated occasions. Measured on a real run, place-period and
/// animal photos added nothing a focused dossier showed: places come from
/// GPS routines, and animal cards from detection and review.
const FOCUS_OCCASION_DIVISOR: usize = 20;
/// Owner-with-named photos fill at most this fraction of the share, and a
/// focused sample is never smaller than it (up to 84 photos).
const OWNER_PAIR_DIVISOR: usize = 3;

/// Owner-with-named photos a focused sample is expected to hold before
/// anyone is named: the most the pair tiers for the first thirty people take
/// (84), so the estimate usually leans long: many people have fewer photos
/// than their tier allows, and a photo with two named people side by side
/// counts for both. Later people add one photo each.
const PLANNED_PAIR_PHOTOS: usize = sampling::PAIR_PHOTOS;

/// The focused sample size to expect before the sample is frozen, for time
/// estimates: the expected owner-with-named photos (never more than a third
/// of the share) plus the extra twentieth.
pub fn planned_focused_size(target: usize) -> usize {
    focused_size(
        (target / OWNER_PAIR_DIVISOR).min(PLANNED_PAIR_PHOTOS),
        target,
    )
}

/// A focused sample: its owner-with-named photos plus a twentieth of the share
/// for dated occasions, and at least a third of the share up to the most the
/// pair tiers take (84), so a library with one named person is not cut to a
/// handful while a large share keeps its focused size.
fn focused_size(pairs: usize, target: usize) -> usize {
    let floor = target.div_ceil(OWNER_PAIR_DIVISOR).min(PLANNED_PAIR_PHOTOS);
    target.min((pairs + target.div_ceil(FOCUS_OCCASION_DIVISOR)).max(floor))
}

/// Whether the sample will be focused on owner-with-named photos: the same
/// test the sample freeze makes, available before it for the preview.
pub(crate) fn will_focus(store: &Store) -> Result<bool> {
    let inv = store.inventory()?;
    let plan = scouting::plan(store)?;
    let excluded = crate::evidence::excluded(store)?;
    let frame: BTreeSet<_> = plan.eligible_assets.iter().collect();
    let frame_assets: Vec<_> = inv
        .assets
        .iter()
        .filter(|a| a.kind == "still" && frame.contains(&a.id) && !excluded.contains(&a.id))
        .collect();
    let target = plan.target.min(frame_assets.len());
    let people = scouting::people(store)?;
    let pairs = sampling::owner_pairs(
        &frame_assets,
        &people,
        target / OWNER_PAIR_DIVISOR,
        sampling::pair_quota,
        &plan.seed,
    );
    Ok(focused(pairs.len(), target))
}

/// Whether a sample is focused: anyone named shares photos with the owner.
fn focused(pairs: usize, target: usize) -> bool {
    target > 0 && pairs > 0
}

/// Share of the sample per coverage category. People photos lead; document
/// and scene-only categories get no share, as they rarely support a finding
/// from the photo model: documents are read by the text step, and home, work
/// and trips come from GPS routines. Unused shares go to the weighted
/// categories first; only when those run out do zero-weight pools and then
/// the metadata fallback fill the target, so documents and scenes can still
/// be picked in a library with few people photos.
fn coverage_weights(reasons: &[&str], focus: bool) -> Vec<usize> {
    reasons
        .iter()
        .map(|reason| match *reason {
            "recurring-person" => 4,
            "dated-occasion" => 2,
            // A focused sample leaves these to GPS routines and animal review.
            "place-period" if !focus => 2,
            "animals" if !focus => 1,
            // Documents are read by the text step, not the photo model.
            _ => 0,
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn allocate(
    inv: &crate::model::Inventory,
    plan: &sampling::CandidatePlan,
    basis: &Value,
    target: usize,
    retained: &[Selected],
    reserve: &[String],
    excluded: &BTreeSet<String>,
    focus: bool,
) -> Result<(Vec<Selected>, Vec<usize>, bool, Value)> {
    let automatic = basis["version"] == crate::animals::SELECTION;
    let mut reasons = vec![
        "recurring-person",
        "place-period",
        "dated-occasion",
        "document-text",
        "general-scene",
    ];
    if automatic {
        reasons.push("animals");
    }
    let bucket_count = reasons.len();
    let frame: BTreeSet<_> = plan.eligible_assets.iter().collect();
    let assets: Vec<_> = inv
        .assets
        .iter()
        .filter(|a| a.kind == "still" && frame.contains(&a.id))
        .collect();
    let ordered_buckets: Vec<Vec<String>> =
        serde_json::from_value(basis["ordered_buckets"].clone())?;
    ensure!(
        basis["version"] == "atlas-selection-basis-1" || automatic,
        "Unsupported selection basis"
    );
    ensure!(
        ordered_buckets.len() == bucket_count,
        "Invalid frozen selection basis"
    );
    let asset_index: BTreeMap<_, _> = assets.iter().map(|a| (a.id.as_str(), *a)).collect();
    let mut tag_index = BTreeMap::<String, Vec<usize>>::new();
    for (i, bucket) in ordered_buckets.iter().enumerate() {
        for id in bucket {
            ensure!(
                asset_index.contains_key(id.as_str()),
                "Selection basis references missing source"
            );
            tag_index.entry(id.clone()).or_default().push(i);
        }
    }
    let tags = |id: &str| -> Vec<String> {
        tag_index
            .get(id)
            .into_iter()
            .flatten()
            .map(|&i| reasons[i].to_string())
            .collect()
    };
    let mut selected = retained.to_vec();
    let retained_ids: BTreeSet<_> = retained.iter().map(|s| s.asset.clone()).collect();
    for id in reserve {
        if !retained_ids.contains(id) {
            selected.push(Selected {
                asset: id.clone(),
                reason: "diversity-reserve".into(),
                coverage_tags: tags(id),
            });
        }
    }
    ensure!(
        selected.len() <= target,
        "Retained choices and reserve exceed expansion target"
    );
    let fixed_ids: Vec<_> = selected.iter().map(|s| s.asset.clone()).collect();
    let category_weights = coverage_weights(&reasons, focus);
    let desired = crate::allocation::largest_remainders(target, &category_weights);
    let mut credits = vec![0usize; bucket_count];
    let mut credit_ledger = Vec::new();
    for id in &fixed_ids {
        let options = tag_index.get(id.as_str()).cloned().unwrap_or_default();
        if let Some(i) = options
            .into_iter()
            .max_by_key(|&i| (desired[i].saturating_sub(credits[i]), std::cmp::Reverse(i)))
        {
            credits[i] += 1;
            credit_ledger.push(json!({"asset":id,"credited_to":reasons[i]}));
        } else {
            credit_ledger.push(json!({"asset":id,"credited_to":null}));
        }
    }
    let deficits: Vec<_> = (0..bucket_count)
        .map(|i| desired[i].saturating_sub(credits[i]))
        .collect();
    let weights = if deficits.iter().sum::<usize>() == 0 {
        category_weights.clone()
    } else {
        deficits
    };
    let quota = crate::allocation::largest_remainders(target - fixed_ids.len(), &weights);
    let mut used: BTreeSet<_> = fixed_ids.iter().cloned().collect();
    let mut counts = BTreeMap::<String, usize>::new();
    for a in &assets {
        if used.contains(&a.id)
            && let Some(event) = occasion(a)
        {
            *counts.entry(event).or_default() += 1;
        }
    }
    let mut filled = vec![0usize; bucket_count];
    for (i, ordered) in ordered_buckets.iter().enumerate() {
        let mut added = 0;
        for id in ordered {
            if added >= quota[i] {
                break;
            }
            if used.contains(id) || excluded.contains(id) {
                continue;
            }
            let asset = asset_index[id.as_str()];
            let event = occasion(asset);
            if event
                .as_ref()
                .is_some_and(|e| counts.get(e).copied().unwrap_or(0) >= 2)
            {
                continue;
            }
            used.insert(id.clone());
            selected.push(Selected {
                coverage_tags: tags(id),
                asset: id.clone(),
                reason: reasons[i].into(),
            });
            added += 1;
            filled[i] += 1;
            if let Some(event) = event {
                *counts.entry(event).or_default() += 1;
            }
        }
    }
    let initial_filled = filled.clone();
    let mut transfers = Vec::new();
    let mut queues: Vec<VecDeque<_>> = ordered_buckets.into_iter().map(VecDeque::from).collect();
    // Redistribute sparse quotas among discovered pools before falling back to
    // the full frame. Choose the largest coverage deficit, then fixed tie order.
    while selected.len() < target {
        // Zero-weight categories have no deficit, so they sort last: they
        // are drawn on only once the weighted pools run out.
        let mut choices: Vec<_> = (0..bucket_count).collect();
        choices.sort_by_key(|&i| {
            (
                std::cmp::Reverse(desired[i].saturating_sub(credits[i] + filled[i])),
                i,
            )
        });
        let mut found = None;
        for i in choices {
            while let Some(id) = queues[i].pop_front() {
                if used.contains(&id) || excluded.contains(&id) {
                    continue;
                }
                let asset = asset_index[id.as_str()];
                if occasion(asset)
                    .as_ref()
                    .is_some_and(|event| counts.get(event).copied().unwrap_or(0) >= 2)
                {
                    continue;
                }
                found = Some((i, id));
                break;
            }
            if found.is_some() {
                break;
            }
        }
        let Some((i, id)) = found else {
            break;
        };
        let asset = asset_index[id.as_str()];
        if let Some(event) = occasion(asset) {
            *counts.entry(event).or_default() += 1;
        }
        used.insert(id.clone());
        filled[i] += 1;
        transfers.push(json!({"asset":id,"to":reasons[i],"reason":"unused quota redistributed among available discovered pools"}));
        selected.push(Selected {
            coverage_tags: tags(&id),
            asset: id,
            reason: reasons[i].into(),
        });
    }
    let ordered = sampling::order(&assets, &plan.seed);
    let mut cap_relaxed = false;
    for relaxed in [false, true] {
        for id in &ordered {
            if selected.len() >= target {
                break;
            }
            if used.contains(id) || excluded.contains(id) {
                continue;
            }
            let asset = asset_index[id.as_str()];
            let event = occasion(asset);
            if !relaxed
                && event
                    .as_ref()
                    .is_some_and(|e| counts.get(e).copied().unwrap_or(0) >= 2)
            {
                continue;
            }
            selected.push(Selected {
                coverage_tags: tags(id),
                asset: id.clone(),
                reason: if relaxed {
                    "metadata-fallback-cap-relaxed"
                } else {
                    "metadata-quota-redistribution"
                }
                .into(),
            });
            used.insert(id.clone());
            cap_relaxed |= relaxed;
            if let Some(event) = event {
                *counts.entry(event).or_default() += 1;
            }
        }
    }
    ensure!(selected.len() == target, "Unable to fill visual target");
    let fallback: Vec<_> = selected
        .iter()
        .filter(|s| !retained_ids.contains(&s.asset) && s.reason.starts_with("metadata-"))
        .map(|s| json!({"asset":s.asset,"reason":s.reason}))
        .collect();
    let allocation = json!({"categories":reasons,"weights":coverage_weights(&reasons, focus),"total_coverage_targets":desired,"fixed_selection_credits":credits,"fixed_selection_credit_ledger":credit_ledger,"reserve_credits":if retained.is_empty(){json!(credits)}else{Value::Null},"reserve_credit_ledger":credit_ledger.iter().filter(|r|reserve.iter().any(|id|r["asset"]==*id)).collect::<Vec<_>>(),"retained_assets":retained_ids,"mandatory_selection_count":fixed_ids.len(),"non_reserve_quotas":quota,"initial_filled":initial_filled,"final_discovered_filled":filled,"transfers":transfers,"fallbacks":fallback,"occasion_cap":2,"rounding":"largest remainders; category order breaks ties","order":"month/source strata, then day/approximate-place strata, then seed/content digest; names choose the owner-with-named and named-person photos, never their order","reserve_credit_rule":"one primary credit to the greatest matching coverage deficit, then allocate remaining slots in proportion to positive deficits"});
    Ok((selected, quota, cap_relaxed, allocation))
}

pub(crate) fn save_rows(
    tx: &crate::store::WriteSession<'_>,
    sample: &VisualSample,
) -> Result<(String, String)> {
    let body = serde_json::to_string(sample)?;
    let id = digest(body.as_bytes());
    tx.insert_sample(&id, &sample.snapshot, &body)?;
    tx.set("visual_sample", &id)?;
    Ok((id, body))
}

#[cfg(test)]
mod focus_tests {
    use super::*;

    #[test]
    fn one_much_photographed_person_does_not_shrink_the_sample() {
        // One named person: four photos with the owner, yet a third of the
        // share is analysed (a 4,800-photo library at 1%).
        assert!(focused(sampling::pair_quota(1), 48));
        assert_eq!(focused_size(sampling::pair_quota(1), 48), 16);
        // Many named people: their photos plus the occasions' twentieth.
        assert_eq!(focused_size(90, 300), 90 + 15);
        // No jump from one percentage to the next in a large library.
        assert!(focused_size(84, 1200) <= 2 * focused_size(84, 600));
        assert!(!focused(0, 300));
        assert!(!focused(0, 0));
    }
}
