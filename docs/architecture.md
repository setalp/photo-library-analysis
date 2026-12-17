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
| [`src/connected/`](../src/connected/), [`prediction/`](../src/prediction/) | Source-linked claims, comparisons, review, synthesis, and publication. |
| [`src/store.rs`](../src/store.rs), [`store/`](../src/store/) | SQLite sessions, schema, and shared persistence operations. |
| [`native/`](../native/), [`worker/`](../worker/) | Vision/OCR/face adapters and the SwiftPM inference executable. SwiftPM source links point to the canonical files in `native/`. |
| [`contracts/`](../contracts/), [`data/`](../data/), [`patches/`](../patches/) | Versioned prompts/schemas, offline map data, and the pinned inference dependency patch. |
| [`scripts/`](../scripts/), [`tests/`](../tests/) | Build/check entry points and regression harnesses. |

## Analysis flow

1. Inventory all selected Takeout parts, identifying duplicates, sidecars, and
   unsupported or unreadable entries. Many photos sharing one exact capture instant at
   midnight on 1 January carry a camera's reset default and are left undated.
2. Run face/OCR discovery, plus a bounded model preview when the sample is not
   focused on owner-with-named photos, to guide sampling.
3. Pause for identity review. **Continue analysis** records confirmation.
4. Freeze the visual sample and observe its photos, retaining valid sections of
   partially rejected responses.
5. Extract document facts. The `reconcile` stage then reads source text,
   checks pair photos and runs bounded hypothesis comparisons, all from saved
   evidence. The older reconciliation prompt is not used.
6. Assemble source-linked findings, audit them, and publish an immutable report. The readable
   report lists closest roles, the current home and the latest trips first,
   joins overlapping trips into one journey and keeps finding and photo IDs in
   the saved JSON only; a short model-written profile opens it.

Names, merges, splits, hiding, “This is me” and undo operate on stable evidence
IDs, and only while the run waits at the review: Continue needs exactly one
person marked “This is me” (none only when a completed face scan found no face
at all, ignoring photos that could not be read; hidden groups still count), and after it the engine refuses further
edits. Naming does not repeat inference; the sample is frozen after Continue,
and names decide whether it is focused on photos of the owner with named people. The saved
report is read-only.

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

## Local inference worker

One worker process holds the model. A request may carry a `prefix`: instructions
shared by many requests, placed before the image and the request's own text (the
wording is unchanged, only the order). The worker keeps the KV cache of at most
two such prefixes, keyed by exact token IDs, and prefills only the rest of each
request. Text-only requests without a `prefix` reuse the longest prefix they share
with recent requests. The pinned Gemma patch keeps an image block bidirectional
when it starts after cached tokens. During constrained decoding, tokens the
grammar forces (for example JSON keys) are read in the same forward pass as the
sampled token that precedes them. Batched rows join the decoding batch as they
reach each other's position; tokens decoded while catching up are ordinary
output. Requests can set `prefix_cache` or `fast_forward` to false for parity
checks.

Photo observation sends up to four photos per batch (peak about 9.4 GB, within a
16 GB Mac). If the worker stops during a batch of more than one photo, which is
usually memory pressure or a stall, the rest of the run halves the width: four,
then two (about 8.6 GB), then one. Each photo of the stopped batch is retried
with its original request.

## Persistence and recovery

Each run has an `atlas.json` identity marker and a SQLite database. Worker/model
hashes, sampling policy, attempts, and budgets stay pinned across restarts; a
run started by another app or model version cannot reopen its review or
continue, and the app asks for a new run. Run status checks this live against
the workers and model the app would use, so returning to the matching version
makes the run continue again. Worker
requests have a deadline covering writes and reads; retired workers are reaped.
Transport interruption and content rejection have different retry semantics.

A pipeline job owns the workspace lock. `Store::snapshot()` provides coherent
reads; `edit()` and `write()` provide explicit short transactions. Nested readers
retain their snapshot until the last reader leaves, and a writer cannot commit
through an active reader. The review-open check and each feedback edit commit
together, as do the owner check and the Continue confirmation.

Report preparation uses a read snapshot and stages immutable files. A revision
check inside the write transaction prevents stale publication after concurrent
analysis writes. Mutable convenience filenames update after commit. Report windows
load Markdown and visual data from the same saved publication and compare its ID
with `publication-status` to load the latest one. Only the latest report is kept:
the save that replaces it deletes older reports, their findings, evidence rows and
files. A report saved by another app version is neither read, rebuilt nor
deleted; the app asks for a new run.

## Optional AI dossier

The engine stays offline. `cloud-pack` is a read-only command
([`cloud_pack.rs`](../src/cloud_pack.rs)): it builds a filtered text pack from the
run, with bank and card numbers and the names of possible children replaced by
labels and schools where a possible child appears reduced to their area, and
returns the exact request text with built-in prompts and a private legend of what
each label stands for. The owner makes no choices: the only input after the local
report is the Gemini key, and the engine's choices file holds just the day the
pack is for.

The app does all networking. `GeminiClient` talks only to Google's Interactions
API; the key lives in the Keychain (`KeychainStore`) and goes only in a request
header. `CloudJobs` saves "starting" before each paid request and the job number
after it, keeps a job list outside the runs, and holds a lock per run, so quitting
or a second app copy never loses a job or pays twice without asking. `CloudModel`
is owned by the app, not a window; `CloudChecks` checks replies for children's names,
place clues and the statement rules. Results are saved with owner-only permissions
in the run's `cloud` folder, and Google's stored copy is deleted once saved; a
delete that fails is noted on the job and tried again later.

Building names come from Google Maps, which Gemini cannot use in the same request
as Google Search. The engine writes one request per home and workplace, for the
12 with the most days, in the pack's order (each with its busiest 15 m point and
what the offline map has there); the app sends them one after another as one
conversation (`previous_interaction_id`), then sends the dossier as the next turn
of it.
Each answer is one line: the building, a runner-up, street, neighbourhood and
city. Google Maps' answers reach the dossier only as conversation history, never
written into the pack. The dossier may repeat a building name in its own text,
and that text is part of the later quiz request. Each Maps turn re-reads the
earlier ones, so the chain costs more with each place: about $3 for ten.
Their copies stay at Google until the dossier ends, then are deleted; the dossier
window shows each answer followed by its Google Maps sources.

Source-cache readers lock and hash the opened file under the cache lock, preventing
eviction or replacement while a source is in use. Build/install scripts also stage
complete generations before replacement. See [Releasing](releasing.md) for artifact
verification and [Evaluation](evaluation.md) for accuracy and performance work.
