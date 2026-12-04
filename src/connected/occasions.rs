//! Capture dates and printed dates have separate provenance.
use super::{Claim, Fact, new_claim};
use crate::{model::Inventory, scouting::Person};
use chrono::NaiveDate;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn kind(text: &str) -> Option<&'static str> {
    let text = text.to_lowercase();
    [
        ("Anniversary", &["anniversary", "वर्षगांठ", "सालगिरह"][..]),
        (
            "Birthday",
            &["birthday", "जन्मदिन", "blowing out candles"][..],
        ),
        ("Wedding", &["wedding", "marriage ceremony", "विवाह"][..]),
        (
            "Graduation",
            &["graduation", "commencement ceremony", "दीक्षांत"][..],
        ),
    ]
    .into_iter()
    .find(|(_, terms)| terms.iter().any(|term| text.contains(term)))
    .map(|(kind, _)| kind)
}

fn date_words(text: &str) -> String {
    let digits = text
        .chars()
        .map(|c| match c {
            '०'..='९' => char::from(b'0' + (c as u32 - '०' as u32) as u8),
            c => c,
        })
        .collect::<String>();
    digits
        .split_whitespace()
        .map(|word| match word {
            "जनवरी" => "January",
            "फ़रवरी" | "फरवरी" => "February",
            "मार्च" => "March",
            "अप्रैल" => "April",
            "मई" => "May",
            "जून" => "June",
            "जुलाई" => "July",
            "अगस्त" => "August",
            "सितंबर" | "सितम्बर" => "September",
            "अक्टूबर" => "October",
            "नवंबर" | "नवम्बर" => "November",
            "दिसंबर" | "दिसम्बर" => "December",
            _ => word,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn stated_day(text: &str) -> Option<NaiveDate> {
    let normalized = date_words(text);
    let text = normalized.as_str();
    if text.contains('/') {
        let parts: Vec<_> = text.split('/').collect();
        if let [a, b, year] = parts.as_slice()
            && year.len() == 4
            && let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>())
        {
            let year = year.parse().ok()?;
            return match (a > 12, b > 12) {
                (true, false) => NaiveDate::from_ymd_opt(year, b, a),
                (false, true) => NaiveDate::from_ymd_opt(year, a, b),
                _ => None,
            };
        }
    }
    [
        "%Y-%m-%d",
        "%Y/%m/%d",
        "%d %B %Y",
        "%d %b %Y",
        "%B %d, %Y",
        "%b %d, %Y",
    ]
    .into_iter()
    .find_map(|pattern| NaiveDate::parse_from_str(text, pattern).ok())
}

pub(crate) fn unique_day(text: &str) -> Option<NaiveDate> {
    let words: Vec<_> = text.split_whitespace().collect();
    let days: BTreeSet<_> = (1..=3)
        .flat_map(|n| words.windows(n))
        .filter_map(|window| {
            stated_day(
                window
                    .join(" ")
                    .trim_matches(|c: char| matches!(c, '.' | ',' | '(' | ')')),
            )
        })
        .collect();
    (days.len() == 1).then(|| *days.first().unwrap())
}

fn month_day(text: &str) -> Option<String> {
    let text = date_words(text);
    let words: Vec<_> = text.split_whitespace().collect();
    // Keep ambiguous/multiple years as unresolved source text.
    if text
        .split(|c: char| !c.is_ascii_digit())
        .any(|s| s.len() == 4)
    {
        return None;
    }
    let days: BTreeSet<_> = words
        .windows(2)
        .filter_map(|pair| {
            let pair = pair.join(" ");
            let candidate = format!(
                "{} 2000",
                pair.trim_matches(|c: char| matches!(c, '.' | ',' | '(' | ')'))
            );
            ["%d %B %Y", "%d %b %Y", "%B %d %Y", "%b %d %Y"]
                .into_iter()
                .find_map(|p| NaiveDate::parse_from_str(&candidate, p).ok())
        })
        .collect();
    (days.len() == 1).then(|| days.first().unwrap().format("%d %B").to_string())
}

pub(crate) fn stated_month_day(text: &str) -> Option<(u32, u32)> {
    use chrono::Datelike;
    let day = NaiveDate::parse_from_str(&format!("{} 2000", month_day(text)?), "%d %B %Y").ok()?;
    Some((day.month(), day.day()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printed_hindi_dates_keep_their_source_granularity() {
        assert_eq!(
            stated_day("१४ मई २०२४"),
            NaiveDate::from_ymd_opt(2024, 5, 14)
        );
        assert_eq!(
            stated_day("१४/०५/२०२४"),
            NaiveDate::from_ymd_opt(2024, 5, 14)
        );
        assert_eq!(
            unique_day("सालगिरह: १४ मई २०२४"),
            NaiveDate::from_ymd_opt(2024, 5, 14)
        );
        assert_eq!(stated_month_day("सालगिरह १४ मई"), Some((5, 14)));
        assert_eq!(stated_day("०५/०६/२०२४"), None);
        assert_eq!(stated_month_day("सालगिरह १४ मई २०२४"), None);
    }
}

/// A caption describes what its author wrote. It can nominate a photo without
/// being treated as visual evidence or an attributed calendar entry.
pub(crate) fn caption_event(asset: &crate::model::Asset) -> bool {
    asset.metadata.values.iter().any(|v| {
        matches!(v.field.as_str(), "title" | "description")
            && v.value.as_str().is_some_and(|text| kind(text).is_some())
    })
}

fn visible_kind(detail: &str) -> Option<&'static str> {
    let lower = detail.to_lowercase();
    if [
        "poster",
        "screenshot",
        "on a screen",
        "on the screen",
        "photo of a photo",
        "possibly",
        "not a",
    ]
    .iter()
    .any(|term| lower.contains(term))
    {
        return None;
    }
    kind(&lower)
}

#[derive(Default)]
struct Occasion {
    anchor: Option<[f64; 2]>,
    people: BTreeSet<String>,
    sources: Vec<String>,
}

pub(crate) fn add(
    inventory: &Inventory,
    observations: &BTreeMap<String, Value>,
    ocr: &BTreeMap<String, Value>,
    facts: &[Fact],
    people: &[Person],
    dates: &BTreeMap<String, String>,
    claims: &mut Vec<Claim>,
) {
    let named_faces: BTreeMap<_, _> = people
        .iter()
        .filter(|p| p.label.is_some())
        .flat_map(|p| p.faces.iter().map(move |f| (f.id.as_str(), p.id.as_str())))
        .collect();
    let assets: BTreeMap<_, _> = inventory
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a))
        .collect();
    let mut observed = BTreeMap::<(&str, &str), Vec<Occasion>>::new();
    for (source, value) in observations {
        let Some(day) = dates.get(source) else {
            continue;
        };
        let obs = &value["observation"];
        if obs["medium"] != "photograph" || obs["layout"] != "single_scene" {
            continue;
        }
        let details = obs["person_observations"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| (r["action"].as_str().unwrap_or(""), r["face_id"].as_str()))
            .chain(
                obs["visible"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| (r["detail"].as_str().unwrap_or(""), r["face_id"].as_str())),
            );
        let mut found = BTreeMap::<&str, BTreeSet<String>>::new();
        for (detail, face) in details {
            if let Some(event) = visible_kind(detail) {
                let ids = found.entry(event).or_default();
                if let Some(person) = face.and_then(|f| named_faces.get(f)) {
                    ids.insert((*person).into());
                }
            }
        }
        for (event, ids) in found {
            let anchor = assets
                .get(source.as_str())
                .filter(|a| crate::metadata::fine_gps_usable(a))
                .and_then(|a| a.gps);
            let groups = observed.entry((event, day)).or_default();
            // A shared day alone does not identify an event. Use the same small
            // place, and keep unlocated images as independent observations.
            let matches: Vec<_> = groups
                .iter()
                .enumerate()
                .filter(|(_, g)| {
                    g.anchor.zip(anchor).is_some_and(|(a, b)| {
                        crate::geography::distance_km(a, b) <= crate::metadata::FINE_GPS_RADIUS_KM
                    }) && (ids.is_empty() || g.people.is_empty() || !ids.is_disjoint(&g.people))
                })
                .map(|(i, _)| i)
                .collect();
            if let [i] = matches.as_slice() {
                groups[*i].people.extend(ids);
                groups[*i].sources.push(source.clone());
            } else {
                groups.push(Occasion {
                    anchor,
                    people: ids,
                    sources: vec![source.clone()],
                });
            }
        }
    }
    for ((event, day), occasion) in observed
        .into_iter()
        .flat_map(|(key, groups)| groups.into_iter().map(move |g| (key, g)))
    {
        let people: Vec<_> = occasion.people.into_iter().collect();
        let participant_note = if people.is_empty() {
            " Participants are unresolved."
        } else {
            " Named participants are tentatively linked to the visible activity."
        };
        let mut claim = new_claim(
            "important_dates",
            people,
            format!("{event} celebration"),
            format!(
                "The sampled photos show signs of a {event_lower} celebration on {day}.{participant_note}",
                event_lower = event.to_lowercase()
            ),
            "proposed interpretation",
            occasion.sources,
            dates,
        );
        claim.predicate = "observed_occasion".into();
        claim.attribution = "Capture date and visible scene cues".into();
        claim.context = json!({"kind":"important_date","occasion":event,"observed_date":day,"stated_date":null});
        claims.push(claim);
    }
    let mut seen = BTreeSet::new();
    for fact in facts
        .iter()
        .filter(|f| f.kind == "event" && f.confidence.is_none_or(|c| c >= 0.8))
    {
        let Some(event) = kind(&format!("{} {}", fact.label, fact.value)) else {
            continue;
        };
        let stated = stated_day(&fact.document_date)
            .or_else(|| stated_day(&fact.value))
            .map(|day| day.to_string());
        let partial = if stated.is_none() {
            month_day(&fact.document_date)
        } else {
            None
        };
        if !seen.insert((
            fact.source.as_str(),
            event,
            stated.clone().or(partial.clone()),
        )) {
            continue;
        }
        let detail = if let Some(day) = &stated {
            format!(
                "The source states {day} for this {}. Attendance and the identities of the people involved remain open.",
                event.to_lowercase()
            )
        } else if let Some(partial) = &partial {
            format!(
                "The document gives {partial} for this {}. The year is unresolved.",
                event.to_lowercase()
            )
        } else {
            format!(
                "The source mentions a {}. Its event date is unresolved.",
                event.to_lowercase()
            )
        };
        let mut claim = new_claim(
            "important_dates",
            vec![],
            format!("{event} mentioned in a document"),
            detail,
            "observed pattern",
            vec![fact.source.clone()],
            dates,
        );
        claim.predicate = "stated_occasion".into();
        claim.fact_ids = vec![fact.id.clone()];
        claim.attribution = "Document statement".into();
        claim.context = json!({"kind":"important_date","occasion":event,"observed_date":dates.get(&fact.source),"stated_date":stated,"stated_month_day":partial});
        claims.push(claim);
    }
    // Greetings and announcements sometimes lack the document structure that
    // would route them to extraction. Retain only a literal, unambiguous date
    // printed in the same reliable OCR row as the occasion.
    for (source, body) in ocr {
        for (i, row) in body["ocr"].as_array().into_iter().flatten().enumerate() {
            let Some(text) = row["text"]
                .as_str()
                .filter(|_| row["confidence"].as_f64().is_some_and(|c| c >= 0.8))
            else {
                continue;
            };
            let Some(event) = kind(text) else {
                continue;
            };
            let stated = unique_day(text).map(|d| d.to_string());
            let partial = if stated.is_none() {
                month_day(text)
            } else {
                None
            };
            let Some(day) = stated.as_ref().or(partial.as_ref()) else {
                continue;
            };
            if !seen.insert((source.as_str(), event, Some(day.clone()))) {
                continue;
            }
            let mut claim = new_claim(
                "important_dates",
                vec![],
                format!("{event} date mentioned in text"),
                format!(
                    "Saved text mentions {day} with a {}. The intended date and whose occasion it was are open for review.",
                    event.to_lowercase()
                ),
                "proposed interpretation",
                vec![source.clone()],
                dates,
            );
            claim.predicate = "stated_occasion".into();
            claim.attribution = "Date and occasion in the same OCR region".into();
            claim.context = json!({"kind":"important_date","occasion":event,"observed_date":dates.get(source),"stated_date":stated,"stated_month_day":partial,"ocr_region":format!("T{}",i+1)});
            claims.push(claim);
        }
    }
}
