//! Observed segment identity follows evidence overlap, never changing boundaries.
use super::{Period, PeriodSegment, fingerprint};
use anyhow::Result;
use std::collections::BTreeSet;

pub fn reconcile(
    previous: &[PeriodSegment],
    observed: &[(Period, BTreeSet<String>)],
    generation: &str,
) -> Result<Vec<PeriodSegment>> {
    reconcile_sources(
        previous,
        &observed
            .iter()
            .map(|(p, e)| (p.clone(), e.clone(), e.clone()))
            .collect::<Vec<_>>(),
        generation,
    )
}

pub fn reconcile_sources(
    previous: &[PeriodSegment],
    observed: &[(Period, BTreeSet<String>, BTreeSet<String>)],
    generation: &str,
) -> Result<Vec<PeriodSegment>> {
    let overlaps: Vec<Vec<usize>> = observed
        .iter()
        .map(|(_, _, sources)| {
            previous
                .iter()
                .enumerate()
                .filter(|(_, p)| !p.source_ids.is_disjoint(sources))
                .map(|(i, _)| i)
                .collect()
        })
        .collect();
    observed
        .iter()
        .enumerate()
        .map(|(i, (period, evidence, sources))| {
            let matches = &overlaps[i];
            if let [old] = matches.as_slice()
                && overlaps.iter().filter(|rows| rows.contains(old)).count() == 1
            {
                let mut segment = previous[*old].clone();
                segment.observed = period.clone();
                segment.evidence_ids = evidence.clone();
                segment.source_ids = sources.clone();
                return Ok(segment);
            }
            let predecessors: BTreeSet<_> =
                matches.iter().map(|i| previous[*i].id.clone()).collect();
            Ok(PeriodSegment {
                id: format!(
                    "segment-{}",
                    fingerprint(&(generation, evidence, &predecessors, i))?
                ),
                observed: period.clone(),
                effective: Period::default(),
                evidence_ids: evidence.clone(),
                source_ids: sources.clone(),
                predecessors,
            })
        })
        .collect()
}
