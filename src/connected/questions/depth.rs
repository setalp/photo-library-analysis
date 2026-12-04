use super::{Dates, EvidenceRow, Index, Sources, counted};
use chrono::{Datelike, NaiveDate};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn pair_coverage(
    ix: &Index,
    left: &str,
    right: &str,
    shared: &Sources,
    contexts: &[(&str, &Sources)],
) -> (Value, Vec<EvidenceRow>) {
    let days = ix.days(shared);
    let (Some(&first), Some(&last)) = (days.first(), days.last()) else {
        return (json!([]), vec![]);
    };
    let compared = [left, right]
        .into_iter()
        .flat_map(|id| ix.person_sources.get(id).into_iter().flatten())
        .filter(|s| {
            ix.dates
                .get(*s)
                .is_some_and(|d| (first.year()..=last.year()).contains(&d.year()))
        });
    let either = ix
        .independent(compared.cloned())
        .union(shared)
        .cloned()
        .collect::<Sources>();
    let total = ix.days(&either).len();
    let mut rows = vec![ix.comparison(
        format!("Both are pictured on {} of {total} checked dates featuring either person between {} and {}.", days.len(), first.year(), last.year()),
        &either,
        shared,
    )];
    let mut years = BTreeMap::<i32, (Sources, Sources)>::new();
    for source in &either {
        years
            .entry(ix.dates[source].year())
            .or_default()
            .0
            .insert(source.clone());
    }
    for source in shared {
        years
            .entry(ix.dates[source].year())
            .or_default()
            .1
            .insert(source.clone());
    }
    let mut profiles = vec![];
    let mut details = vec![];
    for (year, (population, pair)) in years {
        let together = ix.days(&pair).len();
        let observed = ix.days(&population).len();
        let tags: Vec<_> = contexts
            .iter()
            .filter_map(|(tag, sources)| {
                let covered: Sources = sources.intersection(&pair).cloned().collect();
                let count = ix.days(&covered).len();
                (count != 0).then_some((*tag, count))
            })
            .collect();
        profiles.push(
            json!({"year":year, "together_days":together, "either_days":observed, "contexts":tags}),
        );
        if together != 0 && observed >= 2 {
            let text = tags
                .iter()
                .map(|(tag, count)| format!("{tag} on {}", counted(*count, "date")))
                .collect::<Vec<_>>()
                .join(", ");
            let settings = if text.is_empty() {
                String::new()
            } else {
                format!(" Shared settings include {text}.")
            };
            details.push((year, ix.comparison(
                format!("In {year}, both are pictured on {together} of {observed} checked dates featuring either person.{settings}"),
                &population,
                &pair,
            )));
        }
    }
    if details.len() >= 2 {
        rows.push(details.remove(0).1);
        rows.push(details.pop().unwrap().1);
    }
    (json!(profiles), rows)
}

/// Different views of a date are one opportunity to observe recurrence.
fn repeated(
    ix: &Index,
    ids: &Sources,
    keys: impl Fn(&str) -> Vec<String>,
) -> BTreeMap<String, Sources> {
    let mut by_key = BTreeMap::<String, Sources>::new();
    for id in ids.iter().filter(|id| ix.ordinary(id)) {
        for key in keys(id) {
            by_key.entry(key).or_default().insert(id.clone());
        }
    }
    by_key.retain(|_, sources| ix.days(sources).len() >= 2);
    by_key
}

#[derive(Default)]
pub(super) struct Change {
    pub(super) axes: usize,
    pub(super) rows: Vec<EvidenceRow>,
}

pub(super) fn compare_periods(ix: &Index, before: &Sources, after: &Sources) -> Change {
    let checked = |sources: &Sources| {
        sources
            .iter()
            .filter(|id| ix.ordinary(id))
            .cloned()
            .collect::<Sources>()
    };
    let (before, after) = (checked(before), checked(after));
    let mut result = Change::default();
    let (n, m) = (ix.days(&before).len(), ix.days(&after).len());
    if n < 3 || m < 3 {
        return result;
    }
    let people = |s: &str| {
        ix.faces
            .get(s)
            .into_iter()
            .flatten()
            .filter(|p| ix.owner.as_ref() != Some(*p))
            .cloned()
            .collect::<Vec<_>>()
    };
    let settings = |s: &str| {
        ["home", "work", "study", "social"]
            .into_iter()
            .filter(|tag| ix.clear(s, tag))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let activities = |s: &str| {
        ix.scenes[s]
            .observation
            .person_observations
            .iter()
            .flatten()
            .filter(|r| ix.face_person.get(&r.face_id) == ix.owner.as_ref() && ix.owner.is_some())
            .filter_map(|r| super::topics::topic(&r.action, false))
            .collect::<Vec<_>>()
    };
    let population: Sources = before.union(&after).cloned().collect();
    let before_after = [
        (
            "Named people pictured",
            repeated(ix, &before, people),
            repeated(ix, &after, people),
        ),
        (
            "Repeated scene settings",
            repeated(ix, &before, settings),
            repeated(ix, &after, settings),
        ),
        (
            "Repeated activities of the owner",
            repeated(ix, &before, activities),
            repeated(ix, &after, activities),
        ),
    ];
    for (label, earlier, later) in before_after {
        let strongest = |here: &BTreeMap<String, Sources>,
                         elsewhere: &BTreeMap<String, Sources>| {
            here.iter()
                .filter(|(key, _)| !elsewhere.contains_key(*key))
                .max_by_key(|(_, ids)| ix.days(ids).len())
                .map(|(key, ids)| (key.clone(), ids.clone()))
        };
        if let (Some((old, a)), Some((new, b))) =
            (strongest(&earlier, &later), strongest(&later, &earlier))
        {
            let (old, new) = if label.starts_with("People") {
                (&ix.names[&old], &ix.names[&new])
            } else {
                (&old, &new)
            };
            result.axes += 1;
            result.rows.push(ix.comparison(
                format!("{label} changed in the checked sample. Earlier, {old} on {} of {n} checked dates. Later, {new} on {} of {m} checked dates.", ix.days(&a).len(), ix.days(&b).len()),
                &population,
                &a.union(&b).cloned().collect(),
            ));
        }
    }
    result
}

pub(super) fn recurrence(
    ix: &Index,
    dates: &Dates,
    by_day: &BTreeMap<NaiveDate, Sources>,
) -> Vec<EvidenceRow> {
    let population: Sources = dates
        .iter()
        .flat_map(|d| by_day.get(d).into_iter().flatten())
        .cloned()
        .collect();
    let scene_years = population
        .iter()
        .filter(|id| ix.ordinary(id))
        .map(|id| ix.dates[id].year())
        .collect::<BTreeSet<_>>();
    let pictured = repeated(ix, &population, |id| {
        ix.faces.get(id).into_iter().flatten().cloned().collect()
    });
    let years = |sources: &Sources| {
        ix.days(sources)
            .into_iter()
            .map(|d| d.year())
            .collect::<BTreeSet<_>>()
    };
    let mut recurring: Vec<_> = pictured
        .iter()
        .filter(|(_, s)| years(s).len() >= 2)
        .collect();
    recurring.sort_by_key(|(name, s)| (std::cmp::Reverse(years(s).len()), *name));
    recurring.into_iter().take(2).map(|(person, sources)| {
        let name = &ix.names[person];
        let also = years(sources).into_iter().map(|v| v.to_string()).collect::<Vec<_>>().join(", ");
        ix.comparison(
            format!("{name} is pictured in {also}, across {}. Checked scenes are available in {} for this comparison.", counted(years(sources).len(), "year"), counted(scene_years.len(), "year")),
            &population,
            sources,
        )
    }).collect()
}
