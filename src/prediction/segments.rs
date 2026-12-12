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
    // A saved segment with exactly this row's evidence is the same segment.
    // Without this, rows of one question that share sources (an observed visit
    // and a guessed role at the same place) would be re-identified on every
    // derivation and the dossier revision would never settle.
    let mut taken = BTreeSet::new();
    let exact: Vec<Option<usize>> = observed
        .iter()
        .map(|(_, evidence, sources)| {
            let found = previous.iter().enumerate().position(|(i, p)| {
                !taken.contains(&i) && p.evidence_ids == *evidence && p.source_ids == *sources
            });
            taken.extend(found);
            found
        })
        .collect();
    observed
        .iter()
        .enumerate()
        .map(|(i, (period, evidence, sources))| {
            if let Some(old) = exact[i] {
                let mut segment = previous[old].clone();
                segment.observed = period.clone();
                return Ok(segment);
            }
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
