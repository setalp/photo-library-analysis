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
