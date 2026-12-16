use crate::{
    model::Inventory,
    store::{Store, atomic_write},
};
use anyhow::Result;
use serde_json::json;
use std::{collections::BTreeMap, fmt::Write, path::Path};

/// The full report: summary plus one JSON line of source evidence per asset.
/// For a large library this is over 100 MB, so only the explicit `report`
/// command writes it.
pub fn render(inventory: &Inventory) -> String {
    let mut out = render_summary(inventory);
    out.push_str("\n## Source evidence\n\nOriginal source values remain distinct. Conflicting capture times or positions are not silently resolved. Source paths stay in the local database.\n\n```jsonl\n");
    for a in &inventory.assets {
        let values:Vec<_>=a.metadata.values.iter().map(|v|json!({"source":if v.source.starts_with("takeout:"){"takeout"}else{&v.source},"field":v.field,"value":v.value})).collect();
        writeln!(out,"{}",json!({"id":a.id,"kind":a.kind,"copies":a.copies.len(),"capture_day":a.capture_day,"capture_utc":a.capture_utc,"gps":a.gps,"date_conflict":a.date_conflict,"gps_conflict":a.gps_conflict,"origin":a.origin,"metadata":values,"warning_count":a.metadata.warnings.len()})).unwrap();
    }
    out.push_str("```\n");
    out
}

/// Coverage and capture timeline only: small whatever the library size.
pub fn render_summary(inventory: &Inventory) -> String {
    let mut out = String::from("# Library Atlas — metadata inventory\n\n");
    let c = &inventory.coverage;
    writeln!(
        out,
        "Run: `{}`  \nSnapshot: `{}`  \nInventory complete: {}\n",
        inventory.run_id, inventory.snapshot, inventory.complete
    )
    .unwrap();
    out.push_str("This report describes the supplied export. Capture coverage is not a measure of daily routines, ownership, attendance or time spent. Visual content, faces and text have not yet been analyzed.\n\n");
    writeln!(out,"## Coverage\n\n| Measure | Count |\n| --- | ---: |\n| Archives | {} |\n| Archive entries | {} |\n| Media copies | {} |\n| Unique stills | {} |\n| Unique videos | {} |\n| Duplicate media copies | {} |\n| Sidecars | {} |\n| Matched sidecars | {} |\n| Ambiguous sidecars | {} |\n| Unmatched sidecars | {} |\n| Other entries | {} |\n| Failed entries | {} |\n| Unprocessed entries | {} |\n| Dated unique assets | {} |\n| GPS-bearing unique assets | {} |\n| Conflicting dates | {} |\n| Conflicting GPS | {} |\n| Extraction warnings | {} |\n",
        c.archive_count,c.entries,c.media_occurrences,c.unique_stills,c.unique_videos,c.duplicate_copies,c.sidecars,c.matched_sidecars,c.ambiguous_sidecars,c.unmatched_sidecars,c.other_entries,c.failed_entries,c.queued_entries,c.dated_assets,c.gps_assets,c.conflicting_dates,c.conflicting_gps,c.extraction_warnings).unwrap();
    if c.skipped_videos > 0 {
        writeln!(out, "Videos skipped by the frozen photo-only policy: {} ({} bytes). Video content and metadata were not read. Associated video sidecars skipped: {}.\n", c.skipped_videos,c.skipped_video_bytes,c.skipped_video_sidecars).unwrap();
    }
    writeln!(out, "Sampling denominator: {} supported unique photos. Unsupported/unclassified files skipped without reading their payloads: {} ({} bytes). Types and counts: {}. RAW support is not assumed from the extension.\n",c.unique_stills,c.skipped_unsupported_entries,c.skipped_unsupported_bytes,json!(c.skipped_unsupported_types)).unwrap();
    let mut months = BTreeMap::<String, (usize, usize, usize)>::new();
    for a in &inventory.assets {
        let month = a
            .capture_day
            .as_deref()
            .and_then(|d| d.get(..7))
            .unwrap_or("Unknown or conflicting");
        let entry = months.entry(month.into()).or_default();
        if a.kind == "still" {
            entry.0 += 1;
        } else {
            entry.1 += 1;
        }
        entry.2 += usize::from(a.gps.is_some());
    }
    out.push_str("## Capture timeline\n\nCounts refer to unique supplied assets. Local dates are used when present; otherwise the date is UTC. Missing periods are coverage gaps.\n\n| Period | Stills | Videos | With GPS |\n| --- | ---: | ---: | ---: |\n");
    for (month, (stills, videos, gps)) in months {
        writeln!(out, "| {month} | {stills} | {videos} | {gps} |").unwrap();
    }
    out
}

/// Written at every import. Nothing in the run reads it, so it carries only
/// the summary; `atlas report` writes the per-asset listing on request.
pub fn export(store: &Store, path: &Path) -> Result<()> {
    let inventory = store.inventory()?;
    let mut text = render_summary(&inventory);
    text.push_str("\nPer-asset source evidence is not written at import; run `report` to write the full listing.\n");
    atomic_write(path, text.as_bytes())
}

/// The explicit `report` command: summary plus per-asset source evidence.
pub fn export_full(store: &Store, path: &Path) -> Result<()> {
    let inventory = store.inventory()?;
    atomic_write(path, render(&inventory).as_bytes())
}
