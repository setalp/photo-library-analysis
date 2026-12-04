#!/usr/bin/env python3
"""Audit a completed fixture rehearsal without changing its durable workspace.

This checks completion and export integrity, not semantic accuracy. Use
check_attribution.py separately for the frozen development expectations.
"""
import argparse
import hashlib
import json
from pathlib import Path
import sqlite3
import statistics


def audit(directory):
    work = directory / "run"
    summary = json.loads((directory / "summary.json").read_text())
    manifest = json.loads((work / "connected-profile.manifest.json").read_text())
    checks = {}
    with sqlite3.connect((work / "atlas.sqlite3").resolve().as_uri() + "?mode=ro", uri=True) as db:
        state = dict(db.execute("SELECT key,value FROM state"))
        plan = json.loads(state["fresh_pipeline"])
        extraction = json.loads(state["connected_extraction_plan"])
        reconciliation = json.loads(state["reconciliation_plan"])
        preflight = json.loads(state["fresh_preflight"])
        jobs = list(db.execute("SELECT id,phase,status,attempts,body,raw FROM visual_jobs"))
        native = list(db.execute("SELECT status,body FROM observations"))
        image_metrics = list(db.execute(
            "SELECT elapsed_ms,detail FROM runtime_ledger WHERE phase='visual-observation' AND status='complete'"))
        image_seconds = [row[0] / 1000 for row in image_metrics]
        checks["harness_passed"] = summary.get("passed") is True
        checks["controller_complete"] = plan["state"] == "complete"
        checks["shared_completion_audit"] = plan["outcomes"].get("completion_audit", {}).get("complete") is True
        shared = plan["outcomes"].get("completion_audit", {})
        checks["all_required_phases_done"] = all(shared.get("checks", {}).get(phase) is True
                                               for phase in ('observe', 'context', 'documents', 'reconcile'))
        checks["all_required_native_work_done"] = shared.get("native", {}).get("complete") is True
        excluded = {row[0] for row in db.execute("SELECT asset FROM exclusions WHERE active=1")}
        selected = {row["asset"] for row in plan["outcomes"]["freeze"]["selected"]} - excluded
        observed = {row[0] for row in db.execute(
            "SELECT asset FROM visual_jobs WHERE phase='observe' AND status='done'")} - excluded
        covered = {asset for packet in reconciliation["packets"] for asset in packet["assets"]}
        checks["selected_images_complete"] = selected == observed
        checks["observed_sources_reconciled"] = observed <= covered
        checks["document_queue_complete"] = (
            plan["outcomes"]["documents"]["state"] == "complete"
            and shared.get("checks", {}).get("documents") is True
        )
        checks["reconciliation_queue_complete"] = (
            plan["outcomes"]["reconcile"]["state"] == "complete"
            and shared.get("checks", {}).get("reconcile") is True
        )
        checks["current_report_revision"] = manifest.get("publication_id", manifest["revision"]) == state["connected_latest"]
        checks["controller_export_matches"] = manifest == plan["outcomes"]["export"]
        checks["native_ocr_regions_retained"] = manifest["coverage"].get("native_ocr_rejected_regions", 0) == 0
        checks["video_payloads_skipped"] = preflight["skipped_videos"] == 1 and preflight["video_payload_reads"] == 0
        # The fixture harness deliberately kills one worker. Any further automatic
        # recovery needs investigation even if the controller eventually succeeds.
        checks["no_unplanned_recoveries"] = len(plan["recoveries"]) == int(summary["worker_death_injected"])
        saved_path = directory / "before-resume.json"
        if saved_path.exists():
            saved = json.loads(saved_path.read_text())
            current = {row[0]: [row[3], hashlib.sha256(row[4].encode()).hexdigest()]
                       for row in jobs if row[2] == "done"}
            checks["completed_checkpoints_preserved"] = all(current.get(key) == value for key, value in saved.items())
    for key, name in (("sha256", manifest.get("reader_file", "connected-profile.md")),
                      ("complete_sha256", manifest["complete_file"]),
                      ("source_index_sha256", manifest["source_index_file"])):
        checks[key + "_verified"] = hashlib.sha256((work / name).read_bytes()).hexdigest() == manifest[key]
    responses = [json.loads(row[5]) for row in jobs if row[5]]
    responses += [json.loads(row[1]).get("metrics", {}) for row in image_metrics]
    images = [json.loads(row[5]) for row in jobs if row[1] == "observe" and row[2] == "done"]
    return {
        "passed": all(checks.values()), "checks": checks,
        "seconds": summary["seconds"], "state": plan["state"],
        "selected_images": len(images), "document_packets": len(extraction["packets"]),
        "retained_document_regions": sum(len(packet["rows"]) for packet in extraction["packets"]),
        "reconciliation_packets": len(reconciliation["packets"]),
        "unsettled_jobs": sum(row[2] != "done" for row in jobs),
        "automatic_recoveries": len(plan["recoveries"]),
        "injected_worker_death": summary["worker_death_injected"],
        "native_ocr_rejected_regions": manifest["coverage"].get("native_ocr_rejected_regions", 0),
        "successful_image_median_seconds": statistics.median(image_seconds) if image_seconds else None,
        "peak_mlx_bytes": max((row.get("peak_mlx_bytes", 0) for row in responses), default=0),
        "semantic_limit": "Runtime, coverage and export integrity only; semantic checks are separate.",
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    result = audit(args.directory)
    text = json.dumps(result, indent=2) + "\n"
    if args.output:
        args.output.write_text(text)
    print(text, end="")
    raise SystemExit(0 if result["passed"] else 1)
