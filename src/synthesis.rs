//! Deterministic topic coverage over saved evidence, independent of display names.
use crate::{model::Asset, scouting::Person};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const DOMAINS: [&str; 7] = [
    "documents",
    "activities",
    "people",
    "groups",
    "places",
    "occasions",
    "changes",
];

#[derive(Clone, Debug)]
pub struct Group {
    pub domain: String,
    pub focus: String,
    pub assets: Vec<String>,
    pub statistics: Value,
}

/// Round-robin prevents a populous domain from consuming the whole budget.
/// Within each domain favor new sources, then support across capture days.
pub fn balanced(
    mut groups: Vec<Group>,
    assets: &BTreeMap<String, &Asset>,
    limit: usize,
) -> Vec<Group> {
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    while selected.len() < limit && !groups.is_empty() {
        let before = selected.len();
        for domain in DOMAINS {
            if selected.len() == limit {
                break;
            }
            let best = groups
                .iter()
                .enumerate()
                .filter(|(_, g)| g.domain == domain)
                .max_by(|(_, a), (_, b)| {
                    let score = |g: &Group| {
                        let days: BTreeSet<_> = g
                            .assets
                            .iter()
                            .filter_map(|id| assets.get(id).and_then(|a| a.capture_day.as_deref()))
                            .collect();
                        (
                            g.assets.iter().filter(|id| !seen.contains(*id)).count(),
                            days.len(),
                            g.assets.len(),
                        )
                    };
                    score(a).cmp(&score(b)).then_with(|| b.focus.cmp(&a.focus))
                })
                .map(|(i, _)| i);
            if let Some(i) = best {
                let group = groups.remove(i);
                seen.extend(group.assets.iter().cloned());
                selected.push(group);
            }
        }
        if selected.len() == before {
            break;
        }
    }
    selected
}

/// Prefer uncovered sources and distinct dates, retaining both ends of a period.
pub fn examples(
    group: &Group,
    assets: &BTreeMap<String, &Asset>,
    used: &BTreeSet<String>,
    limit: usize,
) -> Vec<String> {
    let mut all = group.assets.clone();
    all.sort_by(|a, b| {
        assets[a]
            .capture_day
            .cmp(&assets[b].capture_day)
            .then(a.cmp(b))
    });
    let mut spread = Vec::new();
    let mut spans = std::collections::VecDeque::from([(0, all.len())]);
    if !all.is_empty() {
        spread.push(0);
        if all.len() > 1 {
            spread.push(all.len() - 1);
        }
    }
    while let Some((start, end)) = spans.pop_front() {
        if start >= end {
            continue;
        }
        let mid = (start + end) / 2;
        if !spread.contains(&mid) {
            spread.push(mid);
        }
        spans.push_back((start, mid));
        spans.push_back((mid + 1, end));
    }
    let rank: BTreeMap<_, _> = spread
        .into_iter()
        .enumerate()
        .map(|(rank, i)| (all[i].clone(), rank))
        .collect();
    let mut selected = Vec::new();
    let mut days = BTreeSet::new();
    while selected.len() < limit && !all.is_empty() {
        let i = all
            .iter()
            .enumerate()
            .max_by_key(|(_, id)| {
                (
                    !used.contains(*id),
                    !days.contains(&assets[*id].capture_day),
                    std::cmp::Reverse(rank[*id]),
                )
            })
            .unwrap()
            .0;
        let id = all.remove(i);
        days.insert(assets[&id].capture_day.clone());
        selected.push(id);
    }
    selected
}

pub fn candidates(
    assets: &BTreeMap<String, &Asset>,
    sources: &BTreeMap<String, Value>,
    people: &[Person],
    preliminary: &Value,
) -> Vec<Group> {
    let mut groups = Vec::new();
    let mut add = |domain: &str, focus: String, ids: Vec<String>, minimum: usize| {
        let mut ids: Vec<_> = ids
            .into_iter()
            .filter(|id| sources.contains_key(id))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        ids.sort_by(|a, b| {
            assets[a]
                .capture_day
                .cmp(&assets[b].capture_day)
                .then(a.cmp(b))
        });
        if ids.len() < minimum {
            return;
        }
        let days: BTreeSet<_> = ids
            .iter()
            .filter_map(|id| assets[id].capture_day.clone())
            .collect();
        let stats = json!({"analyzed_sources_in_group":ids.len(),"distinct_capture_days":days.len(),"first_capture":days.first(),"last_capture":days.last(),"population":"saved, active image observations; selected evidence is not representative of everyday life"});
        groups.push(Group {
            domain: domain.into(),
            focus,
            assets: ids,
            statistics: stats,
        });
    };
    for person in people {
        add(
            "people",
            format!(
                "Recurring appearances of {}{}",
                person.id,
                if person.owner {
                    " (participant identified as self)"
                } else {
                    ""
                }
            ),
            person.faces.iter().map(|f| f.asset.clone()).collect(),
            2,
        );
    }
    for link in preliminary["connections"].as_array().into_iter().flatten() {
        add(
            "groups",
            format!(
                "Shared photographs of {} and {}",
                link["left"].as_str().unwrap_or(""),
                link["right"].as_str().unwrap_or("")
            ),
            strings(&link["assets"]),
            2,
        );
    }
    for period in preliminary["geography"]["periods"]
        .as_array()
        .into_iter()
        .flatten()
    {
        add(
            "places",
            format!(
                "Recorded region near {}, from {} to {}; name only places explicitly supported by the sources",
                period["anchor"], period["first_observed"], period["last_observed"]
            ),
            strings(&period["assets"]),
            2,
        );
    }
    for (day, ids) in preliminary["candidate_occasions"]
        .as_object()
        .into_iter()
        .flatten()
    {
        add(
            "occasions",
            format!(
                "Sources sharing capture date {}; determine what the gathering or scene actually shows",
                day.split('/').next().unwrap_or(day)
            ),
            strings(ids),
            2,
        );
    }
    let themes: [(&str, &str, &[&str]); 11] = [
        (
            "activities",
            "Outdoor activities and landscapes",
            &[
                "hiking",
                "trail",
                "mountain",
                "forest",
                "beach",
                "waterfall",
                "skiing",
                "cycling",
            ],
        ),
        (
            "activities",
            "Sports and games",
            &[
                "cricket",
                "football",
                "soccer",
                "tennis",
                "basketball",
                "chess",
                "sudoku",
                "playing a game",
                "swimming",
            ],
        ),
        (
            "activities",
            "Music, performance and creative work",
            &[
                "guitar",
                "piano",
                "singing",
                "dancing",
                "stage",
                "painting",
                "drawing",
                "instrument",
            ],
        ),
        (
            "activities",
            "Meals and food preparation",
            &[
                "restaurant",
                "cooking",
                "dining",
                "meal",
                "food",
                "kitchen",
                "cafe",
            ],
        ),
        (
            "activities",
            "Learning and work-related material",
            &[
                "classroom",
                "lecture",
                "workshop",
                "conference",
                "presentation",
                "arithmetic",
                "studying",
            ],
        ),
        (
            "occasions",
            "Celebrations and ceremonies",
            &[
                "wedding",
                "birthday",
                "ceremony",
                "bride",
                "groom",
                "celebration",
                "festival",
                "anniversary",
            ],
        ),
        (
            "places",
            "Transport and journeys depicted",
            &[
                "train", "airplane", "airport", "flight", "station", "boarding", "ferry", "railway",
            ],
        ),
        (
            "documents",
            "Bookings, invitations and dated event records",
            &[
                "invitation",
                "invited",
                "booking",
                "reservation",
                "ticket",
                "event",
                "ceremony",
                "birthday",
                "wedding",
            ],
        ),
        (
            "documents",
            "Receipts, orders and transaction records",
            &[
                "receipt", "invoice", "paid", "payment", "order", "purchase", "rupees", "amount",
            ],
        ),
        (
            "documents",
            "Education and professional documents",
            &[
                "certificate",
                "school",
                "university",
                "course",
                "examination",
                "workshop",
                "conference",
                "resume",
            ],
        ),
        ("documents", "Other saved text and documentary facts", &[]),
    ];
    let mut assigned_documents = BTreeSet::new();
    for (domain, title, terms) in themes {
        let ids = sources
            .iter()
            .filter_map(|(id, source)| {
                let observation = &source["observation"];
                let documentary = observation["documentary"]
                    .as_array()
                    .is_some_and(|v| !v.is_empty())
                    || source["native_fields"]
                        .as_array()
                        .is_some_and(|v| !v.is_empty());
                let text = if domain == "documents" {
                    if !documentary {
                        return None;
                    }
                    format!(
                        "{} {} {}",
                        observation["documentary"], source["native_fields"], source["native_ocr"]
                    )
                } else {
                    observation["visible"].to_string()
                };
                let words = format!(
                    " {} ",
                    text.to_lowercase()
                        .split(|c: char| !c.is_alphanumeric())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                );
                let matches = if terms.is_empty() {
                    !assigned_documents.contains(id)
                } else {
                    terms
                        .iter()
                        .any(|term| words.contains(&format!(" {term} ")))
                };
                if matches { Some(id.clone()) } else { None }
            })
            .collect::<Vec<_>>();
        if domain == "documents" {
            assigned_documents.extend(ids.iter().cloned());
        }
        add(
            domain,
            format!(
                "{title}; candidate theme from saved evidence, verify the pattern and attribution"
            ),
            ids,
            if domain == "documents" { 1 } else { 2 },
        );
    }
    let mut years = BTreeMap::<String, Vec<String>>::new();
    for id in sources.keys() {
        if let Some(year) = assets[id].capture_day.as_deref().and_then(|d| d.get(..4)) {
            years.entry(year.into()).or_default().push(id.clone());
        }
    }
    let chronological: Vec<_> = years.iter().collect();
    if chronological.len() >= 2 {
        let split = chronological.len() / 2;
        let left = &chronological[..split];
        let right = &chronological[split..];
        let ids = left
            .iter()
            .chain(right.iter())
            .flat_map(|(_, ids)| ids.iter().cloned())
            .collect();
        add(
            "changes",
            format!(
                "Compare sampled scenes in {}–{} with {}–{}; describe supported continuity or differences, never infer absence from missing samples",
                left[0].0,
                left.last().unwrap().0,
                right[0].0,
                right.last().unwrap().0
            ),
            ids,
            2,
        );
    }
    if chronological.len() < 2 && !sources.is_empty() {
        add("changes","Patterns within the available capture period; no before/after change can be established".into(),sources.keys().cloned().collect(),1);
    }
    groups
}
fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
