//! Cross-episode comparisons made from saved observations. Every paragraph carries
//! its own sources, including observations used to distinguish competing answers.
mod calendar;
mod cohorts;
mod depth;
pub(crate) mod narrative;
mod phases;
mod sites;
mod social;
mod topics;

use super::types::{ComparisonContext, ComparisonKind, ComparisonSection, EvidenceRow};
use super::{Claim, date, id, new_claim};
use crate::{
    grounding::{Grounded, Observation},
    model::Inventory,
    scouting::Person,
};
use chrono::NaiveDate;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const KIND: &str = "cross_episode_question";
pub const VERSION: &str = "atlas-comparisons-6";
type Sources = BTreeSet<String>;
type Dates = BTreeSet<NaiveDate>;
fn counted(n: usize, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

pub const SECTIONS: &[(&str, &str)] = &[
    ("circle", "People and relationships"),
    ("groups", "Recurring circles"),
    ("bases", "Homes, work and study"),
    ("chapters", "Life chapters and travel"),
    ("calendar", "Important dates and celebrations"),
    ("interests", "Activities and interests"),
];

struct Index<'a> {
    dates: BTreeMap<String, NaiveDate>,
    scenes: BTreeMap<String, Grounded>,
    names: BTreeMap<String, String>,
    faces: BTreeMap<String, Sources>,
    face_person: BTreeMap<String, String>,
    person_sources: BTreeMap<String, Sources>,
    named_captions: BTreeMap<String, Vec<String>>,
    detected_faces: &'a BTreeMap<String, usize>,
    owner: Option<String>,
    groups: &'a BTreeMap<String, String>,
    restricted: Sources,
    reviewed_pairs: BTreeSet<Sources>,
}
impl Index<'_> {
    fn days(&self, ids: &Sources) -> Dates {
        ids.iter()
            .filter_map(|s| self.dates.get(s).copied())
            .collect()
    }
    fn sentence(&self, text: String, ids: &Sources) -> EvidenceRow {
        let mut dated: Vec<_> = ids.iter().collect();
        dated.sort_by_key(|id| (self.dates.get(*id), *id));
        let mut seen = BTreeSet::new();
        dated.retain(|id| seen.insert(self.dates.get(*id)));
        let examples: Vec<_> = if dated.len() <= 3 {
            dated
        } else {
            vec![dated[0], dated[dated.len() / 2], dated[dated.len() - 1]]
        };
        EvidenceRow {
            text,
            examples: examples.into_iter().cloned().collect(),
            sources: ids.clone(),
        }
    }
    fn comparison(
        &self,
        text: String,
        population: &Sources,
        illustrations: &Sources,
    ) -> EvidenceRow {
        let mut row = self.sentence(text, illustrations);
        row.sources = population.clone();
        row
    }
    fn ordinary(&self, s: &str) -> bool {
        self.scenes.get(s).is_some_and(|g| {
            g.observation.medium == "photograph" && g.observation.layout == "single_scene"
        })
    }
    fn clear(&self, s: &str, tag: &str) -> bool {
        self.scenes
            .get(s)
            .is_some_and(|g| crate::context_observation::signals(g).get(tag) == Some(&2))
    }
    fn independent(&self, ids: impl IntoIterator<Item = String>) -> Sources {
        let mut seen = BTreeSet::new();
        ids.into_iter()
            .collect::<Sources>()
            .into_iter()
            .filter(|s| {
                self.dates.contains_key(s)
                    && !self.restricted.contains(s)
                    && seen.insert(self.groups.get(s).unwrap_or(s).clone())
            })
            .collect()
    }
}
fn strings(v: &Value) -> Sources {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}
#[allow(clippy::too_many_arguments)]
fn question(
    section: ComparisonSection,
    domain: &str,
    subjects: Vec<String>,
    title: String,
    conclusion: String,
    alternative: &str,
    score: usize,
    evidence: Vec<EvidenceRow>,
) -> Claim {
    let sources: Sources = evidence
        .iter()
        .flat_map(|e| e.sources.iter().cloned())
        .collect();
    let mut c = new_claim(
        domain,
        subjects,
        title,
        conclusion,
        "proposed interpretation",
        sources.into_iter().collect(),
        &BTreeMap::new(),
    );
    c.predicate = KIND.into();
    c.alternatives = vec![alternative.into()];
    c.attribution = "Comparison of saved, source-linked evidence".into();
    c.id = id(
        "comparison",
        (VERSION, section, &c.subjects, &c.source_ids, &c.title),
    );
    c.context = serde_json::to_value(ComparisonContext {
        kind: ComparisonKind::CrossEpisode,
        section,
        priority: score,
        evidence,
        details: BTreeMap::new(),
    })
    .expect("comparison context serializes");
    c.basis = id(
        "comparison-basis",
        (&c.id, &c.detail, &c.context, &c.alternatives),
    );
    c
}

/// Uses the same inputs for a fresh export and for a fixed-evidence comparison.
/// Callers supply active records only, with confirmed capture copies mapped to a common ID.
/// Presence comes from original scenes; observations contain publishable prose.
#[allow(clippy::too_many_arguments)]
pub fn build(
    inv: &Inventory,
    people: &[Person],
    observations: &BTreeMap<String, Value>,
    presence_scenes: &BTreeMap<String, Observation>,
    ocr: &BTreeMap<String, Value>,
    claims: &[Claim],
    groups: &BTreeMap<String, String>,
    detected_faces: &BTreeMap<String, usize>,
    map_names: &crate::localities::SiteNames,
) -> Vec<Claim> {
    let restricted: Sources = claims
        .iter()
        .filter(|c| c.sensitive)
        .flat_map(|c| c.source_ids.iter().cloned())
        .collect();
    let reviewed_pairs = claims
        .iter()
        .filter(|c| {
            c.domain == "relationships"
                && c.subjects.len() == 2
                && (c.review.is_some()
                    || c.status == "contradicted"
                    || c.predicate.starts_with("participant_"))
        })
        .map(|c| c.subjects.iter().cloned().collect())
        .collect();
    let mut ix = Index {
        dates: BTreeMap::new(),
        scenes: BTreeMap::new(),
        names: BTreeMap::new(),
        faces: BTreeMap::new(),
        face_person: BTreeMap::new(),
        person_sources: BTreeMap::new(),
        named_captions: BTreeMap::new(),
        detected_faces,
        owner: None,
        groups,
        restricted,
        reviewed_pairs,
    };
    for a in &inv.assets {
        if !a.date_conflict
            && a.origin != "possible_screenshot"
            && let Some(d) = a.capture_day.as_deref().and_then(date)
        {
            ix.dates.insert(a.id.clone(), d);
            let captions: Vec<_> = a
                .metadata
                .values
                .iter()
                .filter(|v| matches!(v.field.as_str(), "description" | "title"))
                .filter_map(|v| v.value.as_str())
                .filter(|s| s.chars().count() <= 220)
                .filter(|s| s.contains(' '))
                .map(str::to_owned)
                .collect();
            if !captions.is_empty() {
                ix.named_captions.insert(a.id.clone(), captions);
            }
        }
    }
    for (source, v) in observations {
        if !ix.restricted.contains(source)
            && let Ok(g) = serde_json::from_value(v.clone())
        {
            ix.scenes.insert(source.clone(), g);
        }
    }
    for p in people {
        let Some(name) = &p.label else { continue };
        ix.names.insert(p.id.clone(), name.clone());
        if p.owner {
            ix.owner = Some(p.id.clone());
        }
        for f in &p.faces {
            if ix.scenes.contains_key(&f.asset)
                && presence_scenes
                    .get(&f.asset)
                    .is_some_and(|o| o.supports_presence(&f.id))
            {
                ix.faces
                    .entry(f.asset.clone())
                    .or_default()
                    .insert(p.id.clone());
                ix.face_person.insert(f.id.clone(), p.id.clone());
                ix.person_sources
                    .entry(p.id.clone())
                    .or_default()
                    .insert(f.asset.clone());
            }
        }
    }
    let usable: Vec<_> = claims
        .iter()
        .filter(|c| !c.sensitive && c.status != "contradicted" && c.predicate != KIND)
        .collect();
    let mut out = Vec::new();
    let occasions = cohorts::Occasions::build(&usable);
    let circles = cohorts::build(&ix, &occasions, &usable);
    calendar::add(&ix, inv, ocr, &usable, &circles, &mut out);
    let site_hypotheses = sites::build(&ix, inv, &usable, map_names, &circles);
    cohorts::add(&ix, &occasions, &circles, &mut out);
    social::add(&ix, &usable, &occasions, &circles, &mut out);
    phases::add(&ix, &usable, &site_hypotheses, &circles, &mut out);
    out.extend(site_hypotheses.into_iter().map(|s| s.claim));
    topics::add(&ix, inv, ocr, &usable, &mut out);
    out.sort_by(|a, b| {
        b.context["priority"]
            .as_u64()
            .cmp(&a.context["priority"].as_u64())
            .then(a.id.cmp(&b.id))
    });
    for c in &mut out {
        let s = c.source_ids.iter().cloned().collect();
        let days = ix.days(&s);
        if let Some((a, b)) = c.context["comparison"]["first"]
            .as_str()
            .zip(c.context["comparison"]["last"].as_str())
        {
            c.period = format!("{a} – {b}");
        } else if let Some((a, b)) = c.context["comparison"]["first_together"]
            .as_str()
            .zip(c.context["comparison"]["last_together"].as_str())
        {
            c.period = format!("{a} – {b}");
        } else if let Some((a, b)) = days.first().zip(days.last()) {
            c.period = format!("{a} – {b}");
        }
        c.support = json!({"distinct_capture_days":days.len(),"observed_sources":c.source_ids.len(),
            "source_groups_after_known_copy_links":ix.independent(c.source_ids.clone()).len()});
    }
    out
}
pub(crate) fn phase_area_sources(c: &Claim) -> Option<Vec<String>> {
    c.context["phase_area_sources"].as_array().map(|ids| {
        ids.iter()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect()
    })
}

pub fn selected(claims: &[Claim], per_section: usize) -> Vec<&Claim> {
    let mut rows = Vec::new();
    for (section, _) in SECTIONS {
        let mut options: Vec<_> = claims
            .iter()
            .filter(|c| {
                c.predicate == KIND
                    && c.context["section"] == *section
                    && c.status != "contradicted"
            })
            .collect();
        options.sort_by_key(|c| {
            (
                c.review.is_none(),
                std::cmp::Reverse(c.context["priority"].as_u64().unwrap_or(0)),
                &c.id,
            )
        });
        let featured_kinds: &[&[&str]] = match *section {
            "calendar" => &[&["occasion"]],
            "chapters"
                if options
                    .iter()
                    .any(|c| c.context["comparison"]["kind"] == "life_phase") =>
            {
                &[
                    &["life_phase"],
                    &["life_phase"],
                    &["life_phase"],
                    &["visit_history"],
                ]
            }
            "chapters" => &[&["base_shift", "routine_shift"], &["visit_history"]],
            "interests" => &[&["named_activity"]],
            _ => &[],
        };
        let mut chosen: Vec<&Claim> = Vec::new();
        while chosen.len() < per_section && !options.is_empty() {
            let preferred = featured_kinds.get(chosen.len()).and_then(|kinds| {
                options.iter().position(|c| {
                    c.context["comparison"]["kind"]
                        .as_str()
                        .is_some_and(|kind| kinds.contains(&kind))
                })
            });
            let distinct_base = (*section == "bases" && !chosen.is_empty())
                .then(|| {
                    options
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| {
                            c.context["comparison"]["region"].is_string()
                                && (options[0].context["comparison"]["kind"] != "site_role"
                                    || c.context["comparison"]["kind"] == "site_role")
                                && c.context["comparison"]["leading_role_days"]
                                    .as_u64()
                                    .unwrap_or(0)
                                    >= 2
                        })
                        .max_by_key(|(i, c)| {
                            let region_is_new = chosen.iter().all(|p| {
                                p.context["comparison"]["region"]
                                    != c.context["comparison"]["region"]
                            });
                            let role_is_new = chosen.iter().all(|p| {
                                p.context["comparison"]["leading_role"]
                                    != c.context["comparison"]["leading_role"]
                            });
                            (
                                c.review.is_some(),
                                usize::from(region_is_new) + usize::from(role_is_new),
                                std::cmp::Reverse(*i),
                            )
                        })
                        .map(|(i, _)| i)
                })
                .flatten();
            let workplace = (*section == "bases" && chosen.len() == 1)
                .then(|| {
                    options.iter().position(|c| {
                        c.context["comparison"]["kind"] == "site_role"
                            && c.context["comparison"]["leading_role"] == "work"
                    })
                })
                .flatten();
            let recent_phase = (*section == "chapters" && chosen.len() == 2)
                .then(|| {
                    options
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| c.context["comparison"]["kind"] == "life_phase")
                        .max_by_key(|(_, c)| c.context["comparison"]["last"].as_str())
                        .map(|(i, _)| i)
                })
                .flatten();
            let distinct_phase = (*section == "chapters" && chosen.len() == 1)
                .then(|| {
                    options
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| {
                            c.context["comparison"]["kind"] == "life_phase"
                                && c.context["comparison"]["region"]
                                    != chosen[0].context["comparison"]["region"]
                        })
                        .map(|(i, _)| i)
                        .next()
                })
                .flatten();
            let pos = if options[0].review.is_some() {
                0
            } else {
                workplace
                    .or(recent_phase)
                    .or(distinct_phase)
                    .or(preferred)
                    .or(distinct_base)
                    .unwrap_or(0)
            };
            let c = options.remove(pos);
            if chosen.iter().any(|p| {
                p.title == c.title || (p.subjects == c.subjects && p.source_ids == c.source_ids)
            }) {
                continue;
            }
            chosen.push(c);
        }
        if *section == "chapters" {
            chosen.sort_by(|a, b| a.period.cmp(&b.period));
        }
        rows.extend(chosen);
    }
    rows
}

/// Retrieve evidence across the full claim before bounding the local model input.
pub fn packets(
    claims: &[Claim],
    _observations: &BTreeMap<String, Value>,
) -> anyhow::Result<Vec<crate::reconcile::Packet>> {
    for c in claims.iter().filter(|c| c.predicate == KIND) {
        c.comparison_context()?;
    }
    selected(claims, 2)
        .into_iter()
        .filter(|claim| claim.review.is_none())
        .map(packet_for_claim)
        .collect()
}

fn packet_for_claim(claim: &Claim) -> anyhow::Result<crate::reconcile::Packet> {
    let context = claim.comparison_context()?;
    let mut assets = Vec::new();
    let mut rows = Vec::new();
    for (index, evidence) in context.evidence.iter().take(9).enumerate() {
        let examples = evidence
            .examples
            .iter()
            .map(|source| {
                let i = assets.iter().position(|s| s == source).unwrap_or_else(|| {
                    assets.push(source.clone());
                    assets.len() - 1
                });
                format!("S{}", i + 1)
            })
            .collect();
        rows.push(narrative::PacketEvidence {
            id: format!("E{}", index + 1),
            statement: evidence.text.clone(),
            examples,
        });
    }
    let subject = claim.title.split(" · ").next().unwrap_or(&claim.title);
    let focus = match context.section {
        ComparisonSection::Circle => format!(
            "What connection between {subject} is supported across and outside their checked group occasions?"
        ),
        ComparisonSection::Groups => {
            format!("What recurring circle is supported by the checked scenes featuring {subject}?")
        }
        ComparisonSection::Bases => format!(
            "What uses of {} are supported within this base period?",
            claim.title.rsplit_once(" · ").map_or(subject, |v| v.0)
        ),
        ComparisonSection::Chapters if claim.title.starts_with("A shift from ") => format!(
            "What does the evidence say about changes between {}?",
            claim.title.trim_start_matches("A shift from ")
        ),
        ComparisonSection::Chapters => {
            format!("Who or what is documented at {subject}, and during which episodes?")
        }
        ComparisonSection::Calendar => {
            format!("What occasion, recurrence or participant can be identified for {subject}?")
        }
        ComparisonSection::Interests => format!(
            "What do the saved scenes or text support about {}?",
            claim.title.rsplit(" · ").next().unwrap_or(subject)
        ),
    };
    let mut body = json!({
        "domain":claim.domain,"claim_id":claim.id,"question":focus,
        "period":claim.period,"evidence":rows,"person_ids":[],"contract":narrative::CONTRACT
    });
    if let Some(alternative) = claim.alternatives.first() {
        body["alternative_to_test"] = json!(alternative);
    }
    if claim.domain == "relationships" {
        body["named_subjects"] = json!(subject);
    }
    Ok(crate::reconcile::Packet {
        id: id("question-packet", (&assets, &body)),
        focus,
        assets,
        body,
    })
}

/// Canonicalize comparison selections when creating a new publication. Existing
/// immutable publications are read separately and never pass through this path.
pub(crate) fn sanitize_for_publication(profile: &mut super::Profile) -> anyhow::Result<()> {
    for claim in profile.claims.iter_mut().filter(|c| c.predicate == KIND) {
        let context = claim.comparison_context()?;
        let Some(selected) = narrative::selected_rows(claim, &context.evidence) else {
            claim
                .context
                .as_object_mut()
                .expect("validated comparison object")
                .remove("synthesis");
            continue;
        };
        let mut sources = Vec::new();
        for index in &selected {
            for source in &context.evidence[*index].examples {
                if !sources.contains(source) {
                    sources.push(source.clone());
                }
            }
        }
        let basis: Vec<_> = selected.iter().map(|i| format!("E{}", i + 1)).collect();
        claim.context["synthesis"] = json!({
            "description":context.evidence[selected[0]].text,
            "status":"source_description", "source_ids":sources,
            "alternatives":[], "conflicting_source_ids":[],
            "narrative":{"authored":false,"contract":narrative::CONTRACT,"basis":basis}
        });
    }
    Ok(())
}

pub(super) fn evidence_for_reader(c: &Claim) -> anyhow::Result<Vec<EvidenceRow>> {
    Ok(c.comparison_context()?.evidence)
}
pub(super) fn assessment(c: &Claim) -> Option<&'static str> {
    match c.status.as_str() {
        "participant-confirmed" => Some("Confirmed by you"),
        "source-stated" => Some("Stated in a source"),
        "unresolved" => Some("Open"),
        _ => match c.context["comparison"]["confidence"].as_str() {
            Some("moderate") => Some("Moderate support"),
            Some("low") => Some("Low confidence"),
            _ => None,
        },
    }
}

/// Saved alongside the reader so visual cards bind to claim IDs, not headings.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct ReaderCard {
    pub claim_id: String,
    pub body: Vec<String>,
}

pub(super) fn render(
    claims: &[Claim],
    source_file: &str,
) -> anyhow::Result<(String, Vec<ReaderCard>)> {
    use std::fmt::Write;
    let mut out = String::new();
    for c in claims.iter().filter(|c| c.predicate == KIND) {
        c.comparison_context()?;
    }
    let chosen = selected(claims, 4);
    let mut cards = Vec::new();
    for (section, heading) in SECTIONS {
        let group: Vec<_> = chosen
            .iter()
            .filter(|c| c.context["section"] == *section)
            .collect();
        if group.is_empty() {
            continue;
        }
        writeln!(out, "## {heading}\n").unwrap();
        for c in group {
            let evidence = evidence_for_reader(c)?;
            let lead_evidence = evidence.iter().find(|row| c.detail.starts_with(&row.text));
            let lead = if let Some(row) = lead_evidence {
                evidence_line(
                    &EvidenceRow {
                        text: c.detail.clone(),
                        ..row.clone()
                    },
                    source_file,
                )
                .trim_start_matches("- ")
                .to_owned()
            } else {
                super::escape(&c.detail)
            };
            writeln!(out, "### {}\n", super::escape(&c.title)).unwrap();
            let mut body = String::new();
            if let Some(support) = assessment(c) {
                writeln!(body, "**{support}**\n").unwrap();
            }
            writeln!(body, "{lead}\n").unwrap();
            // Model output can only affect ordering. Every displayed sentence
            // comes from the engine's current evidence rows, including negation.
            let ranking = narrative::selected_rows(c, &evidence).unwrap_or_default();
            let mut lines: Vec<_> = evidence
                .iter()
                .enumerate()
                .filter(|(_, row)| Some(*row) != lead_evidence)
                .collect();
            lines.sort_by_key(|(i, _)| {
                ranking
                    .iter()
                    .position(|ranked| ranked == i)
                    .unwrap_or(usize::MAX)
            });
            let limit = match c.context["comparison"]["kind"].as_str() {
                Some(
                    "relationship_history"
                    | "base_shift"
                    | "base_role"
                    | "site_role"
                    | "routine_shift"
                    | "life_phase",
                ) => 9,
                _ => 6,
            };
            for (_, e) in lines.iter().take(limit) {
                writeln!(body, "{}", evidence_line(e, source_file)).unwrap();
            }
            if let Some(alt) = c.alternatives.first() {
                writeln!(body, "\n{}\n", super::escape(alt)).unwrap();
            }
            cards.push(ReaderCard {
                claim_id: c.id.clone(),
                body: body
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .map(str::to_owned)
                    .collect(),
            });
            out.push_str(&body);
        }
    }
    Ok((out, cards))
}

pub(super) fn evidence_line(e: &EvidenceRow, source_file: &str) -> String {
    let links = e
        .examples
        .iter()
        .enumerate()
        .map(|(i, source)| {
            format!(
                "[{}]({source_file}#source-{})",
                i + 1,
                &source[..source.len().min(24)]
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    format!("- {} {links}", super::escape(&e.text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_can_rank_evidence_without_rewriting_it() {
        let rows = [
            "First observation is uncertain.",
            "Second observation is not an invitation.",
            "Third observation concerns another person.",
        ]
        .into_iter()
        .map(|text| EvidenceRow {
            text: text.into(),
            examples: vec!["source".into()],
            sources: ["source".into()].into(),
        })
        .collect();
        let mut claim = question(
            ComparisonSection::Interests,
            "activities",
            vec![],
            "Example".into(),
            "Observations.".into(),
            "Alternative remains open.",
            10,
            rows,
        );
        let packet = packets(std::slice::from_ref(&claim), &BTreeMap::new())
            .unwrap()
            .remove(0);
        let selection = narrative::resolve(&json!({"basis":["E3","E1"]}), &packet).unwrap();
        claim.context["synthesis"] = selection["findings"][0].clone();
        let (reader, _) = render(&[claim], "sources.md").unwrap();
        let third = reader
            .find("Third observation concerns another person.")
            .unwrap();
        let first = reader.find("First observation is uncertain.").unwrap();
        let second = reader
            .find("Second observation is not an invitation.")
            .unwrap();
        assert!(third < first && first < second);
    }
}
