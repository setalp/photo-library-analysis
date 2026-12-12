//! Source-backed coverage, never model-derived memory or relationship evidence.
use super::*;
use std::cmp::Reverse;

// Partial dates are ordering keys only. Zero month/day denotes missing precision;
// these keys are never serialized as a fabricated calendar date.
fn date_key(date: &DateValue) -> Option<[i32; 3]> {
    if date.validate().is_err() {
        return None;
    }
    match date {
        DateValue::Day {
            year, month, day, ..
        } => Some([*year, (*month).into(), (*day).into()]),
        DateValue::Month { year, month, .. } => Some([*year, (*month).into(), 0]),
        DateValue::Year { year, .. } => Some([*year, 0, 0]),
        _ => None,
    }
}
fn position(row: &EvidenceRecord, index: &EvidenceIndex) -> Option<i64> {
    row.observed
        .start
        .as_ref()
        .or(row.observed.end.as_ref())
        .and_then(date_key)
        .or_else(|| {
            row.root_sources
                .iter()
                .filter_map(|s| index.sources.get(s))
                .find_map(|asset| {
                    super::super::index::capture_date(asset).and_then(|date| date_key(&date))
                })
        })
        .map(|[y, m, d]| i64::from(y) * 372 + i64::from(m) * 31 + i64::from(d))
}
fn context(row: &EvidenceRecord) -> Option<String> {
    match &row.feature {
        EvidenceFeature::PersonAppearance { scene, .. } if !scene.trim().is_empty() => Some(
            scene
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase(),
        ),
        EvidenceFeature::Context { feature, .. } => Some(format!("context/{feature:?}")),
        _ => None,
    }
}

/// Opposition/new candidate sides and complete actor pairs take precedence in
/// the caller. Then favor canonical independent groups, distinct contexts and
/// temporal spread, rather than opaque evidence IDs or repeated exports.
pub(super) fn selection_key(
    row: &EvidenceRecord,
    selected: &[EvidenceRecord],
    index: &EvidenceIndex,
    groups: &relationships::SourceExamples<'_>,
) -> (bool, bool, Reverse<i64>, Option<i64>) {
    let represented: BTreeSet<_> = selected
        .iter()
        .flat_map(|r| &r.root_sources)
        .map(|source| groups.unit(source))
        .collect();
    let new_group = row
        .root_sources
        .iter()
        .any(|s| !represented.contains(&groups.unit(s)));
    let new_context =
        context(row).is_some_and(|c| !selected.iter().filter_map(context).any(|old| old == c));
    let time = position(row, index);
    let spread = time
        .map(|t| {
            selected
                .iter()
                .filter_map(|r| position(r, index))
                .map(|old| t.abs_diff(old).min(i64::MAX as u64) as i64)
                .min()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    (!new_group, !new_context, Reverse(spread), time)
}

pub(super) fn summary(packet: &Packet) -> Value {
    let reverse: BTreeMap<_, _> = packet.aliases.iter().map(|(a, id)| (id, a)).collect();
    let mut groups = BTreeMap::<String, BTreeSet<String>>::new();
    for row in &packet.evidence {
        for source in &row.root_sources {
            groups
                .entry(
                    packet
                        .source_groups
                        .get(source)
                        .cloned()
                        .unwrap_or_else(|| format!("source/{source}")),
                )
                .or_default()
                .insert(row.id.clone());
        }
    }
    let mut episodes = vec![];
    for ids in groups.values() {
        let rows: Vec<_> = packet
            .evidence
            .iter()
            .filter(|row| ids.contains(&row.id))
            .collect();
        let mut dates: Vec<_> = rows
            .iter()
            .flat_map(|r| [&r.observed.start, &r.observed.end])
            .flatten()
            .filter_map(|d| date_key(d).map(|key| (key, d.clone())))
            .collect();
        dates.sort_by_key(|(key, _)| *key);
        let observed = Period {
            start: dates.first().map(|(_, d)| d.clone()),
            end: dates.last().map(|(_, d)| d.clone()),
        };
        let participants: BTreeSet<_> = rows
            .iter()
            .flat_map(|r| scope::subjects(&r.feature))
            .collect();
        episodes.push((dates.first().map(|(key,_)| *key), json!({"evidence":ids.iter().filter_map(|id| reverse.get(id)).collect::<Vec<_>>(),"observed":observed,"participants":participants})));
    }
    episodes.sort_by(|a, b| {
        a.0.cmp(&b.0).then(
            a.1["evidence"]
                .to_string()
                .cmp(&b.1["evidence"].to_string()),
        )
    });
    json!({"scope":"supplied_evidence_only","canonical_source_groups":groups.len(),
        "dated_groups":episodes.iter().filter(|(date,_)|date.is_some()).count(),
        "omitted_evidence_rows":packet.omitted_evidence.len(),
        "episodes":episodes.into_iter().map(|(_,row)|row).collect::<Vec<_>>()})
}

/// Counts over every scanned photo with detected faces, not only the observed
/// sample: how often, how long and in which owner-named albums two people
/// appear together. Returns None when either person has no saved face group.
pub(super) fn library_statistics(index: &EvidenceIndex, subjects: &[SubjectRef]) -> Option<Value> {
    let [first, second] = subjects else {
        return None;
    };
    let (a, b) = (
        index.appearances.get(&first.id)?,
        index.appearances.get(&second.id)?,
    );
    let both: BTreeSet<&String> = a.intersection(b).collect();
    if both.is_empty() {
        return None;
    }
    let mut faces_per_photo = BTreeMap::<&String, usize>::new();
    for photos in index.appearances.values() {
        for photo in photos {
            *faces_per_photo.entry(photo).or_default() += 1;
        }
    }
    let assets: Vec<_> = both
        .iter()
        .filter_map(|id| index.sources.get(*id))
        .collect();
    let days: BTreeSet<_> = assets
        .iter()
        .filter_map(|a| a.capture_day.as_deref())
        .collect();
    let years: BTreeSet<_> = days.iter().filter_map(|d| d.get(..4)).collect();
    let places: BTreeSet<_> = assets
        .iter()
        .filter_map(|a| a.gps)
        .map(|[lat, lon]| ((lat * 20.0).round() as i64, (lon * 20.0).round() as i64))
        .collect();
    let mut albums = BTreeMap::<String, usize>::new();
    let mut tags = BTreeMap::<String, usize>::new();
    for asset in &assets {
        let mut seen = BTreeSet::new();
        for value in &asset.metadata.values {
            let counts = match value.field.as_str() {
                "album" => &mut albums,
                "people_tag" => &mut tags,
                _ => continue,
            };
            if let Some(text) = value.value.as_str()
                && seen.insert((value.field.as_str(), text))
            {
                *counts.entry(text.chars().take(80).collect()).or_default() += 1;
            }
        }
    }
    let top = |counts: BTreeMap<String, usize>| {
        let mut rows: Vec<_> = counts.into_iter().collect();
        rows.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
        rows.into_iter()
            .take(6)
            .map(|(name, photos)| json!({"name":name,"photos":photos}))
            .collect::<Vec<_>>()
    };
    let mut statistics = json!({
        "scope":"all_scanned_photos_with_detected_faces",
        "photos_with_both": both.len(),
        "photos_with_only_these_two": both.iter().filter(|p| faces_per_photo.get(*p) == Some(&2)).count(),
        "first_subject_photos": a.len(),
        "second_subject_photos": b.len(),
        "days_with_both": days.len(),
        "years_with_both": years,
        "distinct_places_with_both": places.len(),
        "albums_with_both": top(albums),
        "people_tags_on_shared_photos": top(tags),
    });
    // Names the owner typed during review ("Mom", a shared surname) are often
    // the strongest single cue for a guess.
    let name = |subject: &SubjectRef| {
        index
            .scope
            .as_ref()
            .filter(|scope| scope.named_subject_ids.contains(&subject.id))
            .and_then(|_| index.entities.get(&subject.id))
            .map(|entity| entity.display_label.chars().take(80).collect::<String>())
    };
    statistics["first_subject_name"] = json!(name(first));
    statistics["second_subject_name"] = json!(name(second));
    if let Some(owner) = index.scope.as_ref().and_then(|s| s.owner.as_ref()) {
        statistics["library_owner"] = json!(if owner == first {
            "first_subject"
        } else if owner == second {
            "second_subject"
        } else {
            "neither"
        });
    }
    // How this person ranks among everyone pictured with the dossier owner.
    if let Some(owner) = index.scope.as_ref().and_then(|s| s.owner.as_ref())
        && let Some(other) = [first, second].into_iter().find(|s| *s != owner)
        && [first, second].contains(&owner)
        && let Some(own) = index.appearances.get(&owner.id)
    {
        let shared = |photos: &BTreeSet<String>| own.intersection(photos).count();
        let mine = shared(&index.appearances[&other.id]);
        let others: Vec<_> = index
            .appearances
            .iter()
            .filter(|(id, _)| **id != owner.id)
            .map(|(_, photos)| shared(photos))
            .filter(|n| *n > 0)
            .collect();
        statistics["rank_among_people_pictured_with_owner"] =
            json!(1 + others.iter().filter(|n| **n > mine).count());
        statistics["people_pictured_with_owner"] = json!(others.len());
    }
    Some(statistics)
}
