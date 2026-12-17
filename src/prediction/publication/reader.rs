//! Presentation only: no analytical input, membership or source mutations.
use crate::prediction::{DossierEntity, Prediction, SubjectKind};
use anyhow::Result;
use std::{collections::BTreeSet, fmt::Write};
pub(super) const VERSION: &str = "dossier-reader-7";

/// People the owner named who have no finding of their own but are in this
/// many days of photos still appear under People.
const OFTEN_PICTURED_DAYS: usize = 5;
const OFTEN_PICTURED_MAX: usize = 8;

pub(crate) fn render_owner(
    entities: &[DossierEntity],
    predictions: &[Prediction],
    sources: &std::collections::BTreeMap<String, crate::model::Asset>,
    animals: &[crate::prediction::animal_domain::AnimalCard],
    scope: &crate::prediction::scope::DossierScope,
    narrative: Option<&crate::prediction::narrative::Narrative>,
) -> Result<String> {
    let Some(owner) = &scope.owner else {
        // People are final after Continue, so the only way to a dossier about
        // you is a new run whose sample includes photos of you.
        return Ok("# Your dossier\n\nNo one was marked as ‘This is me’, so this report has no owner. To get a dossier about you, start a new run with a larger sample that includes photos of you.\n".into());
    };
    let name = entities
        .iter()
        .find(|e| e.subject == *owner)
        .map(|e| e.display_label.as_str())
        .unwrap_or("You");
    let mut text = format!(
        "# Dossier for {}\n\nBased on saved local evidence about you and your named connections.\n\n",
        escaped(name)
    );
    if let Some(narrative) = narrative.filter(|n| !n.paragraphs.is_empty()) {
        writeln!(text, "## Profile\n")?;
        for paragraph in &narrative.paragraphs {
            writeln!(text, "{}\n", escaped(paragraph))?;
        }
        writeln!(
            text,
            "_Written by the local model from the findings below; it can be wrong._\n"
        )?;
    }
    // Anyone with a finding anywhere on the page, so the often-pictured list
    // under People leaves out those found later under Places or Travel.
    let people_with_findings: BTreeSet<String> = predictions
        .iter()
        .filter(|p| !p.wording.is_empty())
        .flat_map(|p| &p.subjects)
        .filter(|s| s.id != owner.id)
        .map(|s| s.id.clone())
        .collect();
    for (domain, heading) in [
        ("relationships", "People"),
        ("places", "Places"),
        ("work_education", "Work and education"),
        ("travel", "Travel"),
        ("dates", "Dates"),
        ("identity", "Identity"),
        ("animals", "Animal connections"),
    ] {
        // One line per finding as read: two documents spelling a name in
        // different case are one line citing both.
        let mut rows: Vec<(String, String, Vec<&Prediction>)> = vec![];
        for prediction in predictions
            .iter()
            .filter(|p| p.domain == domain && !p.wording.is_empty())
        {
            let wording = prediction.wording.clone();
            let labels = prediction
                .subjects
                .iter()
                .filter(|s| s.id != owner.id)
                .filter_map(|s| entities.iter().find(|e| e.subject == *s))
                .map(|e| crate::prediction::domains::readable_case(&e.display_label))
                // The wording already names its place or trip.
                .filter(|label| !names(&wording, label))
                .collect::<Vec<_>>()
                .join(", ");
            // People by id; a name read from documents by its readable
            // spelling, so two documents spelling it in different case share
            // a row.
            let subject_keys: Vec<String> = prediction
                .subjects
                .iter()
                .map(|s| match entities.iter().find(|e| e.subject == *s) {
                    Some(e) if e.origin == crate::prediction::EntityOrigin::Documentary => {
                        format!(
                            "document:{}",
                            crate::prediction::domains::readable_case(&e.display_label)
                                .to_lowercase()
                        )
                    }
                    _ => s.id.clone(),
                })
                .collect();
            let key = row_key(&wording, subject_keys.iter().map(String::as_str));
            match rows.iter_mut().find(|(k, _, _)| *k == key) {
                Some((_, _, same)) => same.push(prediction),
                None => rows.push((key, labels, vec![prediction])),
            }
        }
        // The order a reader wants: closest roles, the current home and the
        // latest trips first. A sort by key keeps ties in finding order.
        rows.sort_by_key(|(_, _, same)| reading_order(domain, same[0]));
        let mut rows: Vec<(Option<String>, String, Vec<&Prediction>)> = if domain == "travel" {
            merged_trips(rows)
        } else {
            rows.into_iter()
                .map(|(_, l, same)| (None, l, same))
                .collect()
        };
        // The best-guess documents row says nothing more than the name read
        // from those documents.
        if domain == "identity" {
            let names: BTreeSet<String> = rows
                .iter()
                .flat_map(|(_, _, same)| document_names(&same[0].wording))
                .collect();
            rows.retain(|(_, labels, same)| {
                !(same[0].wording.starts_with(DOCUMENT_GUESS)
                    && names.contains(&labels.to_lowercase()))
            });
        }
        // A connection seen in one photo is listed once, by name, rather than
        // as a row of its own.
        // A connection seen with the owner on a single day is a hint, listed
        // once by name rather than as a row of its own. A stated relationship
        // and the closest roles (partner, parent, sibling) keep their rows.
        let mut once = vec![];
        if domain == "relationships" {
            rows.retain(|(_, labels, same)| {
                let days: BTreeSet<&str> = same
                    .iter()
                    .flat_map(|p| &p.period.source_ids)
                    .filter_map(|id| sources.get(id)?.capture_day.as_deref())
                    .collect();
                let photos: BTreeSet<&String> =
                    same.iter().flat_map(|p| &p.period.source_ids).collect();
                let stated = same.iter().any(|p| {
                    p.detail
                        .starts_with(crate::prediction::domains::STATED_BASIS)
                });
                let close = crate::prediction::narrative::rank(same[0]).role <= 2;
                let single = !stated && !close && days.len() <= 1 && photos.len() <= 3;
                if single {
                    let unresolved = same[0].candidates.iter().any(|c| {
                        c.leading
                            && c.predicate == crate::prediction::Predicate::UnresolvedConnection
                    });
                    once.push(if unresolved {
                        labels.clone()
                    } else {
                        format!("{labels} ({})", same[0].wording.to_lowercase())
                    });
                }
                !single
            });
        }
        let often = if domain == "relationships" {
            often_pictured(entities, owner, &people_with_findings)
        } else {
            vec![]
        };
        if rows.is_empty() && often.is_empty() && once.is_empty() {
            continue;
        }
        writeln!(text, "## {heading}\n")?;
        for (wording, labels, same) in rows {
            let prediction = same[0];
            let wording = wording.unwrap_or_else(|| prediction.wording.clone());
            // Findings shown as one row are described by all their photos,
            // not the first finding's alone.
            let detail = if same.len() > 1
                && !same.iter().any(|p| {
                    p.detail
                        .starts_with(crate::prediction::domains::STATED_BASIS)
                }) {
                let photos: BTreeSet<String> = same
                    .iter()
                    .flat_map(|p| p.period.source_ids.iter().cloned())
                    .collect();
                // Keep the first finding's reason; only its photo count
                // changes to cover every finding in the row.
                merged_detail(
                    &prediction.detail,
                    &super::support_note(sources, &prediction.period.source_ids),
                    &super::support_note(sources, &photos),
                )
            } else {
                prediction.detail.clone()
            };
            // Prediction and photo IDs stay in the saved JSON publication,
            // where the app resolves them; the readable report leaves them out.
            writeln!(
                text,
                "- **{}**{}{}\n",
                escaped(&wording),
                if labels.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", escaped(&labels))
                },
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", escaped(&detail))
                }
            )?;
        }
        if !once.is_empty() {
            writeln!(
                text,
                "Seen with you on only one day, so treat these as hints: {}.\n",
                escaped(&once.join(", "))
            )?;
        }
        if !often.is_empty() {
            writeln!(
                text,
                "Also often in your photos, with no role guessed yet:\n"
            )?;
            for entity in often {
                writeln!(
                    text,
                    "- **{}** — in photos from {} days.\n",
                    escaped(&entity.display_label),
                    entity.distinct_days
                )?;
            }
        }
    }
    if !animals.is_empty() {
        writeln!(text, "## Named animals\n")?;
        for animal in animals {
            let species = animal
                .species_candidates
                .iter()
                .max_by(|a, b| a.score.total_cmp(&b.score))
                .map(|c| match c.species {
                    crate::animals::Species::Cat => "Probably a cat. ",
                    crate::animals::Species::Dog => "Probably a dog. ",
                })
                .unwrap_or_default();
            let photos: BTreeSet<&str> = animal
                .occurrences
                .iter()
                .map(|o| o.source_id.as_str())
                .collect();
            let when = match (animal.first_day.as_deref(), animal.last_day.as_deref()) {
                (Some(a), Some(b)) => {
                    format!(", {}", crate::prediction::domains::day_span(a, b))
                }
                _ => String::new(),
            };
            writeln!(
                text,
                "- **{}** — {species}Seen in {} {}{when}.\n",
                escaped(&animal.display_label),
                photos.len(),
                if photos.len() == 1 { "photo" } else { "photos" },
            )?;
        }
    }
    if predictions.is_empty() {
        writeln!(
            text,
            "No supported findings about you in the examined evidence yet.\n"
        )?;
    }
    Ok(text)
}

const DOCUMENT_NAME: &str = "Name on your documents: ";
const DOCUMENT_GUESS: &str = "Probably your documents";

/// The names a "Name on your documents: …" finding gives, lowercased and
/// without a trailing note such as " (probably yours)". Several names are
/// joined with " · ".
fn document_names(wording: &str) -> Vec<String> {
    wording
        .split(" · ")
        .filter_map(|part| part.strip_prefix(DOCUMENT_NAME))
        .map(|name| {
            let name = match name.rfind(" (") {
                Some(at) if name.ends_with(')') => &name[..at],
                _ => name,
            };
            name.trim().to_lowercase()
        })
        .collect()
}

/// Sort key within a section: role closeness, then most recent first, then
/// best supported. Identity rows keep their finding order.
fn reading_order(domain: &str, prediction: &Prediction) -> (u8, i64, isize) {
    let rank = crate::prediction::narrative::rank(prediction);
    match domain {
        "relationships" => (rank.role, 0, rank.support),
        "places" => (rank.role, i64::from(rank.recency), rank.support),
        "travel" => (0, -day_number(&prediction.period.observed.start), 0),
        "dates" => (rank.role, day_number(&prediction.period.observed.start), 0),
        _ => (0, 0, 0),
    }
}

fn day(date: &Option<crate::prediction::types::DateValue>) -> Option<chrono::NaiveDate> {
    match date.as_ref()? {
        crate::prediction::types::DateValue::Day {
            year, month, day, ..
        } => chrono::NaiveDate::from_ymd_opt(*year, u32::from(*month), u32::from(*day)),
        _ => None,
    }
}

fn day_number(date: &Option<crate::prediction::types::DateValue>) -> i64 {
    use chrono::Datelike;
    day(date).map_or(0, |d| i64::from(d.num_days_from_ce()))
}

/// Trips whose dates overlap or follow on within a day are one journey:
/// "Trip · Springfield; Shelbyville · 2 Mar – 9 Mar 2011". Rows arrive
/// newest first; a merged row cites every photo of the trips it joins.
fn merged_trips<'a>(
    rows: Vec<(String, String, Vec<&'a Prediction>)>,
) -> Vec<(Option<String>, String, Vec<&'a Prediction>)> {
    type Journey<'a> = (
        Option<(chrono::NaiveDate, chrono::NaiveDate)>,
        Vec<String>,
        String,
        Vec<&'a Prediction>,
    );
    let mut journeys: Vec<Journey<'a>> = vec![];
    // Swept in start order, so a chain of overlapping trips becomes one.
    let mut rows: Vec<_> = rows
        .into_iter()
        .map(|(_, labels, same)| {
            let period = &same[0].period.observed;
            let span = day(&period.start).map(|a| (a, day(&period.end).unwrap_or(a).max(a)));
            (span, labels, same)
        })
        .collect();
    rows.sort_by_key(|(span, _, _)| span.map(|(a, _)| a));
    for (span, labels, same) in rows {
        // "Trip · <place> · <dates>"
        let place = same[0]
            .wording
            .split(" · ")
            .nth(1)
            .unwrap_or_default()
            .to_string();
        let last = journeys.last_mut().filter(|j| match (j.0, span) {
            (Some((_, end)), Some((start, _))) => start <= end + chrono::Duration::days(1),
            _ => false,
        });
        match last {
            Some(journey) => {
                let (a, b) = journey.0.unwrap();
                let (_, d) = span.unwrap();
                journey.0 = Some((a, b.max(d)));
                if !place.is_empty() && !journey.1.contains(&place) {
                    journey.1.push(place);
                }
                journey.3.extend(same);
            }
            None => journeys.push((span, vec![place], labels, same)),
        }
    }
    // Newest journey first; undated trips last.
    journeys.sort_by_key(|j| std::cmp::Reverse(j.0.map(|(a, _)| a)));
    let (dated, undated): (Vec<_>, Vec<_>) = journeys.into_iter().partition(|j| j.0.is_some());
    let journeys: Vec<Journey<'a>> = dated.into_iter().chain(undated).collect();
    journeys
        .into_iter()
        .map(|(span, places, labels, same)| {
            let wording = (same.len() > 1).then_some(span).flatten().map(|(a, b)| {
                format!(
                    "Trip · {} · {}",
                    places.join("; "),
                    crate::prediction::domains::day_span(&a.to_string(), &b.to_string())
                )
            });
            (wording, labels, same)
        })
        .collect()
}

/// Named people with no finding, most-photographed first. The owner usually
/// holds the camera, so the people closest to them are often the ones least
/// often pictured with them.
pub(crate) fn often_pictured<'a>(
    entities: &'a [DossierEntity],
    owner: &crate::prediction::SubjectRef,
    covered: &BTreeSet<String>,
) -> Vec<&'a DossierEntity> {
    let mut often: Vec<_> = entities
        .iter()
        .filter(|e| {
            e.subject.kind == SubjectKind::Person
                && e.subject != *owner
                && e.origin == crate::prediction::EntityOrigin::FaceCluster
                && !e.display_label.starts_with("Person ")
                && !covered.contains(&e.subject.id)
                && e.distinct_days >= OFTEN_PICTURED_DAYS
        })
        .collect();
    often.sort_by(|a, b| {
        b.distinct_days
            .cmp(&a.distinct_days)
            .then(a.display_label.cmp(&b.display_label))
    });
    often.truncate(OFTEN_PICTURED_MAX);
    often
}

/// Findings read the same way about the same people share a row. Wording
/// is compared without case; subjects by the keys given, so two different
/// people both called "Alex" stay apart.
fn row_key<'a>(wording: &str, subjects: impl Iterator<Item = &'a str>) -> String {
    let mut ids: Vec<&str> = subjects.collect();
    ids.sort_unstable();
    format!("{}\u{1f}{}", wording.to_lowercase(), ids.join("\u{1f}"))
}

/// A merged row keeps its first finding's reason; only the photo count at
/// its end changes to cover every finding in the row.
fn merged_detail(detail: &str, own_note: &str, merged_note: &str) -> String {
    let reason = detail.strip_suffix(own_note).unwrap_or(detail).trim_end();
    if reason.is_empty() {
        merged_note.into()
    } else {
        format!("{reason} {merged_note}")
    }
}

fn escaped(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
        .replace('\\', "\\\\")
        .replace('*', "\\*")
        .replace('[', "\\[")
        .replace('<', "&lt;")
}
pub(super) fn render(entities: &[DossierEntity], predictions: &[Prediction]) -> Result<String> {
    let mut text = String::from(
        "# Library Atlas dossier\n\nAutomatically generated predictions from saved local evidence.\n\n",
    );
    let mut covered = BTreeSet::new();
    for person in entities
        .iter()
        .filter(|e| e.subject.kind == SubjectKind::Person)
    {
        writeln!(text, "## {}\n", escaped(&person.display_label))?;
        let findings: Vec<_> = predictions
            .iter()
            .filter(|p| p.subjects.contains(&person.subject) && !p.wording.is_empty())
            .collect();
        if findings.is_empty() {
            writeln!(
                text,
                "No supported findings in the examined evidence yet.\n"
            )?;
        }
        for p in findings {
            covered.insert(&p.id);
            let names = p
                .subjects
                .iter()
                .filter(|s| s.id != person.subject.id)
                .filter_map(|s| entities.iter().find(|e| e.subject == *s))
                .map(|e| escaped(&e.display_label))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                text,
                "- **{}** — {}. {}",
                escaped(&p.wording),
                names,
                escaped(&p.detail)
            )?;
            writeln!(
                text,
                "  Prediction `{}`; sources: {}.\n",
                p.id,
                p.source_examples
                    .iter()
                    .map(|s| format!("`{s}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
    }
    // A source-backed finding can concern only an organization, place, animal
    // or document subject. Preserve it even when no person owns a section.
    let remaining: Vec<_> = predictions
        .iter()
        .filter(|p| !p.wording.is_empty() && !covered.contains(&p.id))
        .collect();
    if !remaining.is_empty() {
        writeln!(text, "## Other supported findings\n")?;
        for p in remaining {
            let names = p
                .subjects
                .iter()
                .filter_map(|s| entities.iter().find(|e| e.subject == *s))
                .map(|e| escaped(&e.display_label))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                text,
                "- **{}** — {}. {}",
                escaped(&p.wording),
                names,
                escaped(&p.detail)
            )?;
            writeln!(
                text,
                "  Prediction `{}`; sources: {}.\n",
                p.id,
                p.source_examples
                    .iter()
                    .map(|s| format!("`{s}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
    }
    Ok(text)
}

/// Whether `text` contains `phrase` as whole words, ignoring case: "Ed" is not
/// named by "Source-backed association".
fn names(text: &str, phrase: &str) -> bool {
    let words = |t: &str| -> Vec<String> {
        t.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let (text, phrase) = (words(text), words(phrase));
    !phrase.is_empty() && text.windows(phrase.len()).any(|w| w == phrase.as_slice())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_label_counts_as_named_only_as_whole_words() {
        assert!(super::names(
            "Visited · Near Springfield",
            "near springfield"
        ));
        assert!(!super::names("Source-backed association", "Ed"));
        assert!(!super::names("Visited · Near Salisbury", "Al"));
    }

    use super::*;
    use crate::prediction::{EntityOrigin, SubjectRef};

    fn fixture() -> (Vec<DossierEntity>, Prediction) {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../contracts/predictive-dossier-v1.fixture.json"
        ))
        .unwrap();
        let prediction: Prediction =
            serde_json::from_value(fixture["predictions"][0].clone()).unwrap();
        let entities = prediction
            .subjects
            .iter()
            .map(|subject| entity(subject.clone()))
            .collect();
        (entities, prediction)
    }
    fn entity(subject: SubjectRef) -> DossierEntity {
        DossierEntity {
            display_label: subject.id.clone(),
            subject,
            entity_revision: "fictional".into(),
            aliases: vec![],
            origin: EntityOrigin::Documentary,
            owner: false,
            source_subject_links: Default::default(),
            thumbnail_source: None,
            distinct_days: 0,
            coverage: Default::default(),
        }
    }
    #[test]
    fn personless_findings_keep_labels_and_source_citations() {
        let (_, mut p) = fixture();
        let subject = SubjectRef {
            kind: SubjectKind::Organization,
            id: "Fictional <Cooperative>".into(),
            generation: "fictional".into(),
            membership_revision: None,
        };
        p.subjects = vec![subject.clone()];
        p.wording = "Organization identity".into();
        let reader = render(&[entity(subject)], std::slice::from_ref(&p)).unwrap();
        assert!(reader.contains("## Other supported findings"));
        assert!(reader.contains("Fictional &lt;Cooperative>"));
        assert!(reader.contains("**Organization identity**"));
        assert!(reader.contains(&format!("Prediction `{}`", p.id)));
        assert!(reader.contains("`source-a`"));
    }
    #[test]
    fn person_sections_are_preserved_without_duplicating_covered_findings() {
        let (entities, p) = fixture();
        let reader = render(&entities, std::slice::from_ref(&p)).unwrap();
        assert!(reader.contains("## p1\n") && reader.contains("## p2\n"));
        assert_eq!(reader.matches(&format!("Prediction `{}`", p.id)).count(), 2);
        assert!(!reader.contains("## Other supported findings"));
        let mut standalone = p.clone();
        standalone.id = "standalone".into();
        standalone.subjects = vec![];
        let mixed = render(&entities, &[p, standalone]).unwrap();
        assert!(mixed.starts_with(&reader));
        assert_eq!(mixed.matches("Prediction `standalone`").count(), 1);
        assert_eq!(
            render(&[], &[]).unwrap(),
            "# Library Atlas dossier\n\nAutomatically generated predictions from saved local evidence.\n\n"
        );
    }
}

#[cfg(test)]
mod row_tests {
    use super::*;

    #[test]
    fn document_names_leave_out_their_note() {
        assert_eq!(
            document_names("Name on your documents: Alex Morgan (probably yours)"),
            vec!["alex morgan"]
        );
        assert_eq!(
            document_names(
                "Name on your documents: Alex Morgan · Name on your documents: Sam Morgan (probably yours)"
            ),
            vec!["alex morgan", "sam morgan"]
        );
        assert!(document_names("Possible home · Springfield").is_empty());
    }

    #[test]
    fn rows_merge_by_person_and_keep_their_reason() {
        let first = row_key("Friend", ["owner", "alex-1"].into_iter());
        // Another person with the same name is another row.
        assert_ne!(first, row_key("Friend", ["owner", "alex-2"].into_iter()));
        // The same people with the wording in other case share a row.
        assert_eq!(first, row_key("FRIEND", ["alex-1", "owner"].into_iter()));
        assert_eq!(
            merged_detail(
                "Pictured with you often. From 2 photos on 2 days in 2020.",
                "From 2 photos on 2 days in 2020.",
                "From 5 photos on 4 days between 2019 and 2020."
            ),
            "Pictured with you often. From 5 photos on 4 days between 2019 and 2020."
        );
        assert_eq!(
            merged_detail(
                "From 2 photos on 2 days in 2020.",
                "From 2 photos on 2 days in 2020.",
                "From 5 photos."
            ),
            "From 5 photos."
        );
    }

    #[cfg(test)]
    mod layout_tests {
        use super::*;
        fn fixture() -> Prediction {
            let fixture: serde_json::Value = serde_json::from_str(include_str!(
                "../../../contracts/predictive-dossier-v1.fixture.json"
            ))
            .unwrap();
            serde_json::from_value(fixture["predictions"][0].clone()).unwrap()
        }
        fn dated(wording: &str, first: (i32, u8, u8), last: (i32, u8, u8)) -> Prediction {
            use crate::prediction::types::DateValue;
            let mut p = fixture();
            let day = |(year, month, day): (i32, u8, u8)| DateValue::Day {
                year,
                month,
                day,
                calendar: "gregorian".into(),
                source_offset: None,
            };
            p.wording = wording.into();
            p.period.observed.start = Some(day(first));
            p.period.observed.end = Some(day(last));
            p
        }
        fn led_by(mut p: Prediction, predicate: crate::prediction::Predicate) -> Prediction {
            for (i, c) in p.candidates.iter_mut().enumerate() {
                c.leading = i == 0;
            }
            p.candidates[0].predicate = predicate;
            p
        }

        #[test]
        fn overlapping_trips_read_as_one_journey_and_rows_follow_reading_order() {
            use crate::prediction::Predicate;
            let long = dated(
                "Trip · Springfield · 2 Mar – 9 Mar 2011",
                (2011, 3, 2),
                (2011, 3, 9),
            );
            let inside = dated(
                "Trip · Shelbyville · 3 Mar – 4 Mar 2011",
                (2011, 3, 3),
                (2011, 3, 4),
            );
            let next_day = dated(
                "Trip · Ogdenville · 10 Mar 2011",
                (2011, 3, 10),
                (2011, 3, 10),
            );
            let later = dated(
                "Trip · Capital City · 1 Jun 2011",
                (2011, 6, 1),
                (2011, 6, 1),
            );
            let mut rows: Vec<(String, String, Vec<&Prediction>)> =
                [&long, &inside, &next_day, &later]
                    .into_iter()
                    .map(|p| (p.wording.clone(), String::new(), vec![p]))
                    .collect();
            rows.sort_by_key(|(_, _, same)| reading_order("travel", same[0]));
            let merged = merged_trips(rows);
            assert_eq!(merged.len(), 2);
            assert_eq!(merged[0].0, None);
            assert_eq!(merged[0].2[0].wording, later.wording);
            assert_eq!(
                merged[1].0.as_deref(),
                Some("Trip · Springfield; Shelbyville; Ogdenville · 2 Mar – 10 Mar 2011")
            );
            assert_eq!(merged[1].2.len(), 3);

            let partner = led_by(
                dated("Possible partner", (2014, 1, 1), (2022, 1, 1)),
                Predicate::PartnerOf,
            );
            let friend = led_by(
                dated("Possible friend", (2020, 1, 1), (2026, 1, 1)),
                Predicate::FriendOf,
            );
            assert!(
                reading_order("relationships", &partner) < reading_order("relationships", &friend)
            );
            let old_home = led_by(
                dated("Possible home · Shelbyville", (2019, 1, 1), (2023, 1, 1)),
                Predicate::LivesAt,
            );
            let new_home = led_by(
                dated("Possible home · Springfield", (2025, 1, 1), (2026, 1, 1)),
                Predicate::LivesAt,
            );
            assert!(reading_order("places", &new_home) < reading_order("places", &old_home));
        }
    }
}
