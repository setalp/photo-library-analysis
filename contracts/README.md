# Engine contracts

This directory holds prompts, schemas, and model pins used by the Rust engine and
local workers. CLI examples are in [Workflow](../docs/workflow.md); transaction
and module boundaries are in [Architecture](../docs/architecture.md).

| Contract | Files and implementation |
| --- | --- |
| Visual observation | [Prompt](observation.prompt.txt), [schema](observation.schema.json), [`grounding.rs`](../src/grounding.rs). |
| Context observation | [Prompt](context-observation-v2.prompt.txt), [schema](context-observation-v2.schema.json), [`context_observation.rs`](../src/context_observation.rs). |
| Source reconciliation | [Prompt](reconciliation.prompt.txt), [schema](reconciliation.schema.json), [`reconcile/`](../src/reconcile/). |
| Model identity | [File hashes and revision](development-model.json). |

## Workspace and source identity

A run has a random 128-bit ID, an `atlas.json` marker, and `atlas.sqlite3`. The
engine rejects a nonempty directory without the marker and unsupported formats.

Archive members are identified by canonical archive path and central-directory
index. Member paths are never filesystem destinations. Media is hashed while
streaming; SHA-256 asset IDs identify exact bytes, and duplicate copies retain
all original locations. Extending inventory requires all selected ZIP parts.

Resume fingerprints cover archive size, modification time, and directory names,
lengths, and CRCs. They detect ordinary changes, not adversarial replacements
preserving those attributes. Selected originals are independently content-hashed
when extracted. Sidecars match only unambiguous exact sibling paths or titles in
the same archive directory, including across parts. Conflicts remain unresolved.
Capture, upload, and document dates stay separate; unknown offsets stay unknown.

## Worker protocol

Workers announce one JSON `ready` record, then exchange newline-delimited JSON
requests and responses. Native face/OCR boxes are normalized to the oriented
image with a top-left origin. Detection confidence does not establish identity.
The engine bounds protocol lines to 16 MiB, metadata requests to 60 seconds, and
native discovery to 90 seconds. Retiring workers closes their pipes and reaps
them; parent changes also terminate workers.

`AtlasInference` accepts single requests, batches of up to four, and token-count
envelopes. Each request has an ID, optional image path, prompt, JSON schema, and
output limit. Single and batch inference use the same greedy grammar path with
fast-forwarding disabled. Inputs are capped at 8,192 tokens; batching groups
measured inputs within 32 tokens and canonicalizes rotating KV caches before
concatenation. Independent row failures preserve other usable outputs.

Model files and workers are content-hashed before inference. Completed attempts,
raw output, validation errors, and consumed allowances remain saved. Resuming or
refreshing a plan cannot reset a budget. Repairs run one image at a time;
transport failures retire the worker and leave untouched requests uncharged.
Limits and accounting live in [`visual.rs`](../src/visual.rs),
[`execution.rs`](../src/execution.rs), and [`verification.rs`](../src/verification.rs).

## Observations and OCR

`atlas-observation-9` separates visual descriptions from literal documentary
statements. Documents and text-dominant images must have an empty `visible` array
and cannot also be ordinary photographs. `observation-contract` exposes the
current dynamic grammar, prompt, and source context.

Face references must resolve to native detections; model-supplied coordinates
are rejected. Documentary fields require a value inside the quote, a literal
label or `unlabeled text`, and cited OCR matching after whitespace/case
normalization. Punctuation and script marks remain significant. A subject/value
link must occur in the same OCR region; unsupported links become `unspecified`.
Null quotes with OCR references are copied from the cited regions.

Independent literal-field extraction retains printed fields omitted by the model
without assigning a person. OCR confidence below 0.8 stays visible as unresolved
and is withheld from reconciliation. This threshold is not a calibrated
probability, and OCR agreement establishes consistency rather than truth.

`atlas-text-verification-1` freezes uncertain OCR crops within the selected sample:
at most `min(64, ceil(N/5))` regions, two per image. Revised readings require exact
whitespace-normalized agreement with and without language correction, an
uncorrected score of at least 0.3, and a corrected score of at least 0.8 exceeding
the original. The status remains `crop_agreement_unverified`. Original OCR, crop
responses, geometry, and scores remain inspectable. `evidence --stage ocr` uses
revised readings; `evidence --stage original-ocr` retains originals.

## Sampling and identity review

Discovery policies freeze within a run. Temporal/source strata and approximately
5 km coverage cells are traversed deterministically. Twenty percent of the visual
target is reserved from the full eligible frame. The remaining selection balances
people, places, occasions, text, and general scenes with equal weights and a fixed
tie order. Allocation reasons, coverage credits, transfers, and fallbacks are saved.
Freeze waits for candidate processing or exhausted retries. Naming and merging
do not change selected membership.

`atlas-visual-development-3` manifests record parent-linked expansions and
`atlas-selection-basis-1` category queues. Expansion preserves earlier choices,
grows the reserve to `ceil(N/5)`, credits fixed selections once, and fills remaining
coverage deficits. Discovery pools and category queues do not grow from later
model results. Exclusions reduce active coverage without erasing history.
Unsupported/missing queues, shrinking, unreachable targets, and interrupted crop
preparation prevent expansion. Existing repair, crop, and time allowances are
cumulative; reconciliation becomes stale after expansion.

Fresh face groups use average-link cosine similarity of at least 0.45 with a
cross-group pair at 0.55 or above. Groups sharing an image cannot auto-join. These
are heuristic thresholds. Stable face IDs preserve names, owner labels, splits,
hiding, and different-person decisions. Edits are atomic and undoable; undoing
an older edit cannot erase a later rejection.

`suggest-people` returns at most twelve candidates above a 0.35 similarity floor;
it does not merge them. `refine-people` previews conservative automatic grouping,
and `feedback auto_group` applies a newly computed plan. Refinement cannot join
two reviewed anchors or override splits, rejections, exclusions, or hidden groups.
`merge_many` validates all selected groups before one undoable journal entry.

## Reconciliation and publication

| Request | Input | Output |
| --- | --- | --- |
| Source packet | Up to eight sources with OCR, observations, and counts | Up to three cited findings, or one for a focused claim; 900-token cap. |
| Cross-episode comparison | Up to nine typed evidence rows with source examples | One to three ranked evidence IDs; 80-token cap. |

Citations must resolve to original sources in the packet. Source packets withhold
uncited scene prose from document/text-dominant images. Citation validation alone
does not establish semantic entailment. Comparison selection cannot rewrite the
evidence; readers publish its text verbatim. New exports remove stale authored
comparison readings, while existing immutable publications remain readable.

Display-name edits do not change semantic input revisions. Identity grouping,
owner labels, and exclusions do; affected findings remain hidden until refreshed.
Confirmed source-copy links group support without deleting observations or
claiming independent corroboration.

`atlas-publication-policy-1` withholds visual rows containing known English
time-of-day phrases and adds warnings. Scene references are remapped or withheld
with their supporting rows. Attendance uses original presence evidence before
this filtering. Literal OCR/documentary fields and saved raw responses remain
unchanged. This filter does not apply to reconciliation prose and is not a general
semantic verifier. See [Evaluation](../docs/evaluation.md) for acceptance limits.
