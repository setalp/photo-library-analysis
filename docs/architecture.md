# Architecture

Library Atlas has a SwiftUI desktop app, a Rust engine, and local native/model
workers. The desktop invokes the engine through a JSON CLI; the engine owns
workspace state and orchestrates analysis. See [Workflow](workflow.md) for commands
and [Engine contracts](../contracts/README.md) for formats and limits.

## Code map

| Area | Responsibility |
| --- | --- |
| [`desktop/`](../desktop/) | SwiftUI views; `AtlasModel` and feature extensions hold UI state. `EngineClient` owns child processes and cancellation, `RunController` owns resume decisions, and `ModelSetup` manages model installation. |
| [`src/workflow/`](../src/workflow/) | Pipeline stages, checkpoints, recovery, and coverage. |
| [`src/inventory.rs`](../src/inventory.rs), [`metadata.rs`](../src/metadata.rs), [`sampling.rs`](../src/sampling.rs) | Archive provenance, metadata conflicts, and deterministic sample selection. |
| [`src/scouting/`](../src/scouting/), [`face_clustering.rs`](../src/face_clustering.rs) | Face groups and reversible identity review. |
| [`src/connected/`](../src/connected/), [`reconcile/`](../src/reconcile/) | Source-linked claims, comparisons, review, synthesis, and publication. |
| [`src/store.rs`](../src/store.rs), [`store/`](../src/store/) | SQLite sessions, schema, and shared persistence operations. |
| [`native/`](../native/), [`worker/`](../worker/) | Vision/OCR/face adapters and the SwiftPM inference executable. SwiftPM source links point to the canonical files in `native/`. |
| [`contracts/`](../contracts/), [`data/`](../data/), [`patches/`](../patches/) | Versioned prompts/schemas, offline map data, and the pinned inference dependency patch. |
| [`scripts/`](../scripts/), [`tests/`](../tests/) | Build/check entry points and regression harnesses. |

## Analysis flow

1. Inventory all selected Takeout parts, identifying duplicates, sidecars, and
   unsupported or unreadable entries.
2. Run face/OCR discovery and a bounded model preview to guide sampling.
3. Pause for identity review. **Feedback completed** records confirmation.
4. Freeze the visual sample and observe its photos, retaining valid sections of
   partially rejected responses.
5. Extract document facts and perform bounded follow-up and reconciliation.
6. Assemble source-linked findings, audit them, and publish an immutable report.

Names, merges, splits, exclusions, and undo operate on stable evidence IDs.
Naming does not repeat inference or change frozen sample membership. Source
exclusions remove active evidence while retaining saved observations and history.

## Evidence boundaries

Analysis stays on-device after dependency/model setup. Capture dates, document
dates, OCR text, face identities, and model interpretations keep separate provenance.
A saved document does not establish the library owner's identity or circumstances.
Reports expose sources, uncertainty, and gaps; they may contain sensitive literal
document values. Relationship roles remain qualified hypotheses.

Comparison rules construct typed evidence rows. The model selects evidence IDs;
published sentences retain the engine's wording and source membership. Presence
is derived from original observations before publication filtering, so withholding
prose cannot turn a depicted face into a physically present person.

## Persistence and recovery

Each run has an `atlas.json` identity marker and a SQLite database. Worker/model
hashes, sampling policy, attempts, and budgets stay pinned across restarts. Worker
requests have a deadline covering writes and reads; retired workers are reaped.
Transport interruption and content rejection have different retry semantics.

A pipeline job owns the workspace lock. `Store::snapshot()` provides coherent
reads; `edit()` and `write()` provide explicit short transactions. Nested readers
retain their snapshot until the last reader leaves, and a writer cannot commit
through an active reader. Feedback and dependent invalidation commit together.

Report preparation uses a read snapshot and stages immutable files. A revision
check inside the write transaction prevents stale publication after concurrent
edits. Mutable convenience filenames update after commit. Report windows load
Markdown and visual data from the same saved publication; older reports remain
readable without being rewritten.

Source-cache readers lock and hash the opened file under the cache lock, preventing
eviction or replacement while a source is in use. Build/install scripts also stage
complete generations before replacement. See [Releasing](releasing.md) for artifact
verification and [Evaluation](evaluation.md) for accuracy and performance work.
