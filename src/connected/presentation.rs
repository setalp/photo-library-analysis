use super::{Claim, Profile, date, digest, escape, questions};
use crate::store::Store;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

use super::export::Publication;

/// Read the report revision that produced the published Markdown, including older
/// reports with the same saved publication format. This never calls synthesis.
pub fn published(store: &Store) -> Result<Value> {
    published_revision(store, None)
}

/// Pin a reader and its visual projection to one committed publication.
pub fn published_revision(store: &Store, publication_id: Option<&str>) -> Result<Value> {
    let _snapshot = store.snapshot()?;
    let revision = match publication_id {
        Some(id) => id.to_owned(),
        None => store
            .get("connected_latest")?
            .context("No published connected profile")?,
    };
    let body = store.derived_body(&revision, Some("connected-profile"))?;
    let saved: Publication = serde_json::from_str(&body)?;
    let identity = saved.manifest["publication_id"]
        .as_str()
        .unwrap_or(&saved.profile.revision);
    ensure!(
        identity == revision
            && saved.manifest["revision"] == saved.profile.revision
            && saved.manifest["sha256"] == digest(saved.reader.as_bytes()),
        "The saved report and its evidence belong to different revisions"
    );
    let source_file = saved.manifest["source_index_file"]
        .as_str()
        .context("Published report has no source index")?;
    ensure!(
        source_file.starts_with("connected-sources-")
            && source_file.ends_with(".md")
            && !source_file.contains(['/', '\\']),
        "Invalid published source index"
    );
    let reader_file = format!("connected-profile-{}.md", digest(saved.reader.as_bytes()));
    if let Some(recorded) = saved.manifest.get("reader_file") {
        ensure!(
            recorded == &reader_file,
            "Invalid published reader filename"
        );
    }
    let cards = match saved.reader_cards {
        Some(cards) => {
            ensure!(
                saved.manifest["reader_cards_sha256"] == digest(&serde_json::to_vec(&cards)?),
                "The saved visual cards do not match their publication"
            );
            cards
        }
        None => {
            ensure!(
                saved.manifest.get("reader_cards_sha256").is_none(),
                "Missing saved visual cards"
            );
            legacy_reader_cards(&saved.profile, &saved.reader)
        }
    };
    let mut result = project(&saved.profile, &cards, source_file);
    result["publication_id"] = json!(identity);
    result["reader_file"] = json!(reader_file);
    result["reader"] = json!(saved.reader);
    Ok(result)
}

// Older publications contain only Markdown. A title is usable only when it
// identifies exactly one heading and one claim; ambiguous text stays in the reader.
fn legacy_reader_cards(profile: &Profile, reader: &str) -> Vec<questions::ReaderCard> {
    let mut headings = Vec::<(&str, Vec<String>)>::new();
    let mut active = false;
    for line in reader.lines() {
        if let Some(title) = line.strip_prefix("### ") {
            headings.push((title, Vec::new()));
            active = true;
        } else if line.starts_with("## ") {
            active = false;
        } else if active && !line.trim().is_empty() {
            headings.last_mut().unwrap().1.push(line.to_owned());
        }
    }
    headings
        .iter()
        .filter_map(|(title, body)| {
            let mut matches = profile.claims.iter().filter(|c| escape(&c.title) == *title);
            let claim = matches.next()?;
            (matches.next().is_none()
                && headings.iter().filter(|(other, _)| other == title).count() == 1)
                .then(|| questions::ReaderCard {
                    claim_id: claim.id.clone(),
                    body: body.clone(),
                })
        })
        .collect()
}

fn project(profile: &Profile, cards: &[questions::ReaderCard], source_file: &str) -> Value {
    let summary: BTreeMap<_, _> = cards
        .iter()
        .enumerate()
        .map(|(index, card)| (card.claim_id.as_str(), (index, &card.body)))
        .collect();
    let rank = |c: &Claim| summary.get(c.id.as_str()).map_or(usize::MAX, |row| row.0);
    let names: BTreeMap<_, _> = profile
        .entities
        .iter()
        .filter(|e| {
            e.kind == "person"
                && !e.label.trim().is_empty()
                && !e.label.starts_with("Unnamed group")
        })
        .map(|e| (e.id.as_str(), e))
        .collect();
    let allowed = |c: &&Claim| c.status != "contradicted";
    let mut claims: Vec<_> = profile.claims.iter().filter(allowed).collect();
    claims.sort_by_key(|c| {
        (
            rank(c),
            c.status != "participant-confirmed",
            c.predicate != questions::KIND,
            std::cmp::Reverse(c.context["priority"].as_u64().unwrap_or(0)),
            std::cmp::Reverse(c.support["distinct_capture_days"].as_u64().unwrap_or(0)),
            &c.id,
        )
    });
    let card = |c: &Claim, label: &str| {
        let featured = rank(c) != usize::MAX;
        let mut body = vec![];
        if c.predicate == questions::KIND
            && let Some((_, paragraphs)) = summary.get(c.id.as_str())
        {
            let support = questions::assessment(c).map(|s| format!("**{s}**"));
            body.extend(
                paragraphs
                    .iter()
                    .filter(|line| support.as_deref() != Some(line.as_str()))
                    .cloned(),
            );
        } else {
            let reason = c
                .best_guess
                .as_ref()
                .map_or(c.detail.as_str(), |g| g.reason.as_str());
            body.push(escape(reason));
            if !c.fact_ids.is_empty() {
                body.push(escape(&c.attribution));
                body.push(escape(&c.transcription));
            }
            if let Some(saved) = c.context.get("evidence") {
                match serde_json::from_value::<Vec<super::types::EvidenceRow>>(saved.clone()) {
                    Ok(rows) if rows.iter().all(super::types::EvidenceRow::valid) => {
                        body.extend(rows.iter().map(|row| questions::evidence_line(row, source_file)));
                    }
                    _ => body.push("Some saved evidence is unavailable in this view; open the original report.".into()),
                }
            }
            if let Some(alternative) = c.alternatives.first() {
                body.push(escape(alternative));
            }
            let sources = c
                .best_guess
                .as_ref()
                .map(|g| &g.supporting_source_ids)
                .filter(|ids| !ids.is_empty())
                .unwrap_or(&c.source_ids);
            let links: Vec<_> = sources
                .iter()
                .filter_map(|id| id.get(..24))
                .take(4)
                .enumerate()
                .map(|(i, id)| format!("[Source {}]({source_file}#source-{id})", i + 1))
                .collect();
            if !links.is_empty() {
                body.push(links.join(" · "));
            }
        }
        json!({
            "id":c.id, "title":c.title, "label":label, "period":c.period,
            "status":c.status, "assessment":questions::assessment(c), "featured":featured, "body":body,
            "people":c.subjects.iter().filter(|id| names.contains_key(id.as_str())).collect::<BTreeSet<_>>(),
            "days":c.context["comparison"]["together_days"].as_u64()
                .or_else(|| c.context["comparison"]["capture_days"].as_u64())
                .or_else(|| c.support["distinct_capture_days"].as_u64()).unwrap_or(0)
        })
    };

    let mut pairs = BTreeSet::new();
    let mut relationships = vec![];
    let mut circles = vec![];
    let mut phases = vec![];
    let has_life_phases = claims
        .iter()
        .any(|c| c.context["comparison"]["kind"] == "life_phase");
    let mut occasions = vec![];
    let mut interests = vec![];
    for c in &claims {
        let section = c.context["section"].as_str();
        if c.domain == "relationships"
            && (section == Some("circle")
                || c.status == "participant-confirmed"
                || c.best_guess.is_some())
        {
            let mut pair: Vec<_> = c
                .subjects
                .iter()
                .map(String::as_str)
                .filter(|id| names.contains_key(id))
                .collect();
            pair.sort_unstable();
            pair.dedup();
            if pair.len() == 2 && pairs.insert(pair.clone()) {
                relationships.push(card(c, label(c)));
            }
        }
        if section == Some("groups") {
            circles.push(card(c, label(c)));
        }
        if section == Some("chapters")
            && (!has_life_phases || c.context["comparison"]["kind"] == "life_phase")
        {
            let mut dates = c.period.split_whitespace().filter_map(date);
            if let Some(first) = dates.next() {
                let last = dates.next_back().unwrap_or(first);
                phases.push(json!({"finding":card(c, ""), "start":first.to_string(), "end":last.to_string(), "track":c.context["comparison"]["track"]}));
            }
        }
        if rank(c) != usize::MAX {
            match section {
                Some("calendar") => occasions.push(card(c, "")),
                Some("interests") => interests.push(card(c, "")),
                _ => {}
            }
        }
    }

    let place_ids: BTreeSet<_> = profile
        .entities
        .iter()
        .filter(|e| e.kind == "place")
        .map(|e| e.id.as_str())
        .collect();
    let mut anchors = BTreeMap::new();
    for c in &claims {
        if let Some(anchor) = coordinate(c) {
            for id in c
                .subjects
                .iter()
                .filter(|id| place_ids.contains(id.as_str()))
            {
                anchors.entry(id.as_str()).or_insert(anchor);
            }
        }
    }
    phases.sort_by(|a, b| a["start"].as_str().cmp(&b["start"].as_str()));
    let mut mapped = BTreeSet::new();
    let has_site_roles = claims
        .iter()
        .any(|c| c.context["comparison"]["kind"] == "site_role");
    let mut places = vec![];
    for c in &claims {
        let section = c.context["section"].as_str();
        let kind = c.context["kind"].as_str();
        let travel = c.predicate == "trip_candidate";
        if section != Some("bases")
            && !travel
            && !(matches!(kind, Some("venue" | "base"))
                && (c.best_guess.is_some() || c.status == "participant-confirmed"))
        {
            continue;
        }
        let place_id = c.context["place_id"].as_str().or_else(|| {
            c.subjects
                .iter()
                .map(String::as_str)
                .find(|id| anchors.contains_key(id))
        });
        let Some((id, anchor)) = place_id.and_then(|id| {
            coordinate(c)
                .or_else(|| anchors.get(id).copied())
                .map(|a| (id, a))
        }) else {
            continue;
        };
        let place_label = c.context["participant_role"]["label"]
            .as_str()
            .unwrap_or_else(|| label(c));
        let mut category = place_category(place_label, travel);
        let fine = c.context["comparison"]["kind"] == "site_role";
        if has_site_roles
            && matches!(category, "Home" | "Work")
            && !fine
            && !(c.status == "participant-confirmed" && kind == Some("venue"))
        {
            if kind == Some("base") || section == Some("bases") {
                category = "Base";
            } else {
                continue;
            }
        }
        if fine && place_label == "Residential site" {
            category = "Base";
        }
        if category == "Other" && rank(c) == usize::MAX {
            continue;
        }
        if mapped.insert((id, category)) {
            places.push(
                json!({"finding":card(c, place_label), "coordinates":anchor, "category":category, "radius_m":c.context["comparison"]["radius_m"]}),
            );
        }
    }
    let people: Vec<_> = names
        .values()
        .map(|person| {
            let related: Vec<_> = claims
                .iter()
                .filter(|c| {
                    c.subjects.contains(&person.id)
                        && c.domain != "relationships"
                        && (c.predicate == questions::KIND
                            || matches!(c.domain.as_str(), "activities" | "work_education"))
                })
                .take(5)
                .map(|c| card(c, ""))
                .collect();
            json!({"id":person.id,"name":person.label,"owner":person.owner,"findings":related})
        })
        .collect();
    let records: Vec<_> = claims
        .iter()
        .filter(|c| !c.fact_ids.is_empty())
        .map(|c| card(c, &c.predicate.replace('_', " ")))
        .collect();
    json!({"records":records,"revision":profile.revision,"people":people,"relationships":relationships,"circles":circles,"places":places,"phases":phases,"occasions":occasions,"interests":interests})
}

fn label(c: &Claim) -> &str {
    if c.predicate == questions::KIND {
        return c
            .title
            .rsplit_once(" · ")
            .map_or(c.title.as_str(), |(_, role)| role);
    }
    c.best_guess
        .as_ref()
        .map_or(c.title.as_str(), |guess| guess.label.as_str())
}

fn place_category(label: &str, travel: bool) -> &'static str {
    let text = label.to_lowercase();
    if travel {
        "Travel"
    } else if text.contains("home") || text.contains("residential") {
        "Home"
    } else if text.contains("work") || text.contains("office") {
        "Work"
    } else if ["school", "education", "study", "college", "campus"]
        .iter()
        .any(|tag| text.contains(tag))
    {
        "Study"
    } else if text.contains("base") {
        "Base"
    } else if text.contains("social") {
        "Social"
    } else {
        "Other"
    }
}

fn coordinate(c: &Claim) -> Option<[f64; 2]> {
    let a = c.context["anchor"].as_array()?;
    let [lat, lon] = a.as_slice() else {
        return None;
    };
    let point = [lat.as_f64()?, lon.as_f64()?];
    (point[0].abs() <= 90.0 && point[1].abs() <= 180.0).then_some(point)
}
