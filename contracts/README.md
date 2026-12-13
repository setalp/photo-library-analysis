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

## Guess-first policy

The dossier prefers a plausible best guess over an empty answer. Where this
conflicts with stricter wording further down this file, this section wins.

- Observation, setting, scene and comparison prompts ask for the most likely
  reading. Album names, captions and Google people tags from Takeout reach the
  observation, preview, follow-up and relationship-scene prompts as
  `owner_context`; the capture date with its weekday and the nearest town reach
  the same prompts as `capture_context` (left out when dates or GPS readings
  conflict). The relationship scene also receives the photo's OCR text. The
  pair-scene prompt gets neither.
- The relationship and pair scenes see each requested face outlined in yellow
  and tagged with its alias (F1, F2, ... or L and R). The worker draws the marks
  (`image_marks`) before any crop, with line and label sizes set by the crop.
  Face boxes that are empty or start outside the photo are not asked about.
  The relationship scene is cropped around the
  requested people, with room for their upper bodies and at least half of each
  side of the photo, unless that is most of the photo anyway; face boxes in its
  context are given relative to the crop.
- Two people pictured together once is enough to nominate partner, parent (both
  directions), sibling, relative, friend and colleague and to ask the model for
  one preferred role. A `nondiscriminating` fit no longer blocks that choice.
  Rules alone still never promote a role; the reader shows model guesses as
  "Possible ...".
- Relationship packets carry `library_statistics`: whole-library co-appearance
  counts, years, shared albums and tags, the names typed during review, and the
  person's rank among people pictured with the owner. These are context, not
  citable evidence rows.
- First comparison attempts use the worker's thinking profile
  (`gemma4-thought-json-v4`, 300 thought tokens; a larger budget pushed comparisons past their deadline at about 9 tokens per second).
  A thought that reaches the budget is closed and the constrained answer
  follows from it (receipt `reasoning_forced_close`). Workers without V4 use
  V2, which fails an overrun thought; the request then repeats without it.
- The worker's grammar makes the model write JSON fields in schema order. The
  engine sends each object's `properties` in the order of its `required` list
  (`worker::schema_text`), so answers are written reasoning first: comparison
  `analysis_review`, `assessments`, `preferred_candidate`, then the summary;
  enrichment `span` and `quote` before roles and offsets; observation
  `uncertainties` last.
- The grammar allows unlimited whitespace between JSON tokens. After three
  whitespace-only tokens in a row the worker blocks whitespace for the rest of
  that answer (as MLXGuidedGeneration's `WhitespaceRunTracker` does), so a
  model stalled at an empty array cannot spend its whole output budget on
  blank lines.
- A document field keeps a subject named anywhere on the same source, and keeps
  a model-supplied label for an unlabelled value (`model_inferred_label`).
- Faces under 40 px or with aligned-crop Laplacian variance under 20 may join
  one clear face group on a 0.55 average match but never start or bridge groups.
  Both thresholds are untuned.
- Document-like images (identity markers in scouted text, or a document word in
  the file name, caption or album) are always analysed, outside the sample
  percentage (`document-always`).
- OCR lines are usable from confidence 0.5; time-of-day withholding is removed.
- A relationship the model did not settle gets a rule guess (`library-prior-v1`):
  a kinship word in the name the owner typed; otherwise colleague when at least
  two independent office scenes and no family scenes link the pair; otherwise
  partner / relative / friend from how often, how long and how exclusively the
  pair appear together. Partner is never guessed for someone the pair photos
  put a generation from the owner (median life-stage gap of two steps over at
  least two readings); a
  shared family name in the reviewed names suggests relative. Fewer than two
  separate days together (each undated photo counting as one) give no guess,
  unless the owner typed a kinship word.
- Typed pair scenes support only the roles they can bear (office scenes
  colleague; home routine, paired travel and celebrations partner, relative
  and friend), so each role carries its own evidence into the comparison.
- The pair-photo guess (`pair-scene-v1`) needs at least two usable answers and
  a role ahead of every other by votes; one answer or a tie leaves the library
  prior to guess. Someone older pictured mostly with the owner's partner or
  child is guessed a relative, not the owner's parent.
- Google Photos people tags suggest a name for a face group at review and put
  groups with the same tag first among merge suggestions. Single-face photos
  with one tag vote first, but one such photo alone must agree with the
  group's most common tag; otherwise a tag on at least two and at least half
  of the group's photos is suggested. Photos excluded at review do not vote.
  Tags are saved per inventory at import. A tag matching a group's typed or
  suggested name also counts as membership when ranking follow-up photos.
  Tags never name or merge a group by themselves.
- The documentary holder with the most documents (at least two and a clear
  lead, or any match with the owner's typed name) is proposed as the owner
  (`owner_guess_most_frequent_holder`); that holder's name and fields are then
  proposed for the owner.
- GPS routine proposes the owner's home and work. Local time is the camera's
  EXIF local time, else UTC shifted by longitude. Trip photos are set aside
  when the library has a settled base. Sites within 0.5 km are one place.
  Home is the place with the most days, evening/night/weekend days counting
  twice (at least three days, and not mostly weekday office hours). Work is
  another place in the same region with at least four days, three quarters of
  them weekday 09:00-18:00. A scene-based nomination of the same place
  replaces the GPS guess; a different place competes with it.
- A short stay in a recurring region is a trip only when another region was
  the base around it (most photographed days within 90 days, outside the
  stay); gaps in ordinary home photography stay home.
- An animal association leads as a pet only with household evidence: home
  scenes with it on at least two separate occasions, or sightings spanning at
  least 90 days on at least three separate occasions. Otherwise it reads "Recurring animal
  companion".
- Capture dates: the camera's EXIF record outranks Google's sidecar instant.
  A disagreement a timezone can explain (up to 14.5 hours) keeps the camera's
  date; only a larger one, or sidecars contradicting each other with no camera
  record, leaves the photo undated. A photo dated only by its sidecar takes the
  UTC offset most of the library's cameras report (at least three photos and a
  unique leader) when that is within 150 minutes of solar time at its GPS
  longitude (wide zones and summer time; wrapping across the dateline), else the longitude's
  half-hour zone, else UTC (`date_resolution`, `atlas-date-resolution-2`).
- Numbered Takeout duplicates (`IMG_1.jpg(1).json`, truncated
  `.supplemental-met(1).json`) attach to the numbered copy `IMG_1(1).jpg`, never
  to the original their title names.
- Numeric printed dates (05/08/1990, 25-12-2001, 1.2.2020) read day first, as
  Indian documents print them, unless only month first is a valid date. A
  labelled literal such as "जन्म तिथि/DOB: 05/08/1990" uses its one date. A
  literal with two dates (a period, issue and expiry) and years outside
  1900-2060 (Bikram Sambat, Hijri) stay unread.
- Evaluation applies the published guess passes and pet wording before
  scoring, and counts only supporting evidence as a finding's citations.
- A final text-only call (`profile-narrative-v1`) writes two to four paragraphs
  from the finding lines. It is uncited prose stored in the snapshot's optional
  `narrative` field, reused while the lines are unchanged, and never blocks
  publication.

The prompt files were edited in place under their existing contract versions.
Start fresh runs after this change; resumed runs would mix old and new readings.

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
