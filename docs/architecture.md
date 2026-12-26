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
run, with bank and card numbers replaced by labels and people the owner did not
name left out, and returns the exact request text with built-in prompts and a
private legend of what each label stands for. Every name the owner gave, a
possible child's included, is sent as written; a name read from documents is a
person only when it is the owner's or one the owner gave, and is then that
person. The owner makes no choices: the only input after the
local report is the Gemini key, and the engine's choices file holds just the day
the pack is for.

The pack opens with an overview ([`cloud_pack/life.rs`](../src/cloud_pack/life.rs))
so the dossier can join facts through people: each named person's photos by year,
where and with whom they are pictured most, the owner's life year by year with
homes and workplaces in order, the camera and phone models the photos name, and
every amount of money read in a photo; then the stretches of years with no home
or workplace, with the people pictured most then, and the circles: named people
often pictured together on the same days, each linked to most of the others, so
that one person in most photos (a partner) or two pairs pictured years apart do
not tie everyone together. Photos someone else shared in count towards the
owner's years only when the owner is in them. Its header lists the dates set aside as
not when the photos were taken: a camera's default (cleared at import), a date
typed in by hand, or one from a reset camera clock
(`photo_dates::clock_resets`); the cameras list marks a camera used on one day
only as a date nothing checks, unless another camera took photos that day or
someone in its photos is in another camera's photos within three days: not the
owner, nor anyone pictured on so many days that they are near any date by
chance. A home or
workplace within 2 km of an earlier one says how far apart they are. The
day-by-day part gives each day with someone pictured, an album or such a camera a
line of its own, with the people of its photos with a position and of those
without kept apart, so a person is never joined to a trip, an album or a place
from another day. Homes and workplaces are chosen year by year, so the pack
lets each take in nearby photos from the weeks either side of its period, so
that a move in November starts the new home then; never past the home or
workplace before or after it, nor by more than a year, so visits to an old home
after a move do not stretch it.

The app does all networking. `GeminiClient` talks only to Google's Interactions
API; the key is kept in memory until the app quits, never saved, and goes only in a
request header. A job left at Google by a quit waits for the key to be entered again. `CloudJobs` saves "starting" before each paid request and the job number
after it, keeps a job list outside the runs, and holds a lock per run, so quitting
or a second app copy never loses a job or pays twice without asking. `CloudModel`
is owned by the app, not a window; `CloudChecks` checks replies for labels and
the statement rules. Results are saved with owner-only permissions
in the run's `cloud` folder, and Google's stored copy is deleted once saved; a
delete that fails is noted on the job and tried again while the app has the key it was
sent with, or when that key is next entered.

Building names come from Google Maps, which Gemini cannot use in the same request
as Google Search. The engine writes one request per home and workplace, for the
20 with the most days, in the pack's order (each with its busiest 15 m point and
what the offline map has there); the app sends them one after another, each a
request of its own, and deletes each one's copy at Google once its answer is
saved. The dossier request then carries them as earlier turns of its own input
(`user_input` and `model_output` steps before the pack), so each answer is billed
once more, not again with every later place. A saved answer is reused when the
dossier is tried again with the same request (each job keeps a hash of what it
asked, as the numbering follows the pack's order); **Create again** or **Delete
AI dossier** asks anew.
Each answer is one line: the building, a runner-up, street, neighbourhood and
city. Google Maps' answers reach the dossier only as conversation history, never
written into the pack. The dossier may repeat a building name in its own text,
and that text is part of the later quiz request. The dossier window shows each
answer followed by its Google Maps sources.

Research comes next, the same way. The engine's first request (R00) is about the
owner, when they have a full name
([owner prompt](../contracts/cloud-owner-v1.prompt.txt)): their other names and
usernames to try, their homes, workplaces and long stays with the years, their
circles, and the years the photos do not place. Then it writes one request per adult
the owner named with a full name (two words, or one in a script that writes a
whole name without spaces, such as Chinese), a name given twice once, for the 40
pictured on the most days
([research prompt](../contracts/cloud-research-v1.prompt.txt)), each with what
the photos say about them: years, areas, who they are pictured with, their
circle, and the open stretches they appear in. The app sends R00 alone and waits for it;
its question and answer, when a page fits, then start every other request's
conversation, so a school or employer it names can find people whose pages write
their name differently. If it fails, the others go without it, and an answer
already paid for without it is kept if it works on a later try. Google bills every search, so this
first look is short; when it finds a page about the person, the app sends a second
request in the same conversation for their work, schools and cities
([second prompt](../contracts/cloud-research-more-v1.prompt.txt)), and its answer
replaces the first. If that one fails, the first answer stands. The app sends the others four at a time, each
with Google Search and URL context and nothing else, and adds the answers to the
dossier's conversation history after Google Maps'. An answer that found no page about
a person is passed on as not to be searched for again, so the dossier does not take
someone else of the same name for them. A request that fails leaves
that person out; quitting lets each request already sent end as it would leave it
alone. Once the pack is sent there is no Stop until the dossier is back: Google
Maps, research and the dossier run to the end, and only a request still running
at Google is carried on when the run is shown again and the key entered. The quiz follows the
dossier without another click, as a job of its own: the click that creates the dossier
leaves `sent/quiz.wanted`, and the job list shows whether its quiz was sent, so a quit or a switch to another
run in between only delays it, and a dossier without that file never sends a quiz unasked.
The window shows the dossier once the quiz has ended too, however it ended. The quiz can be
stopped, and only the owner's Write the quiz sends another. The research replies' search links are shown with the
dossier's, as Google requires. `scripts/evaluation/cloud_scores.py` compares the
dossiers made on a Mac by numbers only (searches, cost, labels left in, the
quiz's True shares by type and topic).

Source-cache readers lock and hash the opened file under the cache lock, preventing
eviction or replacement while a source is in use. Build/install scripts also stage
complete generations before replacement. See [Releasing](releasing.md) for artifact
verification and [Evaluation](evaluation.md) for accuracy and performance work.
