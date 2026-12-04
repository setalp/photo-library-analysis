//! Ranked interpretations of saved evidence. Strength is a heuristic assessment,
//! not a calibrated probability. A leading guess is distinct from a source fact.
use super::Claim;
use crate::{grounding::Grounded, model::Inventory, scouting::Person};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
pub const VERSION: &str = "atlas-best-guess-1";
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Guess {
    pub label: String,
    pub strength: String,
    pub reason: String,
    pub alternatives: Vec<String>,
    pub evidence: Value,
    pub version: String,
    #[serde(default)]
    pub supporting_source_ids: Vec<String>,
}
#[derive(Default, Clone)]
pub struct Signals {
    pub days: usize,
    pub months: usize,
    pub span_days: i64,
    pub source_groups: usize,
    pub shared_contacts: usize,
    pub work_days: usize,
    pub study_days: usize,
    pub social_days: usize,
    pub known_composite_only: bool,
}
fn guess(
    label: &str,
    strength: &str,
    reason: String,
    alternatives: &[&str],
    evidence: Value,
) -> Guess {
    Guess {
        label: label.into(),
        strength: strength.into(),
        reason,
        alternatives: alternatives.iter().map(|s| s.to_string()).collect(),
        evidence,
        version: VERSION.into(),
        supporting_source_ids: vec![],
    }
}
pub fn relationship(s: &Signals) -> Guess {
    let evidence = json!({"dated_days":s.days,"months":s.months,"span_days":s.span_days,"source_groups_after_known_copy_links":s.source_groups,"shared_contacts":s.shared_contacts,"work_context_days":s.work_days,"study_context_days":s.study_days,"social_context_days":s.social_days});
    let recurring = s.days >= 3 && s.source_groups >= 3 && s.span_days >= 30;
    if s.known_composite_only {
        return guess("Image association","low","The shared sources are screenshots, documents or composites; they do not establish a real-world connection.".into(),&["People depicted in the same saved material"],evidence);
    }
    if s.source_groups >= 2
        && s.work_days >= 2
        && s.work_days > s.social_days
        && s.work_days > s.study_days
    {
        return guess(
            "Likely colleagues",
            if recurring { "moderate" } else { "low" },
            format!(
                "Together on {} dates, including {} separate dates with office or meeting context. A work connection fits best.",
                s.days, s.work_days
            ),
            &[
                "Friends attending work-related events",
                "Professional acquaintances or visitors",
            ],
            evidence,
        );
    }
    if s.source_groups >= 2
        && s.study_days >= 2
        && s.study_days > s.social_days
        && s.study_days > s.work_days
    {
        return guess(
            "Likely study peers",
            if recurring { "moderate" } else { "low" },
            format!(
                "Together on {} dates, including {} dates with classroom or study context. A shared education setting is the leading explanation.",
                s.days, s.study_days
            ),
            &[
                "Teacher and student",
                "Friends visiting an educational setting",
            ],
            evidence,
        );
    }
    let sustained = s.days >= 8 && s.months >= 4 && s.span_days >= 180;
    guess(
        if s.days >= 3 { "Recurring connection" } else { "Shared-photo connection" },
        if recurring && (s.social_days >= 2 || sustained) { "moderate" } else { "low" },
        "Shared sources establish a recurring or event connection; they do not distinguish friends, relatives or colleagues.".into(),
        &["Friends, relatives, colleagues or event participants"],
        evidence,
    )
}

pub fn apply(
    inv: &Inventory,
    observations: &BTreeMap<String, Value>,
    people: &[Person],
    claims: &mut [Claim],
) {
    let dates: BTreeMap<_, _> = inv
        .assets
        .iter()
        .filter(|a| !a.date_conflict)
        .filter_map(|a| {
            Some((
                a.id.as_str(),
                NaiveDate::parse_from_str(a.capture_day.as_deref()?, "%Y-%m-%d").ok()?,
            ))
        })
        .collect();
    let contexts: BTreeMap<_, _> = observations
        .iter()
        .map(|(id, v)| {
            (id.as_str(), {
                serde_json::from_value::<Grounded>(v.clone())
                    .ok()
                    .and_then(|g| {
                        if g.observation.medium != "photograph"
                            || g.observation.layout != "single_scene"
                        {
                            return None;
                        }
                        let signals = crate::context_observation::signals(&g);
                        Some((
                            signals.get("work") == Some(&2),
                            signals.get("study") == Some(&2),
                            signals.get("social") == Some(&2),
                        ))
                    })
            })
        })
        .collect();
    let person_sources: BTreeMap<_, BTreeSet<_>> = people
        .iter()
        .map(|p| {
            (
                p.id.as_str(),
                p.faces.iter().map(|f| f.asset.as_str()).collect(),
            )
        })
        .collect();
    let contacts: BTreeMap<_, BTreeSet<_>> = person_sources
        .iter()
        .map(|(id, assets)| {
            (
                *id,
                person_sources
                    .iter()
                    .filter(|(other, sources)| *id != **other && !assets.is_disjoint(sources))
                    .map(|(other, _)| *other)
                    .collect(),
            )
        })
        .collect();
    for c in claims {
        if [
            Some(super::context::VERSION),
            Some(super::context::VERSION_V2),
        ]
        .contains(&c.context["version"].as_str())
        {
            continue;
        }
        if !c.fact_ids.is_empty() {
            continue;
        }
        let days: BTreeSet<_> = c
            .source_ids
            .iter()
            .filter_map(|s| dates.get(s.as_str()))
            .copied()
            .collect();
        let context_days = |select: fn((bool, bool, bool)) -> bool| -> usize {
            c.source_ids
                .iter()
                .filter(|s| {
                    contexts
                        .get(s.as_str())
                        .and_then(|v| *v)
                        .is_some_and(select)
                })
                .filter_map(|s| dates.get(s.as_str()))
                .collect::<BTreeSet<_>>()
                .len()
        };
        let work = context_days(|c| c.0);
        let study = context_days(|c| c.1);
        let social = context_days(|c| c.2);
        if c.domain == "relationships" && c.subjects.len() == 2 {
            let eligible: BTreeSet<_> = c
                .source_ids
                .iter()
                .filter(|s| !contexts.get(s.as_str()).is_some_and(Option::is_none))
                .map(|s| s.as_str())
                .collect();
            let days: BTreeSet<_> = eligible
                .iter()
                .filter_map(|s| dates.get(s))
                .copied()
                .collect();
            let groups = c.support["groups"].as_array().map_or(0, |groups| {
                groups
                    .iter()
                    .filter(|g| {
                        g["assets"].as_array().is_some_and(|assets| {
                            assets
                                .iter()
                                .filter_map(Value::as_str)
                                .any(|s| eligible.contains(s))
                        })
                    })
                    .count()
            });
            let shared_contacts = contacts
                .get(c.subjects[0].as_str())
                .zip(contacts.get(c.subjects[1].as_str()))
                .map_or(0, |(a, b)| a.intersection(b).count());
            let signal = Signals {
                days: days.len(),
                months: days
                    .iter()
                    .map(|d| d.format("%Y-%m").to_string())
                    .collect::<BTreeSet<_>>()
                    .len(),
                span_days: days
                    .first()
                    .zip(days.last())
                    .map_or(0, |(a, b)| (*b - *a).num_days()),
                source_groups: groups,
                shared_contacts,
                work_days: work,
                study_days: study,
                social_days: social,
                known_composite_only: !c.source_ids.is_empty()
                    && c.source_ids
                        .iter()
                        .all(|s| contexts.get(s.as_str()).is_some_and(Option::is_none)),
            };
            let best = relationship(&signal);
            c.detail = format!(
                "{} shared images across {} dated days and {} groups after known copy links.",
                c.source_ids.len(),
                days.len(),
                signal.source_groups
            );
            c.alternatives = best.alternatives.clone();
            c.best_guess = Some(best);
        } else if c.domain == "activities" {
            let label = if days.len() >= 2 {
                "Likely recurring interest"
            } else {
                "Observed activity"
            };
            c.best_guess = Some(guess(
                label,
                if days.len() >= 3 { "moderate" } else { "low" },
                c.detail.clone(),
                &["An occasional activity rather than a lasting interest"],
                json!({"dated_days":days.len(),"face_link":"saved visual action tied to a face group"}),
            ));
        }
        if let Some(best) = &mut c.best_guess {
            let mut examples: Vec<_> = c
                .source_ids
                .iter()
                .filter(|s| {
                    if best.label == "Likely colleagues" {
                        contexts
                            .get(s.as_str())
                            .and_then(|v| *v)
                            .is_some_and(|v| v.0)
                    } else if best.label == "Likely study peers" {
                        contexts
                            .get(s.as_str())
                            .and_then(|v| *v)
                            .is_some_and(|v| v.1)
                    } else {
                        true
                    }
                })
                .collect();
            examples.sort_by_key(|s| (dates.get(s.as_str()), *s));
            let mut seen = BTreeSet::new();
            examples.retain(|s| {
                seen.insert(
                    dates
                        .get(s.as_str())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| s.to_string()),
                )
            });
            if !examples.is_empty() {
                best.supporting_source_ids = [0, examples.len() / 2, examples.len() - 1]
                    .into_iter()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .map(|i| examples[i].clone())
                    .collect();
            }
        }
    }
}
