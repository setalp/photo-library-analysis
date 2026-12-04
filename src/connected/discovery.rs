//! Native-informed, question-specific follow-up for the normal v2 workflow.
mod priorities;

use crate::{
    connected::id,
    evidence, evidence_units, grounding, inventory,
    model::{Asset, Progress, digest},
    profile, scouting,
    store::Store,
    visual,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Instant,
};
#[derive(Serialize, Deserialize, Clone)]
pub struct Plan {
    pub version: String,
    pub revision: String,
    pub snapshot: String,
    pub original_config_digest: String,
    pub native_worker_digest: String,
    pub source_ids: Vec<String>,
    pub visual_ids: Vec<String>,
    pub max_seconds: u64,
    pub max_visual_requests: usize,
    pub max_native_requests: usize,
    pub reasons: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive: Option<Value>,
}

const VERSION: &str = "atlas-adaptive-context-4";
const PLAN_KEY: &str = "context_discovery_plan_v2";
const CHOICES_KEY: &str = "context_discovery_tranches_v2";
const PHASE: &str = "context-observe-v2";
const MAX_SOURCES: usize = 60;
const MAX_IMAGES: usize = 12;
const MAX_SECONDS: u64 = 1800;
const TRANCHE_SIZE: usize = 6;
pub(crate) fn image_limit(store: &Store, target: usize) -> Result<usize> {
    Ok(if crate::workflow::pipeline::reviewed(store)? {
        target.div_ceil(10)
    } else {
        MAX_IMAGES
    })
}
#[derive(Clone, Serialize, Deserialize)]
struct Question {
    id: String,
    kind: String,
    source_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    occasion: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    participants: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    companion_days: Option<usize>,
    #[serde(default, skip_serializing_if = "zero")]
    priority: usize,
}
fn zero(n: &usize) -> bool {
    *n == 0
}
#[derive(Clone, Serialize, Deserialize)]
struct Frozen {
    version: String,
    snapshot: String,
    config_digest: String,
    native_digest: String,
    universe: Vec<String>,
    questions: Vec<Question>,
    probe_ids: Vec<String>,
    seed: String,
    max_sources: usize,
    max_images: usize,
    max_seconds: u64,
}
#[derive(Default, Serialize, Deserialize)]
struct Decisions {
    plan_id: String,
    tranches: Vec<Vec<String>>,
    revisions: Vec<String>,
    finished: bool,
}
fn saved(store: &Store) -> Result<Option<Frozen>> {
    store.get_json(PLAN_KEY)
}
fn plan_id(p: &Frozen) -> String {
    id("adaptive-context-plan", p)
}
fn decisions(store: &Store, p: &Frozen) -> Result<Decisions> {
    let d = store
        .get_json::<Decisions>(CHOICES_KEY)?
        .unwrap_or_else(|| Decisions {
            plan_id: plan_id(p),
            ..Default::default()
        });
    ensure!(
        d.plan_id == plan_id(p),
        "Adaptive context decisions do not match their frozen plan"
    );
    Ok(d)
}
fn all_observations(store: &Store) -> Result<BTreeMap<String, Value>> {
    let mut all = visual::records(store)?;
    all.extend(records(store)?);
    Ok(all)
}
fn useful(v: &Value) -> bool {
    serde_json::from_value::<grounding::Grounded>(v.clone())
        .ok()
        .is_some_and(|g| {
            g.observation.medium == "photograph"
                && g.observation.layout == "single_scene"
                && !crate::context_observation::signals(&g).is_empty()
        })
}
fn checked(v: &Value) -> bool {
    v["observation"]["medium"] == "photograph" && v["observation"]["layout"] == "single_scene"
}
fn known_people(store: &Store) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut result = BTreeMap::<String, BTreeSet<String>>::new();
    let reviewed = crate::workflow::pipeline::reviewed(store)?;
    for p in scouting::people(store)?
        .into_iter()
        .filter(|p| !reviewed || p.label.is_some())
    {
        for f in p.faces {
            result.entry(f.asset).or_default().insert(p.id.clone());
        }
    }
    Ok(result)
}
fn solved(
    q: &Question,
    assets: &BTreeMap<&str, &Asset>,
    observed: &BTreeMap<String, Value>,
    people: &BTreeMap<String, BTreeSet<String>>,
) -> bool {
    if let Some(result) = priorities::settled(q, assets, observed) {
        return result;
    }
    if q.kind == "event" {
        return q.source_ids.iter().any(|s| {
            observed.get(s).is_some_and(|v| {
                checked(v)
                    && ["person_observations", "visible"].iter().any(|key| {
                        v["observation"][key]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|item| {
                                item["action"].as_str().or_else(|| item["detail"].as_str())
                            })
                            .filter_map(super::occasions::kind)
                            .any(|kind| {
                                q.occasion
                                    .as_deref()
                                    .is_none_or(|expected| expected == kind)
                            })
                    })
            })
        });
    }
    if q.kind == "travel" {
        if let Some(required) = q.companion_days {
            let mut pairs = BTreeMap::<(&str, &str), BTreeSet<&str>>::new();
            for source in &q.source_ids {
                if !observed.get(source).is_some_and(checked) {
                    continue;
                }
                let Some(day) = assets
                    .get(source.as_str())
                    .filter(|asset| !asset.date_conflict)
                    .and_then(|a| a.capture_day.as_deref())
                else {
                    continue;
                };
                if let Some(names) = people.get(source) {
                    for (i, left) in names.iter().enumerate() {
                        for right in names.iter().skip(i + 1) {
                            pairs.entry((left, right)).or_default().insert(day);
                        }
                    }
                }
            }
            return pairs.values().any(|dates| dates.len() >= required);
        }
        return q.source_ids.iter().any(|s| {
            observed.get(s).is_some_and(checked) && people.get(s).is_some_and(|ps| ps.len() >= 2)
        });
    }
    if q.kind == "place" || !q.participants.is_empty() {
        let mut settings = BTreeMap::<String, BTreeSet<&str>>::new();
        for source in &q.source_ids {
            if !q.participants.is_empty()
                && !people
                    .get(source)
                    .is_some_and(|names| q.participants.iter().all(|name| names.contains(name)))
            {
                continue;
            }
            let Some(day) = assets
                .get(source.as_str())
                .and_then(|a| a.capture_day.as_deref())
            else {
                continue;
            };
            let Some(g) = observed
                .get(source)
                .and_then(|v| serde_json::from_value::<grounding::Grounded>(v.clone()).ok())
            else {
                continue;
            };
            for tag in crate::context_observation::signals(&g)
                .into_keys()
                .filter(|tag| tag != "study")
            {
                settings.entry(tag).or_default().insert(day);
            }
        }
        let best = settings.values().map(BTreeSet::len).max().unwrap_or(0);
        // Contradictory equal support remains a gap. Generic study accompanies
        // school/college cues and must not create an artificial role tie.
        return best >= 2 && settings.values().filter(|days| days.len() == best).count() == 1;
    }
    q.source_ids
        .iter()
        .filter(|s| observed.get(*s).is_some_and(useful))
        .filter_map(|s| {
            assets
                .get(s.as_str())
                .and_then(|a| a.capture_day.as_deref())
        })
        .collect::<BTreeSet<_>>()
        .len()
        >= 2
}

fn venue_groups(sources: &[String], assets: &BTreeMap<&str, &Asset>) -> Vec<Vec<String>> {
    let mut groups = Vec::<([f64; 2], Vec<String>)>::new();
    for id in sources {
        let Some(a) = assets
            .get(id.as_str())
            .filter(|a| !a.date_conflict && crate::metadata::fine_gps_usable(a))
        else {
            continue;
        };
        let Some(point) = a.gps else {
            continue;
        };
        if let Some((_, ids)) = groups.iter_mut().find(|(anchor, _)| {
            crate::geography::distance_km(*anchor, point) <= crate::metadata::FINE_GPS_RADIUS_KM
        }) {
            ids.push(id.clone());
        } else {
            groups.push((point, vec![id.clone()]));
        }
    }
    groups
        .into_iter()
        .map(|(_, ids)| ids)
        .filter(|ids| {
            ids.iter()
                .filter_map(|id| assets[id.as_str()].capture_day.as_deref())
                .collect::<BTreeSet<_>>()
                .len()
                >= 2
        })
        .collect()
}

fn event_day(fact: &super::Fact, assets: &BTreeMap<&str, &Asset>) -> Option<NaiveDate> {
    use super::occasions::{stated_day, stated_month_day, unique_day};
    let printed = format!("{} {}", fact.document_date, fact.quote);
    stated_day(&fact.document_date)
        .or_else(|| unique_day(&printed))
        .or_else(|| {
            let (month, day) = stated_month_day(&printed)?;
            let captured = assets
                .get(fact.source.as_str())
                .filter(|a| !a.date_conflict)?
                .capture_day
                .as_deref()
                .and_then(super::date)?;
            (-1..=1)
                .filter_map(|n| NaiveDate::from_ymd_opt(captured.year() + n, month, day))
                .filter(|date| (*date - captured).num_days().abs() <= 180)
                .min_by_key(|date| (*date - captured).num_days().abs())
        })
}

fn eligible_primary_exclusions(store: &Store) -> Result<BTreeSet<String>> {
    let mut excluded = evidence::excluded(store)?;
    if let Some(s) = store.get("visual_sample")? {
        let body: String = store
            .db
            .query_row("SELECT body FROM samples WHERE id=?", [s], |r| r.get(0))?;
        let sample: profile::VisualSample = serde_json::from_str(&body)?;
        excluded.extend(sample.selected.into_iter().map(|s| s.asset));
    }
    Ok(excluded)
}
fn make_plan(store: &Store) -> Result<Frozen> {
    let inv = evidence::active_inventory(store)?;
    let units = evidence_units::build(&inv);
    let assets: BTreeMap<_, _> = inv.assets.iter().map(|a| (a.id.as_str(), a)).collect();
    let observed = visual::records(store)?;
    let excluded = eligible_primary_exclusions(store)?;
    let mut universe: Vec<_> = inv
        .assets
        .iter()
        .filter(|a| {
            a.kind == "still"
                && a.origin != "possible_screenshot"
                && !excluded.contains(&a.id)
                && !observed.contains_key(&a.id)
        })
        .map(|a| a.id.clone())
        .collect();
    universe.sort();
    let frame: BTreeSet<_> = universe.iter().cloned().collect();
    let people = known_people(store)?;
    let focused = crate::execution::unattended(store)?;
    let mut questions = vec![];
    for period in units
        .places
        .iter()
        .flat_map(|p| p.periods.iter())
        .filter(|p| p.first != p.last)
    {
        let fine = if focused {
            venue_groups(&period.source_ids, &assets)
        } else {
            vec![]
        };
        if fine.len() > 1 {
            for sources in fine {
                questions.push(Question {
                    id: id("fine-venue-context", (&period.id, &sources)),
                    kind: "place".into(),
                    source_ids: sources,
                    occasion: None,
                    participants: vec![],
                    companion_days: None,
                    priority: 0,
                });
            }
        } else {
            questions.push(Question {
                id: period.id.clone(),
                kind: "place".into(),
                source_ids: period.source_ids.clone(),
                occasion: None,
                participants: vec![],
                companion_days: None,
                priority: 0,
            });
        }
    }
    for episode in &units.episodes {
        if episode.away_candidate {
            questions.push(Question {
                id: episode.id.clone(),
                kind: "travel".into(),
                source_ids: episode.source_ids.clone(),
                occasion: None,
                participants: vec![],
                companion_days: focused.then(|| {
                    episode
                        .source_ids
                        .iter()
                        .filter_map(|s| assets.get(s.as_str())?.capture_day.as_deref())
                        .collect::<BTreeSet<_>>()
                        .len()
                        .clamp(1, 2)
                }),
                priority: 0,
            });
        }
    }
    let reviewed = crate::workflow::pipeline::reviewed(store)?;
    for p in scouting::people(store)?
        .into_iter()
        .filter(|p| !reviewed || p.label.is_some())
    {
        let mut sources: Vec<_> = p.faces.iter().map(|f| f.asset.clone()).collect();
        sources.sort();
        sources.dedup();
        if sources.len() >= 2 {
            questions.push(Question {
                id: id("person-context", &sources),
                kind: "people".into(),
                source_ids: sources,
                occasion: None,
                participants: vec![],
                companion_days: None,
                priority: 0,
            });
        }
    }
    if focused {
        let mut pairs = BTreeMap::<(&str, &str), Vec<String>>::new();
        for (source, names) in &people {
            for (i, left) in names.iter().enumerate() {
                for right in names.iter().skip(i + 1) {
                    pairs.entry((left, right)).or_default().push(source.clone());
                }
            }
        }
        for ((left, right), sources) in pairs {
            let days = sources
                .iter()
                .filter_map(|s| {
                    assets
                        .get(s.as_str())
                        .filter(|a| !a.date_conflict)?
                        .capture_day
                        .as_deref()
                })
                .collect::<BTreeSet<_>>();
            if days.len() >= 2 {
                questions.push(Question {
                    id: id("named-pair-context", (&sources, left, right)),
                    kind: "people".into(),
                    source_ids: sources,
                    occasion: None,
                    participants: vec![left.into(), right.into()],
                    companion_days: None,
                    priority: 0,
                });
            }
        }
    }
    if reviewed {
        let ocr = crate::verification::records(store)?;
        let mut days = BTreeMap::<chrono::NaiveDate, Vec<String>>::new();
        for asset in inv.assets.iter().filter(|a| !a.date_conflict) {
            if let Some(day) = asset.capture_day.as_deref().and_then(super::date) {
                days.entry(day).or_default().push(asset.id.clone());
            }
        }
        for fact in super::extraction::records(store, &ocr)? {
            if fact.kind != "event" || fact.confidence.is_some_and(|c| c < 0.8) {
                continue;
            }
            if let Some(day) = if focused {
                event_day(&fact, &assets)
            } else {
                super::occasions::stated_day(&fact.document_date)
            } {
                let sources = (-1..=1)
                    .filter_map(|n| day.checked_add_signed(chrono::Duration::days(n)))
                    .filter_map(|d| days.get(&d))
                    .flatten()
                    .cloned()
                    .collect::<Vec<_>>();
                if !sources.is_empty() {
                    questions.push(Question {
                        id: id("event-date-context", (&fact.id, day.to_string())),
                        kind: "event".into(),
                        source_ids: sources,
                        occasion: super::occasions::kind(&format!("{} {}", fact.label, fact.value))
                            .map(str::to_owned),
                        participants: vec![],
                        companion_days: None,
                        priority: 0,
                    });
                }
            }
        }
    }
    if reviewed && focused {
        priorities::add(store, &units, &assets, &people, &observed, &mut questions)?;
    }
    questions.retain(|q| {
        !solved(q, &assets, &observed, &people) && q.source_ids.iter().any(|s| frame.contains(s))
    });
    questions.sort_by_key(|q| q.id.clone());
    let seed = store
        .get("candidates")?
        .unwrap_or_else(|| "context2".into());
    let max_images = if reviewed {
        image_limit(store, scouting::plan(store)?.target)?
    } else {
        MAX_IMAGES
    };
    let max_sources = MAX_SOURCES.max(max_images.saturating_mul(3));
    let mut p = Frozen {
        version: VERSION.into(),
        snapshot: inv.snapshot,
        config_digest: digest(store.get("visual_config")?.unwrap_or_default().as_bytes()),
        native_digest: String::new(),
        universe,
        questions,
        probe_ids: vec![],
        seed,
        max_sources,
        max_images,
        max_seconds: MAX_SECONDS.max((max_images as u64).saturating_mul(90)),
    };
    // The probe selection uses all already-known native evidence, then covers
    // unexplored questions. Missing faces do not penalize place/function probes.
    p.probe_ids = select(store, &p, &p.universe, max_sources, &BTreeSet::new(), false)?;
    Ok(p)
}

/// Balanced per-question selection, independent of claim/name/display order.
/// Visual selection happens only after probes; companion frames require faces,
/// while empty rooms and signs remain valid place candidates.
fn select(
    store: &Store,
    p: &Frozen,
    universe: &[String],
    limit: usize,
    used: &BTreeSet<String>,
    visual: bool,
) -> Result<Vec<String>> {
    let inv = evidence::active_inventory(store)?;
    let assets: BTreeMap<_, _> = inv.assets.iter().map(|a| (a.id.as_str(), a)).collect();
    let excluded = evidence::excluded(store)?;
    let frame: BTreeSet<_> = universe
        .iter()
        .filter(|s| !excluded.contains(*s) && !used.contains(*s))
        .cloned()
        .collect();
    let faces = scouting::records(store, "faces")?;
    let ocr = scouting::records(store, "ocr")?;
    let institution_names = if crate::workflow::pipeline::reviewed(store)? {
        super::extraction::records(store, &crate::verification::records(store)?)?
            .into_iter()
            .filter(|f| {
                matches!(f.kind.as_str(), "employment" | "education")
                    && f.confidence.is_some_and(|n| n >= 0.8)
            })
            .filter(|f| {
                let role = f.label.to_lowercase();
                ["employer", "institution", "university", "school", "college"]
                    .iter()
                    .any(|word| role.contains(word))
            })
            .map(|f| f.value.trim().to_lowercase())
            .filter(|s| (8..=90).contains(&s.len()) && s.split_whitespace().count() >= 2)
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let people = known_people(store)?;
    let observed = all_observations(store)?;
    let focused = crate::execution::unattended(store)?;
    let mut queues = BTreeMap::<String, Vec<(String, Vec<String>)>>::new();
    let mut priority = BTreeMap::new();
    let mut pair_questions = BTreeSet::new();
    for q in &p.questions {
        if solved(q, &assets, &observed, &people) {
            continue;
        }
        let mut candidates: Vec<_> = q
            .source_ids
            .iter()
            .filter(|s| frame.contains(*s) && !observed.contains_key(*s))
            .cloned()
            .collect();
        candidates.retain(|s| {
            !visual
                || matches!(
                    q.kind.as_str(),
                    "place" | "event" | priorities::SITE | priorities::BEFORE | priorities::AFTER
                )
                || people.get(s).is_some_and(|ps| {
                    q.participants.is_empty() || q.participants.iter().all(|p| ps.contains(p))
                })
        });
        priority.insert(q.id.as_str(), q.priority);
        if !q.participants.is_empty() {
            pair_questions.insert(q.id.as_str());
        }
        let trip_examples: Vec<_> = if q.companion_days.is_some() {
            q.source_ids
                .iter()
                .filter(|id| observed.get(*id).is_some_and(checked))
                .filter_map(|id| people.get(id))
                .filter(|names| names.len() >= 2)
                .collect()
        } else {
            vec![]
        };
        candidates.sort_by_cached_key(|s| {
            let person_count = people.get(s).map_or(0, BTreeSet::len);
            let native_count = faces
                .get(s)
                .and_then(|b| b["faces"].as_array())
                .map_or(0, Vec::len);
            let text = ocr
                .get(s)
                .map(|b| {
                    b["ocr"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v["text"].as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_lowercase()
                })
                .unwrap_or_default();
            let sign = [
                "university",
                "school",
                "college",
                "office",
                "reception",
                "campus",
                "library",
                "restaurant",
                "hotel",
                "विद्यालय",
                "कार्यालय",
            ]
            .iter()
            .any(|w| text.contains(w));
            let pair_focus = matches!(
                q.kind.as_str(),
                priorities::RELATIONSHIP | priorities::OUTSIDE
            );
            let caption_cue = pair_focus
                && assets[s.as_str()]
                    .metadata
                    .values
                    .iter()
                    .filter(|v| matches!(v.field.as_str(), "title" | "description"))
                    .filter_map(|v| v.value.as_str())
                    .any(priorities::relationship_cue);
            let value = if matches!(q.kind.as_str(), "place" | priorities::SITE) {
                let literal_match = institution_names.iter().any(|name| text.contains(name));
                usize::from(sign) * 6
                    + usize::from(literal_match) * 6
                    + usize::from(!text.is_empty() && text.len() < 800) * 2
                    + usize::from(assets[s.as_str()].origin == "possible_camera")
                    + if focused { person_count.min(2) * 2 } else { 0 }
            } else {
                let same_companions = people.get(s).is_some_and(|names| {
                    trip_examples
                        .iter()
                        .any(|known| known.intersection(names).take(2).count() == 2)
                });
                person_count.min(3) * 5
                    + native_count.min(3)
                    + usize::from(pair_focus && native_count == 2) * 8
                    + usize::from(pair_focus && priorities::relationship_cue(&text)) * 14
                    + usize::from(caption_cue) * 14
                    + usize::from(!text.is_empty())
                    + usize::from(same_companions) * 12
                    + usize::from(!q.participants.is_empty() && sign) * 6
                    + usize::from(
                        focused
                            && q.kind == "event"
                            && super::occasions::caption_event(assets[s.as_str()]),
                    ) * 6
            };
            (
                std::cmp::Reverse(value),
                digest(format!("{}/{}/{}", p.seed, q.id, s).as_bytes()),
            )
        });
        // Take independent dates first, including dates not already selected in
        // the current question. A single burst cannot consume both useful slots.
        let mut dates: BTreeSet<_> = used
            .iter()
            .filter(|s| q.source_ids.contains(*s))
            .filter_map(|s| assets.get(s.as_str()).and_then(|a| a.capture_day.clone()))
            .collect();
        if focused {
            dates.extend(
                q.source_ids
                    .iter()
                    .filter(|s| observed.get(*s).is_some_and(checked))
                    .filter_map(|s| {
                        assets
                            .get(s.as_str())
                            .filter(|a| !a.date_conflict)?
                            .capture_day
                            .clone()
                    }),
            );
        }
        let mut diverse = vec![];
        let mut same_day = vec![];
        for s in candidates {
            if let Some(day) = assets[s.as_str()].capture_day.as_ref() {
                if dates.insert(day.clone()) {
                    diverse.push(s);
                } else {
                    same_day.push(s);
                }
            } else {
                same_day.push(s);
            }
        }
        diverse.extend(same_day);
        if !diverse.is_empty() {
            queues
                .entry(q.kind.clone())
                .or_default()
                .push((q.id.clone(), diverse));
        }
    }
    for qs in queues.values_mut() {
        qs.sort_by_cached_key(|(qid, _)| {
            (
                std::cmp::Reverse(priority.get(qid.as_str()).copied().unwrap_or(0)),
                !pair_questions.contains(qid.as_str()),
                digest(format!("{}/{qid}", p.seed).as_bytes()),
            )
        });
    }
    let mut selected = vec![];
    let mut chosen = used.clone();
    let mut per_question = BTreeMap::<String, usize>::new();
    // Travel/places/people receive one question each per round. No question
    // consumes more than two images in a visual tranche.
    for round in 0..p.max_sources {
        let mut changed = false;
        for kind in priorities::KINDS
            .iter()
            .copied()
            .chain(["travel", "place", "people", "event"])
        {
            let Some(qs) = queues.get_mut(kind) else {
                continue;
            };
            if qs.is_empty() {
                continue;
            }
            let start = round % qs.len();
            let mut kind_added = false;
            for offset in 0..qs.len() {
                let i = (start + offset) % qs.len();
                let (qid, ids) = &mut qs[i];
                if visual && per_question.get(qid).copied().unwrap_or(0) >= 2 {
                    continue;
                }
                while !ids.is_empty() {
                    let s = ids.remove(0);
                    if chosen.insert(s.clone()) {
                        *per_question.entry(qid.clone()).or_default() += 1;
                        selected.push(s);
                        changed = true;
                        kind_added = true;
                        break;
                    }
                }
                if kind_added {
                    break;
                }
            }
            if selected.len() >= limit {
                return Ok(selected);
            }
        }
        if !changed {
            break;
        }
    }
    Ok(selected)
}

pub fn preview(store: &Store) -> Result<Plan> {
    let _snapshot = store.snapshot()?;
    let p = saved(store)?.map_or_else(|| make_plan(store), Ok)?;
    let d = decisions(store, &p)?;
    let mut reasons = BTreeMap::new();
    for s in &p.probe_ids {
        reasons.insert(
            s.clone(),
            p.questions
                .iter()
                .filter(|q| q.source_ids.contains(s))
                .map(|q| format!("{} context for {}", q.kind, q.id))
                .collect(),
        );
    }
    let targeted: BTreeMap<_, _> = priorities::KINDS
        .iter()
        .map(|kind| {
            (
                *kind,
                p.questions.iter().filter(|q| q.kind == *kind).count(),
            )
        })
        .collect();
    Ok(Plan {
        version: p.version.clone(),
        revision: profile::revision(store)?,
        snapshot: p.snapshot.clone(),
        original_config_digest: p.config_digest.clone(),
        native_worker_digest: p.native_digest.clone(),
        source_ids: p.probe_ids.clone(),
        visual_ids: d.tranches.into_iter().flatten().collect(),
        max_seconds: p.max_seconds,
        max_visual_requests: p.max_images,
        max_native_requests: p.max_sources * 2,
        reasons,
        adaptive: Some(
            json!({"policy":p.version,"candidate_sources":p.universe.len(),"questions":p.questions.len(),"maximum_tranches":2,"target_questions":targeted,"visual_selection":"after native probes; saved per tranche"}),
        ),
    })
}
pub fn records(store: &Store) -> Result<BTreeMap<String, Value>> {
    let _snapshot = store.snapshot()?;
    let Some(p) = saved(store)? else {
        return Ok(BTreeMap::new());
    };
    visual::supplemental_records(store, PHASE, Some(&plan_id(&p)))
}
pub fn status(store: &Store) -> Result<Value> {
    let _snapshot = store.snapshot()?;
    let Some(p) = saved(store)? else {
        return Ok(json!({"state":"not_started"}));
    };
    let d = decisions(store, &p)?;
    let excluded = evidence::excluded(store)?;
    let version = plan_id(&p);
    let (mut nd, mut nf, mut ne) = (0, 0, 0);
    for s in &p.probe_ids {
        if excluded.contains(s) {
            ne += 2;
            continue;
        }
        for stage in ["faces", "ocr"] {
            let status: Option<String> = store
                .db
                .query_row(
                    "SELECT CASE WHEN status='failed' AND ? AND attempts<2 THEN 'pending' ELSE status END FROM observations WHERE asset=? AND stage=?",
                    params![crate::execution::enabled(store)?, s, stage],
                    |r| r.get(0),
                )
                .optional()?;
            match status.as_deref() {
                Some("done") => nd += 1,
                Some("failed" | "blocked") => nf += 1,
                _ => {}
            }
        }
    }
    let selected: Vec<_> = d.tranches.iter().flatten().collect();
    let (mut vd, mut vf, mut ve) = (0, 0, 0);
    for s in &selected {
        if excluded.contains(*s) {
            ve += 1;
            continue;
        }
        let status: Option<String> = store
            .db
            .query_row(
                "SELECT CASE WHEN status='failed' AND ? AND attempts<2 THEN 'pending' ELSE status END FROM visual_jobs WHERE phase=? AND version=? AND asset=?",
                params![crate::execution::enabled(store)?, PHASE, version, s],
                |r| r.get(0),
            )
            .optional()?;
        match status.as_deref() {
            Some("done") => vd += 1,
            Some("failed" | "blocked") => vf += 1,
            _ => {}
        }
    }
    let elapsed:i64=store.db.query_row("SELECT COALESCE(sum(COALESCE(elapsed_ms,240000)),0) FROM runtime_ledger WHERE phase LIKE 'context2-%'",[],|r|r.get(0))?;
    let terminal =
        d.finished && nd + nf + ne == p.probe_ids.len() * 2 && vd + vf + ve == selected.len();
    let unresolved = if terminal {
        let inv = evidence::active_inventory(store)?;
        let assets = inv.assets.iter().map(|a| (a.id.as_str(), a)).collect();
        let observed = all_observations(store)?;
        let people = known_people(store)?;
        p.questions
            .iter()
            .filter(|q| !solved(q, &assets, &observed, &people))
            .count()
    } else {
        p.questions.len()
    };
    let halt = store.get("context_discovery_v2_halt")?;
    let state = if terminal {
        if nf + vf > 0 || (unresolved > 0 && !crate::execution::enabled(store)?) {
            "complete_with_gaps"
        } else {
            "complete"
        }
    } else if halt.as_deref() == Some("budget_exhausted") {
        "budget_exhausted"
    } else {
        "pending"
    };
    Ok(
        json!({"state":state,"native_done":nd,"native_failed":nf,"native_excluded":ne,"native_total":p.probe_ids.len()*2,"image_done":vd,"image_failed":vf,"image_excluded":ve,"image_total":selected.len(),"max_visual_requests":p.max_images * if crate::execution::enabled(store)? {2} else {1},"max_native_requests":p.max_sources*2 * if crate::execution::enabled(store)? {2} else {1},"max_seconds":p.max_seconds,"charged_seconds":elapsed as f64/1000.,"plan_id":version,"tranches":d.tranches.len(),"visual_selection_finished":d.finished,"questions":p.questions.len(),"unresolved_questions":unresolved}),
    )
}
fn room(store: &Store, p: &Frozen, reserve: u64) -> Result<bool> {
    if crate::execution::enabled(store)? {
        return Ok(true);
    }
    if status(store)?["charged_seconds"].as_f64().unwrap_or(0.) + reserve as f64
        > p.max_seconds as f64
    {
        store.write(|tx| tx.set("context_discovery_v2_halt", "budget_exhausted"))?;
        Ok(false)
    } else {
        Ok(true)
    }
}
fn progress(
    store: &Store,
    start: Instant,
    images: bool,
    send: &mut impl FnMut(Progress),
) -> Result<()> {
    let s = status(store)?;
    let kind = if images { "image" } else { "native" };
    send(Progress {
        stage: if images {
            "Context scenes"
        } else {
            "Context discovery"
        }
        .into(),
        completed: (s[format!("{kind}_done")].as_u64().unwrap_or(0)
            + s[format!("{kind}_failed")].as_u64().unwrap_or(0)) as usize,
        total: s[format!("{kind}_total")].as_u64().unwrap_or(0) as usize,
        reused: 0,
        failed: s[format!("{kind}_failed")].as_u64().unwrap_or(0) as usize,
        elapsed_seconds: start.elapsed().as_secs_f64(),
    });
    Ok(())
}

pub fn run(
    store: &Store,
    native: &Path,
    inference: &Path,
    model: &Path,
    mut send: impl FnMut(Progress),
) -> Result<Value> {
    let config_string = store
        .get("visual_config")?
        .context("Run original observations before context discovery")?;
    let config: visual::Config = serde_json::from_str(&config_string)?;
    let native_digest = visual::file_digest(native)?;
    let p = if let Some(p) = saved(store)? {
        ensure!(
            p.version == VERSION
                && p.config_digest == digest(config_string.as_bytes())
                && p.native_digest == native_digest,
            "Adaptive context contract/pins changed; use a new run"
        );
        p
    } else {
        let tx = store.edit()?;
        let mut p = make_plan(store)?;
        p.native_digest = native_digest;
        tx.set(PLAN_KEY, &serde_json::to_string(&p)?)?;
        tx.commit()?;
        p
    };
    let version = plan_id(&p);
    let start = Instant::now();
    store.write(|tx| Ok(tx.execute("UPDATE observations SET status='failed',error='Interrupted bounded context probe' WHERE status='running' AND request_id IN (SELECT detail FROM runtime_ledger WHERE phase='context2-native')",[])?))?;
    crate::execution::recover_interrupted_jobs(
        store,
        "UPDATE visual_jobs SET status='failed',error='Interrupted bounded context image' WHERE phase=? AND version=? AND status IN ('running','queued')",
        params![PHASE, version],
    )?;
    store.write(|tx| Ok(tx.execute("UPDATE runtime_ledger SET elapsed_ms=CASE WHEN phase='context2-native' THEN 90000 ELSE 240000 END,status='interrupted_upper_bound' WHERE phase LIKE 'context2-%' AND status='running'",[])?))?;
    let s = status(store)?;
    if ["complete", "complete_with_gaps", "budget_exhausted"]
        .contains(&s["state"].as_str().unwrap_or(""))
    {
        return Ok(s);
    }
    ensure!(
        visual::file_digest(inference)? == config.worker_digest
            && digest(&serde_json::to_vec(&visual::fingerprint_model(model)?)?)
                == config.model_digest,
        "Pinned inference worker/model changed"
    );
    let inv = store.inventory()?;
    ensure!(
        inv.snapshot == p.snapshot,
        "Inventory changed after context freeze"
    );
    if s["native_done"].as_u64().unwrap_or(0)
        + s["native_failed"].as_u64().unwrap_or(0)
        + s["native_excluded"].as_u64().unwrap_or(0)
        < p.probe_ids.len() as u64 * 2
    {
        if !room(store, &p, 240)? {
            return status(store);
        }
        let mut worker = visual::measured(
            store,
            "context2-native-startup",
            "native probe worker",
            || Worker::start(native, &[]),
        )?;
        ensure!(
            store.get("scout_version")?.as_deref() == Some(worker.version.as_str()),
            "Native worker version changed"
        );
        if crate::execution::unattended(store)? {
            let excluded = evidence::excluded(store)?;
            let active: Vec<_> = p
                .probe_ids
                .iter()
                .filter(|id| !excluded.contains(*id))
                .cloned()
                .collect();
            for _ in 0..2 {
                scouting::run_context_probes(store, &mut worker, &active, |mut update| {
                    update.stage = "Context native discovery".into();
                    send(update)
                })?;
            }
        } else {
            for source in &p.probe_ids {
                for stage in ["faces", "ocr"] {
                    if evidence::excluded(store)?.contains(source) {
                        continue;
                    }
                    let exists: i64 = store.db.query_row(
                    "SELECT count(*) FROM observations WHERE asset=? AND stage=? AND (?=0 OR status='done' OR attempts>=2)",
                    params![source, stage,crate::execution::enabled(store)?],
                    |r| r.get(0),
                )?;
                    if exists > 0 {
                        continue;
                    }
                    if !room(store, &p, 90)? {
                        return status(store);
                    }
                    let asset = inv
                        .assets
                        .iter()
                        .find(|a| a.id == *source)
                        .context("Missing context source")?;
                    let request = digest(format!("{source}/{stage}/{}", worker.version).as_bytes());
                    store.write(|tx| Ok(tx.execute("INSERT INTO observations(request_id,asset,stage,version,status,attempts) VALUES(?,?,?,?,'running',1) ON CONFLICT(request_id) DO UPDATE SET status='running',attempts=observations.attempts+1",params![request,source,stage,worker.version])?))?;
                    let result = visual::measured(store, "context2-native", &request, || {
                        let original = inventory::extract(store, asset)?;
                        let result=worker.request(&json!({"operation":"scout","path":original.path(),"faces":stage=="faces","ocr":stage=="ocr"}),90)?;
                        scouting::checked_native(store, result, stage)
                    });
                    match result {
                        Ok(body) => {
                            store.write(|tx| {
                                Ok(tx.execute(
                                "UPDATE observations SET status='done',body=? WHERE request_id=?",
                                params![body.to_string(), request],
                            )?)
                            })?;
                        }
                        Err(e) => {
                            if e.is::<crate::worker::OcrUnavailable>()
                                || (crate::execution::enabled(store)?
                                    && inventory::source_access(&e))
                            {
                                inventory::defer_source(store, "observations", &request)?;
                                return Err(e);
                            }
                            store.write(|tx| {
                                Ok(tx.execute(
                            "UPDATE observations SET status='failed',error=? WHERE request_id=?",
                            params![e.to_string(), request],
                        )?)
                            })?;
                        }
                    }
                    progress(store, start, false, &mut send)?;
                    if !worker.is_alive()? {
                        return status(store);
                    }
                }
            }
        }
    }
    // Commit canonical identity attachment after new native evidence, before
    // expensive selection and inference consume those identities.
    scouting::freeze_identity_base(store)?;
    let mut d = decisions(store, &p)?;
    let document_clues =
        crate::workflow::document_clues(store, &crate::verification::records(store)?)?;
    let mut worker: Option<Worker> = None;
    loop {
        let selected: BTreeSet<_> = d.tranches.iter().flatten().cloned().collect();
        let excluded = evidence::excluded(store)?;
        let mut pending = vec![];
        for source in &selected {
            if excluded.contains(source) {
                continue;
            }
            let exists: i64 = store.db.query_row(
                "SELECT count(*) FROM visual_jobs WHERE phase=? AND version=? AND asset=? AND (?=0 OR status IN ('done','blocked') OR attempts>=2)",
                params![PHASE, version, source,crate::execution::enabled(store)?],
                |r| r.get(0),
            )?;
            if exists == 0 {
                pending.push(source.clone());
            }
        }
        if pending.is_empty() {
            if d.finished {
                break;
            }
            if d.tranches.len() >= 2 || selected.len() >= p.max_images {
                d.finished = true;
                store.write(|tx| tx.set(CHOICES_KEY, &serde_json::to_string(&d)?))?;
                break;
            }
            let tx = store.edit()?;
            let next = select(
                store,
                &p,
                &p.probe_ids,
                p.max_images
                    .div_ceil(2)
                    .max(TRANCHE_SIZE)
                    .min(p.max_images - selected.len()),
                &selected,
                true,
            )?;
            if next.is_empty() {
                d.finished = true;
                tx.set(CHOICES_KEY, &serde_json::to_string(&d)?)?;
                tx.commit()?;
                break;
            }
            d.tranches.push(next);
            d.revisions.push(profile::revision(store)?);
            tx.set(CHOICES_KEY, &serde_json::to_string(&d)?)?;
            tx.commit()?;
            continue;
        }
        for source in pending {
            if evidence::excluded(store)?.contains(&source) {
                continue;
            }
            if !room(store, &p, 480)? {
                return status(store);
            }
            if worker.is_none() {
                worker = Some(visual::measured(
                    store,
                    "context2-model-startup",
                    "pinned local model",
                    || {
                        Worker::start(
                            inference,
                            &["--model".into(), model.to_string_lossy().into_owned()],
                        )
                    },
                )?);
            }
            let job = id("adaptive-context-image", (&version, &source));
            let asset = inv
                .assets
                .iter()
                .find(|a| a.id == source)
                .context("Missing context image")?;
            let faces = scouting::faces(store)?
                .into_iter()
                .filter(|f| f.asset == source)
                .collect::<Vec<_>>();
            let ocr = crate::verification::records(store)?
                .remove(&source)
                .unwrap_or_else(|| json!({"ocr":[]}));
            let mut context = crate::workflow::image_context(store, &faces, &ocr)?;
            crate::workflow::add_document_clues(&mut context, document_clues.get(&source));
            store.write(|tx| Ok(tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context) VALUES(?,?,?,?,'queued',0,?) ON CONFLICT(id) DO UPDATE SET status='queued'",params![job,source,PHASE,version,context.to_string()])?))?;
            if crate::execution::enabled(store)? {
                store.write(|tx| {
                    Ok(tx.execute(
                        "UPDATE visual_jobs SET attempts=attempts+1 WHERE id=?",
                        [&job],
                    )?)
                })?;
            }
            let result = (|| -> Result<Value> {
                let original = visual::measured(store, "context2-source", &job, || {
                    inventory::extract(store, asset)
                })?;
                let request = json!({"id":job,"image":original.path(),"prompt":crate::workflow::observation_prompt(store,&context)?,"schema":crate::workflow::observation_schema(store,&context)?.to_string(),"max_tokens":config.max_tokens});
                ensure!(
                    room(store, &p, 480)?,
                    "Context allowance cannot cover preflight and generation"
                );
                let measurement = visual::measured(store, "context2-preflight", &job, || {
                    worker
                        .as_mut()
                        .unwrap()
                        .request(&json!({"measure":[request.clone()]}), 240)
                })?;
                let m = &measurement["measurements"][0];
                ensure!(
                    m["id"] == job
                        && m["error"].is_null()
                        && m["input_tokens"]
                            .as_i64()
                            .is_some_and(|n| n > 0 && n <= config.max_input_tokens),
                    "Invalid or oversized context measurement"
                );
                ensure!(
                    room(store, &p, 240)?,
                    "Context allowance exhausted before generation"
                );
                store.write(|tx| Ok(tx.execute(
                    "UPDATE visual_jobs SET status='running',attempts=attempts+?,input_tokens=? WHERE id=?",
                    params![if crate::execution::enabled(store)? {0} else {1},m["input_tokens"].as_i64(), job],
                )?))?;
                let response = visual::measured(store, "context2-image", &job, || {
                    worker
                        .as_mut()
                        .unwrap()
                        .request(&json!({"batch":[request]}), 240)
                });
                let response = match response {
                    Ok(response) => response,
                    Err(error) => {
                        visual::save_response(store, &job, &json!({"error":error.to_string()}))?;
                        return Err(error);
                    }
                };
                if !response["results"]
                    .as_array()
                    .is_some_and(|r| r.len() == 1 && r[0]["id"] == job)
                {
                    visual::save_response(
                        store,
                        &job,
                        &json!({"error":"Missing/incorrect context attribution","response":response}),
                    )?;
                    anyhow::bail!("Missing/incorrect context attribution");
                }
                let row = &response["results"][0];
                visual::save_response(store, &job, row)?;
                ensure!(row["error"].is_null(), "Context worker failed");
                Ok(serde_json::to_value(
                    crate::workflow::validate_observation(store, &row["body"], &context)?,
                )?)
            })();
            let result = match result {
                Err(e)
                    if !crate::execution::unattended(store)?
                        && crate::execution::enabled(store)?
                        && inventory::source_access(&e) =>
                {
                    inventory::defer_source(store, "visual_jobs", &job)?;
                    return Err(e);
                }
                other => other,
            };
            visual::save_result(store, &job, result)?;
            progress(store, start, true, &mut send)?;
            if !worker.as_mut().unwrap().is_alive()? {
                return status(store);
            }
        }
    }
    status(store)
}

#[cfg(test)]
mod targeted_follow_up_tests {
    use super::*;

    fn photo(id: &str, day: &str, lat: f64) -> Asset {
        Asset {
            id: id.into(),
            kind: "still".into(),
            copies: vec![],
            metadata: Default::default(),
            capture_day: Some(day.into()),
            capture_utc: None,
            date_conflict: false,
            gps: Some([lat, 72.0]),
            gps_conflict: false,
            origin: "possible_camera".into(),
        }
    }

    #[test]
    fn trip_requires_the_same_named_pair_across_independent_days() {
        let a = photo("a", "2025-04-01", 19.0);
        let b = photo("b", "2025-04-02", 19.0);
        let assets = BTreeMap::from([("a", &a), ("b", &b)]);
        let checked = json!({"observation":{"medium":"photograph","layout":"single_scene"}});
        let observed = BTreeMap::from([("a".into(), checked.clone()), ("b".into(), checked)]);
        let question = Question {
            id: "trip".into(),
            kind: "travel".into(),
            source_ids: vec!["a".into(), "b".into()],
            occasion: None,
            participants: vec![],
            companion_days: Some(2),
            priority: 0,
        };
        let people = BTreeMap::from([
            (
                "a".into(),
                BTreeSet::from(["owner".into(), "guest-a".into()]),
            ),
            (
                "b".into(),
                BTreeSet::from(["owner".into(), "guest-b".into()]),
            ),
        ]);
        assert!(!solved(&question, &assets, &observed, &people));
        let mut people = people;
        people.get_mut("b").unwrap().insert("guest-a".into());
        assert!(solved(&question, &assets, &observed, &people));
    }

    #[test]
    fn nearby_recurring_venues_get_separate_questions() {
        let a = photo("a", "2025-04-01", 19.0);
        let b = photo("b", "2025-04-02", 19.0002);
        let c = photo("c", "2025-04-01", 19.005);
        let d = photo("d", "2025-04-02", 19.0052);
        let assets = BTreeMap::from([("a", &a), ("b", &b), ("c", &c), ("d", &d)]);
        let ids = ["a", "b", "c", "d"].map(str::to_owned);
        assert_eq!(
            venue_groups(&ids, &assets),
            [vec!["a", "b"], vec!["c", "d"]]
        );
    }
}
