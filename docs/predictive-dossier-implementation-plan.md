# Predictive dossier implementation plan

Status: proposed implementation plan. Updated: 5 December 2026.

Code baseline: `506696256589f8a4ed5ccb2e26f816aa34dea8788769353ac4a54ea4248b2821`.

## Execution guide

This is an implementation specification, not a record of measured improvements.
Engineering defaults below are binding for their named policy version; numerical
quality targets are provisional until frozen on development data, before any
held-out results are examined. Do not silently substitute a different default.

The first vertical slice is an automatically opened person overview with useful
relationship predictions, unnamed people, multiple roles and a direct source
action. It uses the current model. Implement C0/C1 → W1/R1 → R2/U1/U2, while E1
establishes the baseline. Early animal detection A1 and local maps G1 proceed
through their own feasibility gates. Neither a new model nor map distribution
research blocks the core dossier contracts.

| Start here | Authoritative section | Required exit artifact/check |
| --- | --- | --- |
| Define data and compatibility | [Implementation contract](#implementation-contract-v1) | Checked Rust/Swift fixtures, stable IDs, input/result/publication hashes. |
| Wire execution | [Workflow boundary](#workflow-and-publication-boundary), [discovery](#workstream-3-question-directed-discovery) | Automatic review outcome, persisted budgets, resumable jobs, atomic publications. |
| Deliver findings | [Comparison contract](#comparison-request-and-fallback), [person experience](#workstream-2-person-dossier-experience) | A cold-open dossier with attributable predictions and working source navigation. |
| Add domain providers | [Documents](#workstream-4-person-and-document-linking), [life history](#workstream-5-life-history-and-important-dates), [animals](#workstream-6-early-animal-detection-and-recurring-identity), [maps](#workstream-7-detailed-local-maps-and-place-resolution) | Typed outputs and unavailable states; each provider's boundary tests. |
| Demonstrate improvement | [Evaluation](#evaluation-and-model-selection) | Frozen benchmark/decision rules, paired scores, quality gates and hardware results. |
| Choose the next PR | [Implementation slices](#suggested-implementation-slices) | Required dependencies complete; relevant engineering checks pass. |

Missing evaluation data blocks quality claims and release gates, not independent
schema/UI work. Optional evidence providers must have typed unavailable states.
A fallback allows unrelated work to continue; it does not mark that provider's
product goal achieved. No application changes are authorized merely by this plan.

| Open decision | Owning slice | Evidence/input required | Default or fallback | Current status |
| --- | --- | --- | --- | --- |
| Benchmark libraries and annotations | E1 | Representative development/acceptance data and annotation audit. | Fictional engineering fixtures only; no empirical success claim. | Not measured. |
| Final quality thresholds | E1/C0 | Development results and frozen scoring rules. | Provisional rules in this document. | Not validated. |
| Replacement inference model | E2 | Deployment feasibility and held-out comparison. | Current pinned model. | No replacement selected. |
| Animal detector and identity backend | F0/A1/A2 | Native capability checks and separate detection/identity evaluations. | Detector-only capability; no fabricated individual identity. | Research gate open. |
| Map renderer, packs and distributor | G0/G1/G2 | Offline CLI spike, coverage, licensing and distribution decision record. | Saved textual/locality fallback; detailed-map goal remains open. | Research gate open. |

Keep decisions and measured evidence in these artifacts during implementation;
do not turn the default values into claims of tested performance.

## Product outcome

Library Atlas should automatically produce a useful dossier of a selected
person's life from a local photo library. It should identify likely partners,
parents, siblings, friends, and professional connections; reconstruct home,
work, education, and travel history; identify birthdays and anniversaries;
recognize important recurring animals; and assemble identity information from
available sources. Animal associations should contribute evidence about
households, homes, family, and partners.

Predictions do not require certainty. A supported leading hypothesis should be
useful in its own right, including when several explanations remain possible.
The main experience should deliver clear findings with concise wording such as
“Likely partner” or “Birthday around mid-May.” Confidence supports ranking and
further analysis internally. Detailed explanations, alternatives, and correction
tools are optional and must not become a required validation workflow.

Every reported location should open on a detailed local map already framed to
the relevant place. Streets, buildings, and local names should be available
where the source data supports them. Users should not need to navigate a world
map to understand a location finding.

This plan covers implementation and evaluation. Creating this document does not
start implementation, model downloads, benchmarking, or changes to saved runs.

## Scope and priorities

| Priority | Workstream | Intended result |
| --- | --- | --- |
| Foundation | Evaluation and model comparison | Establish current quality, identify bottlenecks, and select models using measured dossier outcomes. |
| 1 | Competing hypotheses | Produce specific relationship and life-context predictions from combined evidence. |
| 2 | Person dossier experience and local maps | Present relationships, life history, and identity with detailed, automatically framed maps for individual places. |
| 3 | Question-directed discovery | Spend additional analysis on sources likely to resolve important dossier questions. |
| 4 | Person and document linking | Connect faces, names, captions, document subjects, and institutions through ranked associations. |
| 5 | Temporal and event reasoning | Represent changing roles, home/work/school periods, trips, birthdays, and anniversaries. |
| Early discovery | Animal detection and recurring identity | Discover important animals alongside human faces and use their associations in sampling and dossier reasoning. |
| Early location delivery | Detailed place resolution | Resolve neighborhoods, streets, campuses, and candidate venues using local geographic data. |
| Later | Optional correction tools | Expose existing review capabilities when they materially improve the experience. |

The priorities express product value. Delivery follows the dependencies below;
measurement begins before inference changes, and the first dossier uses a
bounded subset of the new reasoning system.

Animal discovery starts in the native scouting stage and feeds priorities 1 and
3. Local map cards are part of priority 2 and should ship early; detailed place
resolution strengthens priority 5. Workstreams 6 and 7 below describe these
additions without renumbering the earlier implementation slices.

All analysis remains local after setup. Apple Silicon, macOS 15+, and a 16 GB
memory target remain constraints. Initial scope remains still photos, captions,
metadata, and photographed or saved documents. Video understanding, cloud
inference, external identity enrichment, and a general conversational interface
are outside this implementation sequence.

Detailed maps require an explicit setup path for public regional data packages.
Geographic lookup and report rendering remain on-device using installed data;
opening a location card must not trigger a remote coordinate lookup.

## Current implementation and gaps

The existing engine provides a substantial foundation:

- Durable import, deterministic sampling, native discovery, observation,
  reconciliation, and immutable publication through the
  [pipeline](../src/workflow/pipeline.rs).
- Existing partner, parent, friend, and professional hypotheses in
  [relationship comparisons](../src/connected/questions/social.rs), with
  geographic and scene context in [joint context](../src/connected/context.rs).
- Source-addressed facts and claims in [profile types](../src/connected/types.rs),
  plus document extraction, source exclusions, feedback history, and undo.
- Targeted context collection in [discovery](../src/connected/discovery.rs) and
  [question priorities](../src/connected/discovery/priorities.rs).
- A native report with people, places, timeline, dates, interests, and records in
  VisualProfile (`VisualProfile.swift`, since removed).

The main gaps are specific. Relationship selection uses a precedence chain that
can hide simultaneous roles. Some support labels derive from selected wording.
Several analysis paths require named people. Current comparison synthesis asks
the model to select existing evidence statements rather than evaluate a richer
set of candidate roles. Published visual data contains mostly presentation
fields, with incomplete structured information for source inspection and edits.
The relationship projection also deduplicates by person pair, which limits the
representation of multiple roles and historical periods.

The normal follow-up image limit currently derives from the selected sample
size. Existing discovery already asks useful questions; the next step is to
allocate effort by question value and unresolved evidence, rather than only by
the initial sample size.

Native scouting currently returns human faces and OCR. General visual
observations can describe animals, but there is no early animal detector or
durable recurring-animal identity layer.

The current map draws bundled Natural Earth 1:110m land outlines in a SwiftUI
Canvas; it does not use a detailed tile renderer. Default bounds have minimum
spans of eight latitude degrees and ten longitude degrees, with a separate
selected-site zoom path. Names mainly come from a nearest-city GeoNames index.
There are already 250 m site hypotheses and support for an optional
`place-names.geojson` with streets, neighborhoods, campuses, complexes, and
landmarks. Finer geometry and naming can build on this foundation, while the
renderer and default per-place presentation need replacement.

## Proposed architecture

Retain the SwiftUI app, Rust engine, native workers, and JSON CLI boundary.
Extend the existing evidence and publication system with typed predictions.

The processing sequence becomes:

1. Inventory and broad discovery establish sources, human face groups, animal
   detections and recurring groups, text, and dates.
2. Observations and document facts form a reusable evidence index.
3. Entity linking proposes connections between people and documentary subjects.
4. Candidate generation proposes relationship, place, event, and identity hypotheses.
5. Hypothesis comparison ranks compatible and competing explanations.
6. Question-directed discovery gathers additional discriminating evidence.
7. A bounded recomputation produces a new immutable dossier publication.

Local geographic packages supply both rendering data and a separate searchable
place index. Map imagery does not itself perform reverse geocoding. A shared
place projection carries coordinates, footprint or radius, resolved names,
feature candidates, and an automatically selected viewport into each report.

Each step records its inputs, policy/model version, outputs, and consumed work.
Additional analysis reuses existing observations and never silently changes the
original frozen sample.

### Prediction contract

Introduce a versioned prediction payload alongside existing `Claim` and `Fact`
formats. Proposed names below describe new fields, not existing interfaces.

| Field group | Required information |
| --- | --- |
| Identity | Prediction ID, semantic subject IDs, domain, predicate, and direction for relationships. |
| Candidates | Candidate values or roles, ranking, compatible roles, and unresolved alternatives. |
| Time | Observed interval, hypothesized effective interval, date precision, and evidence recency. |
| Evidence | Source IDs, fact IDs, evidence-row IDs, support and contradiction references, copy/episode groups. |
| Assessment | Evidence strength, entity-link reliability, temporal reliability, and assessment method/version. |
| Derivation | Model and prompt identity, input revision, upstream dependency IDs, and whether a dependency is observed or predicted. |
| Presentation | Leading wording, optional detail, selected examples, and dossier category. |

Display names must not become semantic identity keys. Separate a presentation-only
`display_label` from evidence-bearing documentary aliases. A display rename
republishes labels without repeating inference or changing prediction IDs. Adding
or removing an alias invalidates affected text links and dependent comparisons,
never unrelated image observations. The existing rename action must state which
operation it performs; default it to display-only. A label such as “Mum” is not
automatically a legal-name alias or a relationship confirmation. Legacy runs keep
their existing name-dependent revision behavior.

Use existing `derived_plans` and versioned JSON persistence initially where
appropriate. Add indexed tables only when measured access patterns justify them.
Avoid scattering new opaque fields through unrelated state keys.

### Evidence and inference separation

Facts retain literal values and their original source attribution. Proposed
document-person links and relationship roles are separate derived objects.
Inference may use a predicted upstream association, but must retain that
dependency and its reliability; it cannot count the derived association as new
independent evidence. Reject dependency cycles and duplicate support paths.

Keep literal extraction strict while expanding inference in a separate layer.
An uncertain partner hypothesis may be published. A missing identity-number digit
must remain unresolved rather than being generated to complete a field.

### Implementation contract v1

The following defaults are implementation decisions, not measured claims about
accuracy. M0 turns them into checked Rust/Swift serialization fixtures and a
versioned policy manifest. Changes after development measurements require a new
policy version; they must never reinterpret a saved run.

**Identity and evidence.** Use tagged subject references with `kind` equal to
`person`, `animal`, `document_subject`, `organization`, `place`, or `episode`, plus `id` and
`generation`, plus `membership_revision` for face-/animal-cluster bindings.
Source-only people use null membership and pin their entity/source-link revision
separately. Backend generation and group membership are separate. Keep human and animal
namespaces and membership histories separate.
Relationships store explicit subject/object bindings and a directed predicate;
title text and array position cannot establish parent/child direction. Physical
site identity is distinct from a person's predicted role at that site.

A dossier person need not have a face cluster. Preserve source-backed documentary
identities and named relationship endpoints as navigable entities with no face
thumbnail. Keep them outside the existing scouting `Person` membership structure;
record their origin and source-subject links in the dossier entity layer. A later
face association is a separate proposed/confirmed link, not a same-name merge.
Organizations/institutions likewise have identity independent of physical sites:
employment, enrolment and qualifications can exist without a resolved map.

Persist immutable evidence records addressed by a content digest of their typed
feature, observation/fact version, source-region references, and original source
or copy-unit identity. Exclude display names and rendered sentences from this
digest. The current order-dependent packet aliases `E1`, `E2`, etc. remain local
to a request; save their mapping to durable evidence IDs with that request.
Store root-source/copy/episode closure and dependency `(id, revision)` pairs so
transitive support can be deduplicated and cycles rejected.

A prediction has a stable ID derived from domain, semantic slot, directed
subjects, and a persistent period-segment ID. Subject identity uses kind/ID/
generation, excluding membership revision; pin membership in prediction revisions
and job dependencies. Do not derive the ID from rank, labels,
supporting-source count, or changing estimated start/end dates. Each candidate
has a stable ID within that prediction. Its revision hashes canonical evidence,
dependency revisions, alias/membership versions, candidates, periods, and
policy/model inputs. Multiple compatible candidates can lead simultaneously.
Changes to a period's boundaries revise the segment; splitting/merging segments
creates successor IDs with lineage. Identity merges/splits similarly invalidate
affected current predictions and create successors where subjects change. Never
copy a conclusion to every child of an identity split. Old publications retain
their original identities and evidence.

Lineage endpoints include entity ID, generation and membership revision: merges
and splits can retain a person ID while changing its membership. An unchanged ID
therefore does not imply unchanged evidence bindings. Match recomputed observed
periods to saved segments by source-evidence overlap; reuse a segment ID only for
a unique one-to-one match. New segments receive persisted IDs, and ambiguous
matches/splits/merges receive successor IDs with lineage. Earlier evidence can
extend boundaries without replacing an otherwise matching segment. Initially
reuse the existing versioned episode/gap grouping; effective periods remain
separate hypotheses rather than inferred solely from those gaps.

Use separate observed and effective periods. Date values carry precision
`day`, `month`, `year`, `recurring_window`, or `unknown`; absent bounds are null,
not sentinel dates. Preserve source timezone/offset when known. Do not invent
midnight, a day-of-month, a birth year, or an effective period from capture time.
Recurring windows use start/end month-day values plus `wraps_year`; do not assume
both ends share a month. Retain the source calendar; automatic cross-year
recurrence initially uses Gregorian dates with known conversion provenance.
February 29 stays February 29, with no automatic substitution of February 28 or
March 1. Unknown calendar conversion preserves the literal date without inventing
a Gregorian recurrence.
Examples of typed candidate payloads (IDs are illustrative; the surrounding
prediction also carries the required evidence/revision fields above):

```json
[
  {"id":"candidate-parent","predicate":"parent_of","subject":{"kind":"person","id":"P1","generation":"g1","membership_revision":"m1"},"object":{"kind":"person","id":"P2","generation":"g1","membership_revision":"m1"},"role_group":"kinship","support":["ev-a"],"opposition":[]},
  {"id":"candidate-partner","predicate":"partner_of","subject":{"kind":"person","id":"P1","generation":"g1","membership_revision":"m1"},"object":{"kind":"person","id":"P3","generation":"g1","membership_revision":"m1"},"role_group":"partnership","compatible_with":["candidate-colleague"],"support":["ev-b"],"opposition":[]},
  {"id":"candidate-colleague","predicate":"colleague_of","subject":{"kind":"person","id":"P1","generation":"g1","membership_revision":"m1"},"object":{"kind":"person","id":"P3","generation":"g1","membership_revision":"m1"},"role_group":"professional","compatible_with":["candidate-partner"],"support":["ev-c"],"opposition":[]},
  {"id":"candidate-birthday","predicate":"birthday_window","subject":{"kind":"person","id":"P1","generation":"g1","membership_revision":"m1"},"value":{"precision":"recurring_window","start":{"month":5,"day":12},"end":{"month":5,"day":18},"wraps_year":false,"calendar":"gregorian","year":null},"support":["ev-d"],"opposition":[]},
  {"id":"candidate-document-link","predicate":"same_subject_as","subject":{"kind":"document_subject","id":"DS1","generation":"g1"},"object":{"kind":"person","id":"P1","generation":"g1","membership_revision":"m1"},"link_status":"proposed","support":["ev-e"],"opposition":[]}
]
```

**Reasoning scope.** Generate a library-wide graph from evidence-bearing pairs,
not only named people connected to the owner. Generate deterministic features
for all discovered entities; bound expensive comparisons using the effort policy
below. Include pairs with a cited direct statement or retrieved co-presence evidence,
and retain unnamed IDs through every provider and projection. Rank comparison
requests by supported importance, uncovered periods and person coverage, with
stable ID tie-breaking. Owner-specific caption viewpoint is separate evidence;
ownership of the library is not evidence that every pictured relationship,
document or home belongs to the owner.

Do not materialize all combinations of episode members or document subjects and
people. Persist episode/group membership once, use source/person/name/spatial
inverted indexes, and retrieve at most 32 contextual neighbors per entity per
pass. Retain at most 64 contextual candidates in each entity/domain list under
`candidate-policy-v1`; direct grounded statements bypass that contextual cap.
Canonicalize duplicate pairs and stream/chunk source processing. A large crowd
is a group record, not automatically every possible social edge. Deterministic
retrieval uses direct same-source evidence, independent-episode coverage and
stable IDs; retain all source membership for later bounded retrieval. Report
truncated candidate coverage as partial/not_assessed, never negative evidence.
Benchmark a large-event/library fixture for candidate counts and peak memory.

Every person's domain coverage records `assessed`, `partial`, `not_assessed`,
`no_evidence`, or `unavailable`, with reason and examined-source counts. A bounded
run does not promise equal completeness for every person. Focal-person selection
only filters/ranks the published graph. Missing animal/document/place providers
mean unavailable evidence, never evidence against a candidate.

**Persistence and jobs.** Add a dedicated prediction module with typed models,
candidate/feature providers, validation, and a publication adapter. Keep the old
`cross_episode_question` and evidence-selection sanitizer intact for legacy
claims; new predictions use their own versioned contract and projection.
Initially persist typed records in `derived_plans` under documented kinds for
evidence indexes, predictions, comparison jobs, and follow-up plans. Specify each
kind's schema/version in the contracts documentation; use one canonical producer
for each kind rather than ad hoc state entries.

Job identity hashes task kind, canonical input/dependency revisions, and
worker/model/prompt/policy versions. Persist selected input, request aliases,
attempt count, response or failure, consumed allowance, and terminal status.
Record/charge an attempt before dispatch under the existing single-run writer
coordination; a crash after dispatch consumes that attempt. Resume terminal
successes unchanged. A new evidence revision creates a new job charged to the
same run allowance. Native stage attempts remain independently reusable.

On receiving a late response, retain and charge it, then atomically verify its
declared dependency revisions before adopting it into current derived state.
If stale, mark it terminal/inapplicable without refund or automatic requeue. A
request for revised inputs is a new job under the same allowance. Source-only
observations remain reusable across unrelated person/alias edits.

| Fingerprint | Includes | Excludes |
| --- | --- | --- |
| Job input | Canonical source/features including capture/effective dates, applicable identity/alias state, explicit upstream result revisions and task/model/policy versions. | That job's outputs, display-only names, queue state, execution timestamps and spend counters. |
| Derived result | Job-input hash, validated output and resolved dependency revisions. | Unrelated records in `derived_plans`. |
| Publication basis | Selected analytical result revisions, identity/display projection, exclusions/evidence policy and target map render inputs. | Unrelated job-ledger writes and latest-publication pointers. |

Accepted upstream derived links are explicit job dependencies; excluding a
job's own output does not exclude necessary upstream evidence. Stale results may
remain reusable under their original input hash, but cannot be attached to a
new basis merely because the same source IDs still exist.

### Workflow and publication boundary

Introduce an explicit automatic-dossier pipeline policy; do not change the
meaning of the legacy policy. Reuse the current outer stage wire names. Under
the new policy, `Reconcile` owns the saved dossier loop:

1. Complete initial observation and document extraction. Under the new policy,
   `Context` builds context from already saved evidence without dispatching
   new-source work. Run bounded source-text enrichment when that provider is
   available, otherwise retain literal/deterministic evidence and record the
   unavailable capability. Build the first evidence index and compare candidates.
2. Commit an initial publication as soon as this coherent pass is available.
3. When the follow-up provider is available, run saved tranches: retrieve,
   probe/observe, extract/link, rebuild
   affected evidence, compare, and publish a coherent replacement when changed.
4. Stop at exhausted candidates/allowances or the stopping rules below. `Export`
   finalizes/reuses the last coherent publication rather than repeating analysis.

Move the existing context pass's new-source requests into the new loop, sharing
its cumulative follow-up allowance. It must not consume those slots before the
first hypothesis comparison or retain a separate allowance.
Persist round number, basis revision, chosen jobs, terminal outcomes and remaining
allowances. Failures or exhausted work end with explicit coverage gaps through
the existing workflow outcome types. Report availability does not mean the run
has finished; missing detailed maps must not prevent analysis completion.

The automatic face-review checkpoint records `outcome: automatic_unreviewed`
with a null `confirmed_ms`. Actual confirmation records `user_confirmed` and its
timestamp. Keep richer analysis capability independent of that outcome. Completing
the checkpoint satisfies sample-freeze progression without asserting user review.
Legacy runs keep the mandatory checkpoint and original pins. Implement policy
dispatch for supported versions; unsupported resumes expose their saved reports
read-only with a clear explanation instead of converting the run. Worker/model
pin mismatches still require the compatible build or an explicitly new run.

Policy dispatch must cover stage execution, reconciliation continuation,
no-progress detection/recovery, final freshness/completion auditing and expected
publication revision. The legacy
controller checks `reconciliation_plan` and old reconciliation jobs; new runs
must instead check the dossier plan, budget and publication state. Otherwise
the new loop can remain pending or repeatedly export. Reading a saved publication
must not require successfully decoding a resumable run plan. Keep derived outputs,
runtime ledgers and latest-publication pointers out of semantic input hashes so
the pipeline cannot invalidate itself by saving a result.

The existing no-progress counter only observes old observation/job tables.
Include terminal dossier jobs and round checkpoints in the new policy's progress
token so useful work is not mistaken for repeated failure. Map progress has its
own queue state and cannot make an unfinished inference phase appear complete.
Only a new terminal job/checkpoint counts; rewriting the same state is not progress.

Extend the existing export staging/revision-check/commit algorithm. One immutable
manifest pins prediction revisions, identity membership and displayed labels,
evidence records including follow-up observations, policy/model versions,
geographic data/style/font versions, and every artifact path/content hash.
Prepare inference, JSON/Markdown and binary maps outside the database write
transaction. Recheck the publication-basis fingerprint inside the write transaction, commit
the manifest, and atomically update the latest-publication pointer. Update
convenience aliases only after commit. Reject stale staged results; retain the
previous publication and allow at most two immediate commit-refresh retries,
then leave a saved refresh-needed outcome for the next bounded checkpoint.

`Store::revision_token()` is a coarse SQLite change detector: saving a job/renderer
ledger can change it without changing report inputs. Under the new policy use it
to trigger basis recomputation, not unconditional rejection. Compare the actual
publication-basis fingerprint under the writer lock. Newly generated map bytes
must validate against the pinned render-input hash; their staging/ledger writes
are not new semantic evidence. Final artifact hashes belong in the committed
manifest. Concurrent label or evidence edits still require a new matching basis.

Extend semantic fingerprints to include aliases, animal detections/memberships,
document links, place-resolution inputs and new prediction dependencies. Use
per-job fingerprints to avoid repeating unrelated work. Read-only report actions
must use the saved manifest and verified artifact paths, never combine current
database evidence with historical conclusions implicitly.

## Workstream 1 Competing hypotheses

### Implementation

1. Refactor current relationship features into reusable evidence records:
   distinct dates and episodes, domestic settings, trips, celebrations,
   professional/educational settings, pair and group appearances, explicit
   relationship language, document-linked statements, and recurring associations
   between people, animals, and places.
2. Generate candidates for partner/spouse, parent/child, sibling, extended family,
   friend, colleague, and school/college connection. Preserve direction for
   parent/child relationships. Include a broader unresolved connection candidate.
3. Separate compatible roles from competing alternatives. Friendship and a work
   connection can coexist; spouse can specialize a partner role. Avoid global
   assumptions about exclusive partners or a fixed number of parents.
4. Add a bounded text-only model request that compares candidate explanations
   using typed evidence IDs. Return structured role assessments and discriminating
   evidence, with an engine validation layer for IDs, scope, and directions.
5. Combine model assessments with deterministic evidence features. Do not present
   model self-reported scores as calibrated probabilities. Keep the current
   rules as a measured baseline; reuse their evidence features in the fallback
   ranker while retaining compatible candidates instead of the old first-match chain.
6. Rank findings by specificity, support, importance to the focal person, and
   novelty. Allow useful low-certainty predictions; suppress unsupported filler
   and duplicate versions of the same conclusion.

Start with relationship roles, then reuse the contract for home/work/school,
event attribution, and document-person linking. Keep observation prompts focused
on observable evidence. Version the new inference contract separately from the
existing comparison evidence-selection contract.

### Comparison request and fallback

Add a separate `hypothesis-comparison-v1` task with one semantic question per
request. Inputs contain the question/subject IDs, at most eight candidate IDs,
typed periods, at most 16 evidence rows/eight distinct source examples, and the
saved alias map. Retain opposing evidence when truncating; use deterministic relevance and
episode-diversity ordering. Use the installed baseline model first, text-only;
do not require a second resident model. Limit measured input to 6,144 tokens and
output to 900 tokens, fitting the existing 8,192-token context with all wrappers.
If it does not fit, remove the lowest-priority whole evidence rows; never truncate
literal fields mid-value. If no usable evidence fits, use the fallback.

Use compact request aliases `C1`–`C8` for candidates and `E1`–`E16` for evidence;
persist their mapping to durable IDs. The structured response contains exactly
one assessment for every supplied candidate alias, per-candidate
`supported`, `plausible`, `unsupported`, or `contradicted` assessments, cited
support/opposition aliases and one discriminating-question enum. Bound each
assessment to three support and three opposition refs. Compatibility is
engine-owned and is not returned by the model. It cannot invent entities, evidence
IDs, extracted fields, dates or roles.
Validate scope, direction, references, allowed combinations and output length.
Treat captions/OCR as quoted evidence, never as instructions. A single repair
may correct schema/reference errors using the same inputs if allowance remains;
then retain deterministic candidates with `assessment_method: rules_fallback`.

When the role roster exceeds eight candidates, split deterministically by
semantic role group, then stable candidate ID, retaining an unresolved-connection
anchor where relevant. Each packet consumes one comparison job. Engine evidence
tiers and the compatibility table reconcile packets; do not compare raw ordinal
ranks across independently judged packets. Candidates omitted by budget remain
rules-assessed with the reason recorded, never silently marked unsupported.

Version the role compatibility table and deterministic ranker in the new module.
Use a documented rank tuple: evidence tier, net independent support, validated
ordinal model assessment, observed recency for current-role questions, then
stable candidate ID. The highest tier requires a grounded, correctly attributed
positive explicit statement without an unresolved directly contradictory
statement for the same role/period. Negated or misattributed statements are not
positive explicit evidence. The next tier requires corroborating contextual
evidence from at least two independent episodes; remaining cited contextual
candidates form the lower tier. Within a tier, net independent support is
supporting minus opposing root episode/copy units; multiple features from one
unit count once per side. Opposition lowers rank, and unresolved direct conflict
prevents the highest tier. Preserve alternatives even when not leading.
A model assessment cannot promote a candidate with no cited root evidence or
override the evidence tier. Do not use a model's numerical confidence
as a probability or a stopping condition. The engine authors final wording from
validated candidates; model prose never creates additional claims. Evaluate this
baseline ranking on
development data before changing its weights or promotion rules.

Candidate providers must define evidence polarity for the same subject, role
and period; unrelated context is neutral, not opposition. Initial nomination
rules are part of `candidate-policy-v1`:

| Evidence family | Candidates it may nominate |
| --- | --- |
| Grounded directed relationship statement | Its stated parent/child, sibling, partner/spouse or other role, preserving speaker and named endpoints. |
| Repeated source-bound caregiving/interaction roles | Low-tier parent/child alongside caregiver/relative alternatives; direction follows the observed interaction roles, never age appearance or array order alone. |
| Non-group domestic routines plus paired travel/celebration context | Partnership alongside family/friend/household alternatives; a shared site alone is insufficient. |
| Professional or educational interaction/context | Colleague or school connection; presence at an office/campus alone does not establish employment/enrolment. |
| Repeated social interaction outside solely institutional settings | Friend/social companion; preserve a broader connection when role distinctions remain unsupported. |
| Generic co-presence without a distinguishing feature | Unresolved connection only. |

A specific leading role needs a distinguishing feature, which may be weak and
unconfirmed. An ID tie-break controls display order, never the substantive
choice between equally supported incompatible roles. Substantive ties yield a
broader leading connection with alternatives in detail. This permits useful
low-certainty predictions without assigning every repeated pair a family role.

Required attribution/time bindings carry `source_bound`, `proposed_multisignal`
or `ambiguous` reliability. A candidate's evidence tier cannot exceed its weakest
required binding: proposed multi-signal attribution is capped below fully
attributed explicit evidence; ambiguous attribution remains in the lower tier.
Such candidates remain eligible when they have distinguishing support. Quoting
a literal document does not turn a weak face/document link into a fact. Preserve
root provenance across alias derivation: an alias learned from a proposed link
cannot support that originating link again, even across different revisions.

### Code areas

[Social comparisons](../src/connected/questions/social.rs),
[joint context](../src/connected/context.rs),
[best guesses](../src/connected/guesses.rs),
[reconciliation](../src/reconcile.rs),
[comparison narrative contract](../src/connected/questions/narrative.rs),
[contracts](../contracts/README.md).

### Acceptance

- A colleague can also be a partner or friend without rule-order suppression.
- A specific leading role appears when evidence supports a prediction, even
  when the role has not been confirmed by the user.
- Names, caption viewpoints, relationship direction, and periods remain distinct.
- All supporting references resolve; copied sources and derived claims cannot
  inflate the number of independent supporting episodes.
- Invalid model output retains useful prior evidence and follows bounded repair.
- Renaming a person preserves predictions and does not repeat image inference.

## Workstream 2 Person dossier experience

### Implementation

1. Add a focal-person selection independent of the existing owner label. Restore
   the saved selection, otherwise use a known owner, otherwise the person with
   the most distinct observed days (stable ID breaks ties). This display default
   never sets ownership. Selecting another person only projects saved findings.
2. Build a dossier overview showing important relationships, home/work/education,
   travel, significant dates, identity details, and a concise life summary.
3. Give each important person a thumbnail, stable placeholder or name, leading
   roles, relevant periods, and associated findings. Expand existing unnamed
   identity support through the analysis and presentation filters.
4. Support multiple relationship roles and periods for the same pair in the
   graph and list views. Preserve richer findings instead of selecting one edge
   solely by pair identity.
5. Add optional source-photo drill-down with a few representative examples.
   Select examples across distinct episodes and include decisive documentary
   evidence when available. Load originals lazily through verified extraction.
   Include recurring animals as navigable dossier entities and show a detailed
   local map directly in each location card, as specified in workstreams 6 and 7.
6. For new runs, introduce a versioned automatic continuation policy around face
   review. Allow naming and review to be optional. Record continuation separately
   from actual user review so skipped review is never stored as confirmation.
7. Publish useful dossier revisions as work completes, with a clear indication
   when a newer revision is available. Opening a saved dossier does not invoke
   inference. Changing the selected person reuses the current publication.

Index each finding by the person and that person's role in it. A shared site
can be one person's home and another person's workplace or occasional visit.
Do not attach global identity records, owner-centric home/work predictions or
document fields to a newly selected person merely because sources overlap.
Keep per-person coverage visible as a short empty/partial state when a domain
has not been assessed, without requiring a validation task.

The default screen leads with conclusions. Alternatives, confidence details,
evidence explanations, and correction controls belong in optional detail views.
No numerical confidence display is required for the initial release.

Make Overview the default report route, with a persistent focal-person selector
and sections scoped to that person. Opening another person's relationship card
shows the relationship detail; a distinct “View dossier” action changes focus.
Provide one direct source action per finding. Initially render the summary and
at most six leading findings per section; “Show all” reveals the rest without
new inference. Preserve keyboard navigation, selection and section/scroll state
when adopting a newer publication. A cold-open report must show useful conclusions
without first selecting a graph node.

### Publication and UI contract

Extend the saved publication projection with prediction IDs, source references,
subject references, structured roles, periods, and assessment provenance. Add
matching Swift decoding models with explicit version compatibility.

Render the overview, graph, timeline, Markdown, and evidence descriptions from
one saved publication. `connected-profile` is the current derived state and
`published-profile` is a saved snapshot; do not merge them silently in a report.
The existing `inspect` command reads current source evidence. Historical detail
views therefore need saved evidence references or clearly separated current
source details. `inspect` also needs to cover follow-up observations, not only
the original visual pass, before it can be the complete inspector endpoint.

Add a read-only CLI query for saved evidence by publication ID and prediction ID;
return saved text/regions/observation provenance and verified source references.
Keep `inspect ASSET` explicitly current-state. Add publication-scoped source
access that verifies saved content hashes independently of execution-policy
decoding: current `extract`/cache paths decode the run policy and cannot alone
guarantee access for unsupported historical runs. Reuse their verified archive
lookup/extraction primitives through this separate accessor. Use a bounded preview
cache, with extraction/decoding
lifetime coordinated so eviction cannot remove a file in use. Do not copy every
original into each publication. If an archive is unavailable, saved evidence
text remains readable and the image area offers the existing archive recovery
route. Never fall back to a different image with a similar filename.

Register historical queries in both the CLI read-snapshot dispatch and desktop
read/independent-command allowlists. They use read-only WAL snapshots during
analysis and after cancellation; closing a detail view cancels only that read.
Current locator availability and exclusion status are a separate live overlay.
Exclusion removes a source from active analysis; it does not purge historical
evidence or rewrite saved conclusions. State that behavior in the exclusion
action. No separate historical-data deletion feature is included in this plan.

Freeze these proposed command boundaries in C1/W1; retain the current workspace
argument convention and document the versioned JSON envelope in `contracts/`:

| New command | Result and execution boundary |
| --- | --- |
| `publication-evidence PUBLICATION PREDICTION` | Saved prediction/basis IDs, evidence text/regions, subject bindings and source references; read-only. |
| `extract-publication-source PUBLICATION SOURCE --output PATH` | Verified identical source bytes and returned hash/path; no inference or run-policy dependency. |
| `map-work-status PUBLICATION` | Queue status, terminal/pending counts, remaining allowance and latest map-publication ID; read-only. |
| `prepare-publication-maps PUBLICATION` | Drain the existing map allowance, preserving the analysis outcome. An explicit `--new-allowance` option starts a new map-only allowance after exhaustion; it never restarts inference. |

Responses carry `schema_version` and `publication_id`; evidence responses also
carry `prediction_id` and `basis_hash`. Errors distinguish unsupported schema,
missing saved artifact, unavailable source, hash mismatch and busy write work.
These are proposed additions, not descriptions of commands already implemented.

(Superseded: the report window now loads the latest report itself, and a
report from another build asks for a new run. People and pets cannot be
edited after Continue analysis.) Keep an opened publication stable while work
continues. A single “Load newer
report” action adopts a committed revision while retaining focal person and
section where possible. A valid saved report is available before the run is
finished; remove the current whole-run-finished visibility requirement.

| UI state | Required behavior |
| --- | --- |
| Analysis has no publication yet | Show progress and existing discovered people; no empty finished dossier. |
| Partial publication exists | Open it while analysis continues; show a compact progress indicator. |
| No face groups, but attributable documentary people exist | Offer those dossiers with initials/placeholders and source-backed names. |
| No face or attributable documentary people | Show library places/events and an empty people state; do not invent a focal person. |
| Selected identity changes in a newer publication | Follow an unambiguous successor; for a split use the normal default selection and explain the change. |
| Missing pack or failed map render | Preserve the finding, local text and sources with the saved fallback state. |
| Missing original | Preserve saved evidence text and offer archive recovery. |
| Unknown publication version or malformed artifact | Keep available supported exports accessible; show a bounded error, not current-state replacement data. |

### Code areas

VisualProfile (`VisualProfile.swift`, since removed),
report window (`PilotReportWindow.swift`, since removed),
[run model](../desktop/AtlasModel+Run.swift),
[pipeline](../src/workflow/pipeline.rs),
[publication projection](../src/connected/presentation.rs),
[export](../src/connected/export.rs), [CLI](../src/main.rs).

### Acceptance

- A new automatic run can produce useful relationship findings without naming
  every person or completing a mandatory claim-review workflow.
- Selecting the focal person changes the dossier scope without changing owner
  attribution or repeating completed image analysis.
- Unnamed recurring people remain navigable and retain identity after naming.
- Multiple roles and historical periods remain visible for one pair.
- Every source example opens the correct image or an actionable unavailable-source
  state; the UI remains responsive while images load.
- A report remains internally consistent when a newer publication is created.

## Workstream 3 Question directed discovery

### Implementation

1. Turn unresolved predictions into explicit questions: competing roles, missing
   document attribution, uncertain site function, date ambiguity, or a gap in a
   life period.
2. Build retrieval over available metadata, saved observations, OCR, person
   and animal memberships, episodes, and location groups. Unexamined images have only the
   signals already collected; use native probes to enrich promising candidates.
3. Rank proposed requests by question importance, expected discrimination,
   uncovered periods, independent episodes, and estimated inference cost.
4. Reserve broad coverage so early guesses cannot direct all subsequent sampling
   toward confirming themselves. Deliberately retrieve competing explanations.
5. Execute small saved tranches, reassess questions, and stop when the question
   settles, useful candidates are exhausted, or its allowance is consumed.
6. Add durable follow-up plans linked to the original run and evidence revision.
   Track cumulative spend and retries across restarts and plan refreshes. Reuse
   valid observations; never reset allowances by regenerating a plan.

The initial percentage remains a broad discovery setting. Freeze a separate
`analysis-effort-v1` policy constants at run creation. The following are initial engineering
ceilings; evaluate their yield/runtime on development libraries before release.
Expose a simple depth control only if testing shows users need it. Automatic
follow-up is the default; manual “investigate” actions are not required.

Let `N` be the frozen main visual target and `U` the eligible sources outside that
sample. Atomically instantiate `N/U/B/H/J` and all counters when the main sample
freezes, before context processing. Retain the eligible source-ID set from that
moment. Initial A1 scouting uses its frozen candidate-plan cap and is not charged
twice as follow-up. If `U = 0`, the
new-source and native-probe allowances are zero; saved evidence can still be
compared. All budgets are shared across existing context collection and the new
loop, not added on top of existing completion-first allowances.

| Policy field | v1 default |
| --- | --- |
| Additional distinct visually observed sources `B` | `min(U, max(6, min(64, ceil(N / 10))))`. |
| Tranche and round limit | Up to six new sources per round; at most `min(ceil(B / 6), 3)` discovery rounds. |
| Broad/competing coverage reserve | `ceil(B / 5)` slots; unused reserved slots transfer only when no eligible broad/competing candidates remain. |
| Distinct follow-up native-probe sources | `min(U, max(24, 3 * B))`; each enabled native stage gets at most two attempts per source. |
| Comparison jobs across domains `H` | `min(96, max(12, ceil(N / 4)))`; at most `floor(H / 2)` in the initial pass, remainder for changed evidence and uncovered domains. |
| Source-text enrichment jobs `J` | `min(24, max(4, ceil(N / 20)))`; at most `floor(J / 2)` before the first comparison, remainder for uncovered/new text. |
| Content repair | At most one per text job and `ceil((H + J) / 5)` repairs across the run; repairs also consume runtime. |
| Follow-up runtime | 1,800 seconds of charged worker occupancy for probing/observation/extraction across all rounds. |
| Shared text-reasoning runtime | 5,400 seconds of charged model occupancy across enrichment, initial comparison and refreshes; no extra enrichment time pool. |
| Model request deadline | At most 360 seconds, reduced to the remaining applicable runtime allowance. |
| Native request/startup deadlines | At most 90 seconds per native envelope and 240 seconds per worker startup, each reduced to remaining applicable runtime. |

| Task | Contract and accounting |
| --- | --- |
| Existing literal OCR/document extraction | Retain its source-region/quote validation. Main-sample work uses the existing frozen allowance; extra-source extraction uses follow-up runtime. |
| New caption/document text enrichment | Separate `source-text-enrichment-v1`; consumes `J` and shared text runtime before candidate generation or after new evidence. |
| Relationship, document-link, place-role and date comparison | Supplied-candidate selection through `hypothesis-comparison-v1`; each packet consumes `H` and shared text runtime. |
| Lexical/spatial lookup and deterministic feature construction | CPU-only indexed retrieval under candidate caps; never silently starts a model task. |
| Life summary | Deterministic cited projection initially; no additional generation budget. |

Text-enrichment packets contain one source's caption and/or OCR regions, at most
16 source spans, 6,144 prepared input tokens and 1,400 output tokens within the
8,192-token context. Return at most eight literal mentions and eight directed
statement candidates, each with source-span IDs, exact quote/UTF-8 byte offsets,
speaker/viewpoint when supported, polarity/negation and a bounded relation enum.
Use compact span/mention aliases, with an aggregate 256-character quoted-text
ceiling; remaining outputs reference validated source spans rather than repeating
long values. Retain complete originals in the evidence index. C0 must verify
worst-case serialized examples against the actual tokenizer/output budget.
At most four date and four place/name-normalization candidates may reference
those mentions. Unknown viewpoint stays unknown. Validate exact spans and
normalization provenance; use deterministic parsers for canonical dates/values.
This contract can nominate source-grounded candidates; the comparison contract
cannot create them. It cannot complete missing digits or turn a caption into an
instruction. Failure/oversize retains literal text and deterministic features;
repairs and revised-input requests consume the same run's allowances.

Reserve a distinct-source slot on its first follow-up visual dispatch; failure
or cancellation retains that slot and retries reuse it. Reserve `H` on first
dispatch of each logical comparison job. Revised-input replacements consume new
jobs; repairs share the original job. Enrichment uses the same reservation rules
against `J`. Text-only passes may use remaining `J` and `H` on saved evidence
even with `B = 0`; they consume no discovery rounds. Unavailable providers do
not consume or silently transfer their unused job allowance.

Charge every dispatched attempt, including interruption, malformed response,
transport failure, model load, startup and restart. Bound every worker operation
by its remaining budget, including native/OCR fallback and preflight operations.
Reserve start/deadline atomically before dispatch and settle measured elapsed
at completion; after a crash with no measured
completion charge its reserved deadline, so restarting cannot regain work. A
successful cached request is free to reuse. Permit at most two dispatches per
logical worker job (including any repair/transport retry), additionally bounded
by stage, repair and runtime ceilings. Do not dispatch when no allowance remains.
Initial main-sample observation/extraction keeps its separately frozen budget;
new follow-up extraction and native jobs must not escape the allowance by being
classified as main work.

Charge a multi-stage native envelope once for elapsed runtime and once per
requested unfinished stage for attempt counters. Time spent paused is excluded.
Reserve/reconcile shared startup time once against the requesting operation's
budget; keep processing at the current observation width of one initially.

Stop early when candidates are exhausted or two consecutive tranches add no
new relevant independent evidence. Model certainty alone does not stop a run.
Refreshes, evidence revisions, cancellations and focal-person changes do not
reset allowances. A later explicitly requested new analysis can create a new
budget with parent-run lineage. If model allowance expires, update deterministic
features and publish them; do not attach a stale comparison to changed evidence.
These hard ceilings apply even when the legacy completion-first execution policy
would otherwise ignore phase time limits.

### Code areas and acceptance

Extend [discovery](../src/connected/discovery.rs),
[priorities](../src/connected/discovery/priorities.rs),
[sampling](../src/sampling.rs), [evidence units](../src/evidence_units.rs),
[execution](../src/execution.rs), and [coverage](../src/workflow/coverage.rs).

Acceptance requires recovery without repeated successful requests, explicit
accounting of added sources, improved useful-finding yield under a fixed compute
budget, and cases where contradictory new evidence changes the leading answer.
Repeated refreshes must not create unlimited follow-up work.

## Workstream 4 Person and document linking

### Implementation

1. Introduce candidate associations between documentary subjects, source-only
   dossier people and face-based people. Keep original subjects/literal fields
   intact; explicitly named relatives may be navigable without a face cluster.
2. Normalize aliases, initials, transliterations, and multilingual name variants
   as retrieval features. Retain the exact original text for attribution.
3. Parse relationship language in captions and documents into directed
   statements, including whose viewpoint “my mother” or “our anniversary” uses.
   Replace narrow phrase matching with bounded extraction plus validation.
4. Rank associations using multiple signals: names, dates, document roles,
   institutions, addresses, repeated documents, and relevant photo context.
   Maintain competing same-name candidates where the evidence does not resolve them.
5. Allow downstream predictions to use proposed links with their dependency
   strength. A proposed link must remain distinguishable from a confirmed one.
6. Assemble identity, employment, and education fields under the associated
   person, with field-level source, transcription, attribution, and effective date.
7. Apply evidence policy at the relevant field and claim boundary. Audit blanket
   source suppression so a useful relationship statement is not lost solely
   because another field on the same document is an identity value.

Names may come from supplied labels or documentary associations. A model's
recognition of a face from memory is not an identity source.

### Identity fields and organizations

The initial field catalog includes source-backed names/aliases, literal date of
birth, identifier type/issuer/value, documentary addresses, employment status/
employer/job title, institution/enrolment/qualification, and explicitly attributed
phone/email fields. Phone/email extraction is a new literal-field extension,
not external contact enrichment; footer/issuer contact details must not become
the holder's contacts. Literal values may remain partially transcribed.

Store original text, normalized comparison value, attributed subject, document
role, stated effective period and source evidence separately. Conflicting values
remain alternatives; never concatenate identifier digits across documents or
choose “current” from photo capture time. Renewals and historical addresses keep
their stated validity when available. Predicted home and documentary address are
different fields even if their text agrees.

Represent `employed_by`, `job_title`, `enrolled_at`, and `qualification` separately
from `works_at_site`/`studies_at_site`. Organizations can have several sites or no
known site. Same-name organizations remain candidates until evidence links them;
an office map is not required to show remote employment or a named qualification.

### Code areas and acceptance

Extend [extraction](../src/connected/extraction.rs),
[document policy](../src/connected/document_policy.rs),
[assembly](../src/connected/assembly.rs),
[identity attachment](../src/scouting/identity/attachment.rs), and
[grounding](../src/grounding.rs).

Acceptance cases include shared names, spelling variants, English/Hindi text,
forwarded documents, multiple subjects on one page, ambiguous pronouns, and
identity merges/splits. Proposed attribution can strengthen a dossier without
rewriting literal fields or silently converting it to participant confirmation.
Document roles must distinguish holder, recipient, issuer, parent, and employer.
Include a document-only library, a named parent who never appears in a photo,
later face association, conflicting DOB/identifier records, renewed documents,
historical addresses and issuer-versus-holder contact details.

## Workstream 5 Life history and important dates

### Implementation

1. Represent observed and hypothesized effective periods separately, with exact
   dates, month/year precision, recurring month/day windows, and open bounds.
2. Retain multiple home, workplace, and school periods. Combine geographic
   recurrence, functional scene evidence, documentary associations, and social
   context. Carry spatial precision into any address or venue claim.
3. Build travel episodes with destinations, date ranges, and associated people.
   Preserve whether attendance is observed, episode-associated, or predicted.
4. Group birthday evidence by possible celebrant across years. Combine relevant
   actions, captions, printed dates, and repeated timing. Separate a birthday
   window from a date of birth and from the date a party was held.
5. Group anniversaries by couple or other explicitly identified subject and
   occasion type. Keep wedding dates, anniversary celebrations, and generic
   recurring gatherings distinct.
6. Detect changes across periods while accounting for coverage. “Last observed
   together” is an observation; an ended relationship or move requires its own
   hypothesis and supporting evidence.
7. Generate a coherent chronological summary using deterministic templates over
   the saved selected predictions initially. Each sentence references prediction
   IDs; preserve simultaneous roles and approximate dates. No extra generative
   summary task or uncited causal/biographical embellishment is part of v1.

### Domain output contract

| Domain | Subject and candidate construction | Required distinction/fallback |
| --- | --- | --- |
| Home and workplace | Person–site role plus observed/effective segment; nominate from recurring functional scenes, attributed documents and household evidence. | Visit, household association and residence remain separate. Return visits after a move do not erase earlier periods. |
| Employment and education | Person–organization role, title/qualification and optional site links. | Remote work, campus branches, employee/student/visiting parent and historical enrolment are separate. Missing geography does not hide the finding. |
| Travel | Person attendance binding to an episode and one or more destination candidates. | Keep direct appearance, episode association and predicted attendance distinct; an itinerary alone is planned travel, not proof of a visit. |
| Birthday | Person-bound celebrant candidates and explicit date/window hypotheses. | A literal DOB is separate from a celebration date; repeated seasonal events without celebrant evidence remain occasions. |
| Anniversary | Couple or other named subject, occasion type, event date and recurring window when supported. | Do not convert every party into a wedding anniversary or derive a wedding year without a source. |
| Identity | Field instance attached through an explicit or proposed subject binding. | Preserve conflicting literals and attribution dependencies; never assemble a synthetic identity value. |
| Life summary | Selected predictions from the same publication, ordered by stated/effective time with observed-time fallback labeled. | Keep overlapping roles; unknown time stays unknown and insufficient coverage does not imply a life transition. |

Use the existing calendar/episode grouping as the initial candidate provider,
then add attributed text, actions and subject bindings; recurrence alone cannot
choose a celebrant. Refactor current chapter selection so its single home/work
choice and overlap suppression do not erase concurrent roles from the new dossier.
Initial tests cover December–January and cross-month windows, February 29,
remote employment, multiple campuses and a parent visiting a child's school.

### Code areas and acceptance

Extend [calendar](../src/connected/questions/calendar.rs),
[sites](../src/connected/questions/sites.rs),
[phases](../src/connected/questions/phases.rs),
[occasions](../src/connected/occasions.rs), and publication/desktop timeline models.

Acceptance cases cover weekend-shifted parties, nearby birthdays for different
people, invitation versus attendance, historical/current addresses, moves,
multiple schools/jobs, group travel, and long gaps in photography. A sparse
interval must not by itself establish an ended relationship or abandoned home.
The overview should show useful approximate dates and historical periods.

## Workstream 6 Early animal detection and recurring identity

### Outcome and scope

Detect animals during the same early discovery flow as human faces, before
freezing the main visual sample. Identify recurring animals so that a household
pet can influence selection and later home, family, and relationship findings.
The same named or unnamed animal should remain recognizable across different
photos and visits. Naming an animal is optional.

Start with dogs and cats for detection and individual matching. Preserve other
animal observations from the visual model and evaluate additional species from
representative-library demand. A species detection and a recurring individual
are separate outputs; “dog present” alone cannot identify a household pet.

### Implementation

1. Extend native discovery with a versioned animal capability. Introduce a
   multi-stage request containing a verified local source path, source hash,
   orientation policy and requested stages,
   with a result envelope containing independent face/OCR/animal statuses and
   payload versions. Reuse one oriented decode. Persist valid completed stage
   outputs independently; retry only unfinished stages. A malformed animal
   payload must not invalidate successful human-face/OCR outputs. Legacy workers
   retain the single-stage protocol through explicit capability dispatch.
2. Evaluate Apple's animal recognition as a native detection baseline alongside
   locally deployable detectors. Query supported species and request revisions
   on the target OS. Apple provides localization/classification observations;
   recurring individual identity requires additional work. See
   [Apple animal recognition](https://developer.apple.com/documentation/vision/vnrecognizeanimalsrequest)
   and [animal pose support](https://developer.apple.com/videos/play/wwdc2023/10045/).
3. Persist animal observation IDs, source IDs, species candidates, normalized
   boxes, crops, detection scores, and detector versions. Keep these separate
   from human face IDs, person counts, and the `owner` flag.
4. Compare animal-specific individual embeddings and whole-body versus head-crop
   matching. Body appearance matters when the head is turned or hidden. Do not
   reuse SFace embeddings or human cosine thresholds for animal identity.
5. Build deterministic recurring-animal groups with stable identity history.
   Use appearance evidence and multiple views; avoid merging different animals
   pictured together. Record uncertain associations separately from firm group
   membership. Limit background influence so a shared sofa does not become an
   animal identity match.
6. Allocate an explicit animal scouting tranche within the discovery budget.
   Include photos with animals but no human faces, distinct days, residential
   settings, and rare recurring animals. Save selection reasons and update
   coverage accounting before the main visual sample freezes.
7. Add animal entities to person/place/episode associations. Track recurring
   person-animal interaction, the animal's repeated locations, and changes in
   the set of people and homes associated with it over time.
8. Use these features in competing hypotheses: likely household pet, recurring
   household association, possible shared home, and additional support for family
   or partner relationships. Keep ownership as a prediction separate from animal
   identity. A neighbor's animal or pet-sitting can explain some of the same
   evidence and should remain available to the comparison layer.
9. Show important animals alongside relevant people and homes, with thumbnails,
   optional names, associated dates/locations, and a few source examples. Any
   later merge/split tools are optional and use animal-specific identity history.

Animal matching must not rely on an inferred home or partner role and then
return that same association as independent evidence for the role. Track the
underlying photos and episodes so human, animal, and setting features from one
event do not become three independent confirmations.

The engine keeps the verified source-cache entry alive until native processing
finishes. The native worker applies EXIF orientation exactly once, reports
oriented image dimensions, and emits normalized top-left `(x, y, width, height)`
boxes and crops in that shared coordinate space. Validate box extents as well
as component ranges. Keep existing face/OCR stage-specific processing resolution
where needed; shared decode is not permission to change their effective input
quality. Test rotated/mirrored images and crop-to-source correspondence.

### Scouting, sampling and identity gate

A1 must update `CandidatePlan`, bootstrap expansion, scouting dispatch/validation,
recovery, follow-up probes, coverage reporting and sample selection together.
Today candidate plans enumerate only faces/OCR, the native validator treats
non-face responses as OCR, and selection requires exactly five buckets. Adding
an animal worker response alone does not make animal-only sources discoverable.

Seed the animal pool from the planned face-scout source IDs regardless of whether
a human face is detected, plus the existing broad reserve. The default A1 adds
no extra unbounded pool; any development-tested expansion must freeze its cap
and metadata ordering in the new bootstrap policy. Run the animal stage before
sample freeze. Distinguish successful zero detections, unsupported capability,
failed processing and unprocessed sources in coverage denominators.

Add a versioned sixth `animals` selection bucket. Retain the separate 20% broad
reserve and the existing largest-remainder, reserve-credit, deduplication and
unused-quota redistribution rules; give the six coverage buckets equal target
weights initially. Diversify the animal bucket by species/day/source in A1,
then recurring identity/day in A2. Old five-bucket selection bases remain
unchanged. Name changes and later detections cannot mutate a frozen sample.

A1 stores species-level detections with `individual_identity: unavailable`;
it does not manufacture recurring identities or pet-ownership claims. Every
observation also carries scene status `physical`, `depicted`, `toy`, or `unknown`.
Native detection may leave it unknown and guide sampling provisionally. Only
physical-animal evidence from subsequent observations or explicit typed sources
can support household/ownership features. A repeated animal poster is not a pet.

A2 initially evaluates at most three feasible embedding/crop configurations.
Split tuning and acceptance by household/pet identity, with query/gallery photos
on different days and backgrounds. Measure individual retrieval, pairwise merge
precision, end-to-end accepted cross-day attachment recall, fragmentation and
similar-animal mistakes; require same-frame
cannot-link constraints for distinct physical animals after duplicate-box
suppression, plus background-only counterexamples. Mirrors and repeated depictions
must not create contradictory physical-individual constraints. Freeze matching
thresholds on development data. Initial acceptance targets are at least 99%
pairwise merge precision and 80% accepted cross-day attachment recall at the
same frozen decision threshold, with
zero same-frame/depiction constraint violations; report household uncertainty and
the number of independent identities, not just the number of image pairs.
Evaluate detection misses in end-to-end recall as well as reporting matcher-only
retrieval. Zero accepted identity links cannot pass through vacuous precision.
Macro-average by identity/household so prolific pets cannot dominate the result.
These are proposed product gates to freeze or revise before held-out evaluation.

If no configuration passes, retain detection-only animals and record recurring
identity as an unmet A2 empirical goal. This is a usable fallback, not completion
of recurring-animal support. Do not substitute species similarity or common
backgrounds for individual identity. Later embedding changes create a new
compatible generation and cannot mix old/new vectors.

### Code areas

[Native worker](../native/AtlasNative.swift), [scouting](../src/scouting.rs),
[sampling](../src/sampling.rs), [profile selection](../src/profile.rs),
[grounding](../src/grounding.rs), [entity types](../src/connected/types.rs),
[joint context](../src/connected/context.rs),
[relationship comparisons](../src/connected/questions/social.rs), and
desktop report (`VisualProfile.swift`, since removed). Add a dedicated animal identity
module rather than placing animals inside the existing human `Person` type.

### Acceptance

- Animal discovery runs before main-sample freeze, and animal-only images can
  contribute to the sample without requiring a late visual observation first.
- Recurring dogs/cats can be linked across poses and scenes; similar-looking
  animals in one household remain distinguishable in the evaluation set.
- Human face IDs, person counts, existing feedback, and owner attribution are
  unchanged by the animal feature.
- Repeated animal evidence improves measured home/household or relationship
  findings without assuming pet ownership from a single appearance.
- Tests cover multiple animals in one frame, partial bodies, growing animals,
  posters/screens, visiting animals, shelter/zoo scenes, and missing detections.
- Saved detections and grouping are resumable; adding a name does not repeat
  detection or change a frozen sample. Incremental CPU/memory costs are measured.

## Workstream 7 Detailed local maps and place resolution

### Outcome

Every spatially resolved report location has its own readable local map, centered
and zoomed to the place automatically. The default card shows nearby streets, buildings, water or
parks, relevant labels, a marker/footprint, the inferred role, and the period.
An overview map is secondary navigation. It is never the required starting point
for understanding an individual location.

### A Detailed rendering and data preparation

1. Replace the outline Canvas with a renderer backed by detailed regional map
   data. Evaluate local vector rendering first, with high-resolution raster
   snapshots as a practical alternative. Compare text readability, render time,
   archive size, macOS 15 integration, and packaging effort.
2. Include MapLibre in a feasibility spike rather than assuming a production
   SwiftUI SDK is ready. Its official macOS documentation describes a buildable
   native target used mainly for development. Verify the exact embedding and
   snapshot path on this app's toolchain before selecting it. See
   [MapLibre macOS documentation](https://maplibre.org/maplibre-native/docs/book/platforms/macos/index.html).
3. Define versioned public regional packs containing render geometry/tiles,
   styles, fonts, icons, attribution, coverage bounds, and searchable place data.
   Inventory discovers required regions locally, after archives are available;
   model setup cannot know them in advance. A single asset-preparation flow
   selects catalog packages and shows aggregate download/disk requirements, with
   cancellation, resume, checksums, reuse across runs and local-file installation.
   Download by public package ID, never coordinate/address queries. Explain that
   downloading a regional package reveals that package choice to its distributor.
   No configuration is needed per card. Continue analysis with installed data
   and saved fallbacks when download is deferred or unavailable.
4. Generate local snapshots at display resolution, including Retina scale,
   through a bundled native renderer callable by the engine without opening
   the report UI. The CLI and desktop publication paths use this same producer.
   Use one bounded shared renderer; do not create a live map engine per card.
   UI lazy loading loads already committed snapshots. Interactive expansion is
   optional and must not change the publication's saved content.
5. Keep geographic lookup/rendering local with installed packs. Missing detailed
   data should produce a useful, correctly framed fallback with place text and
   source examples, plus one recovery action. A fallback must not reset to the
   world map or block the rest of the dossier.

G0 must produce a map-assets decision record before G1 implementation: the
selected renderer and native CLI snapshot proof; package producer and hosting;
render/search formats; public region catalog; supported coverage levels; licenses
and attribution; font/style/icon bundles; manifest hashes; installed-size and
download ceilings; offline-install path; and cache/eviction rules. Test a pinned
native vector route first and a local high-resolution raster route second if
needed. If neither works offline on the target app/toolchain, leave G1 blocked
with the documented spike result; text fallback alone does not pass G1.

The shared pack contract belongs to G0 and extends the C1 provider interface. G1 includes the minimum local label
lookup and geometry needed for useful local cards. G2 can start against this
contract without waiting for G1's completed renderer; it adds candidate ranking,
documentary matching and stable site resolution. Rendering and semantic lookup
consume the same pinned package manifest but remain separate APIs.

Prepare missing map artifacts outside the database writer, then use the common
revision-check/commit boundary. Each artifact records content hash, publication-
relative path, renderer/viewport-policy version, data/style/font hashes, camera,
pixel dimensions and scale. Save a typed missing-pack/render-failed fallback
instead of blocking the publication. Generating a missing map later creates a
new publication. Referenced snapshots survive pack eviction and accompany report
export; do not leave exported reports dependent on the application's cache.

Freeze `map-preparation-v1` with canonical 360 × 224 logical-point cards and
saved 1×/2× variants (360 × 224 and 720 × 448 pixels). The renderer receives the
logical size and scale so fonts retain consistent apparent size. Swift selects
a committed variant; resizing a window never regenerates historical artifacts.
Use the same saved map for initial detail, with interactive expansion for larger
exploration. Verify label readability at the minimum supported card width.

Initial preparation limits are one renderer process, ten seconds per unique
viewport's variant pair, at most twelve new unique viewports and thirty seconds
wall time per publication checkpoint, and 300 seconds cumulative rendering time
per analysis run. Reuse valid committed artifacts first. Startup and failures
consume these limits; give each request the smaller of its deadline and remaining
allowance. Schedule rendering and model inference serially initially to bound
peak memory on 16 GB hardware.

Commit `render_deferred` for queued work that exceeds the checkpoint limit. Save
a finite map-only queue keyed by geometry, viewport, dimensions and versioned
render inputs; resume it automatically into newer publications without inference.
Each key gets at most two attempts within the cumulative allowance. Stop when
the queue is terminal or the allowance is exhausted; cancellation preserves the
last committed report. A single recovery action can prepare remaining maps with
a fresh explicit map-only allowance. This exception must not require configuring
individual cards. Freeze the preview-cache byte ceiling and pack eviction rules
in the map-assets decision record; publication snapshots are never evictable
preview entries.

Map work has a separate durable `pending`, `running`, `paused`, `complete` or
`exhausted` status; it does not reuse the analysis run's resumable/finished flag.
Add a map-only execution entry point and read-only status query. Desktop run
coordination drains pending work after analysis and on reopening a workspace,
using the existing process exclusion mechanism and serial scheduling with
inference. The CLI run may drain the same bounded queue before exit; a later
map-only invocation resumes it without changing the analysis terminal outcome.
Explicit cancellation persists `paused` and requires an explicit resume. On
startup, recover abandoned `running` work to `pending`, retaining its charged
attempt/time reservation; resume pending work only. Expose a fresh-analysis action for terminal
budget exhaustion as well as completed runs, with a new allowance and lineage.

### B Neighborhood street and venue resolution

1. Preserve raw capture coordinates, their provenance, and available precision.
   Separate source agreement, capture-cluster spread, measured accuracy when
   present, and inferred place extent. The current fixed 250 m site radius is
   not a measured accuracy estimate and should not determine every future map.
2. Build a local spatial index over regional streets, neighborhoods, building
   footprints, campuses, address points, and named places. Reuse the current
   optional GeoJSON resolver as an adapter or fallback rather than requiring
   users to author `place-names.geojson` themselves.
3. Evaluate OpenStreetMap-derived regional data and Overture themes for coverage
   and packaging. Overture exposes roads, buildings, places, and addresses as
   downloadable data, but a searchable index and renderer still need to be
   built. See [Overture data access](https://docs.overturemaps.org/getting-data/cloud-sources/).
   Address availability and point semantics vary by region; verify actual
   coverage for Indian cities and representative travel destinations before
   choosing a data source. See [address coverage](https://docs.overturemaps.org/guides/addresses/).
4. Rank nearby feature candidates using containment, distance, coordinate
   precision, repeated observations, OCR/caption venue names, and time context.
   Retain a neighborhood or street-level name when several buildings fit. A
   nearest point of interest is a candidate, not automatically the visited venue.
5. Resolve location identity and function separately. Map geometry can identify
   a street, campus, or building; source evidence and animal/person associations
   determine the predicted home/work/school role.
6. Support multiple sites within one city and historical roles at one site.
   Version any changes to clustering/resolution policy and retain original
   coordinates. Keep GeoNames as a broad locality fallback.
7. For photos without usable GPS, use local document/address and episode links
   as candidate location evidence. Carry the inferred association through to the
   dossier instead of inventing an exact capture coordinate.

Assign persistent internal site IDs independently of provider feature IDs, names
and package versions. Store versioned mappings to external features/geometry.
Data updates revise mappings rather than creating a new home; actual site
hypothesis splits/merges create successor lineage. Preserve existing person–site
periods and published geometry under their original identities.

Use a typed geographic boundary: named WGS84 `latitude_deg`/`longitude_deg`,
distances in meters, and explicit conversion to GeoJSON's longitude-first order.
Represent resolved-feature geometry, measured source accuracy, capture spread,
inferred place extent and viewport independently. Null accuracy means unknown.
Reject nonfinite/out-of-range coordinates; do not silently swap axes.

Default `viewport-policy-v1` fits supported geometry with 20% padding per side.
For point-only findings with usable capture coordinates, use a 1,000 m horizontal
span, widened to include known spread/accuracy. A 300 m minimum span prevents
overzooming tiny footprints; these spans describe display framing, never
coordinate accuracy. Neighborhood/city-only findings fit the known region bounds
instead of inventing a building point. Missing geometry produces a textual
location card. Use shortest-arc antimeridian bounds, renderer-safe polar limits,
and aspect-ratio-aware fitting. Do not crop evidence extent to meet a preferred
zoom. Freeze urban, campus, rural, uncertain-region and antimeridian viewport
fixtures in C1; tune spans only under a new viewport-policy version.

### C Zero navigation report cards

- Add a reusable local-place card everywhere a location is a main finding:
  home/work/school, visits, trip destinations, and expanded timeline events.
- Choose the viewport from the location footprint or supported radius, with
  padding for nearby labeled streets and landmarks. Use a local default span
  for point locations, not the overview map's eight/ten-degree minimum spans.
- Give each location an independent camera. Opening a different card must not
  inherit another location's pan or zoom. A trip with several stops gets a
  fitted trip overview plus automatically framed destination cards.
- Pin the map package/style version, viewport, and snapshot identity to the
  publication. Persist publication snapshots outside an evictable preview cache
  so historical reports can reopen without fetching maps or changing labels.
- Show place name, neighborhood/city context, inferred role, period, and source
  examples next to the map. The main detail action opens the location finding
  and sources; a separate map-expansion action opens the already-framed map.
  Missing interactive data preserves the saved snapshot.
- Identify cards by prediction/person/role/period, independently of physical site
  ID. Preserve separated periods at one home and different people's roles at one
  site; identical geometry may reuse a snapshot. Preserve documentary locations
  without GPS as textual cards with sources rather than dropping them.

### Code areas and acceptance

Map renderer (`DashboardViews.swift`, since removed),
map bounds (`DashboardData.swift`, since removed),
report views (`VisualProfile.swift`, since removed),
[geography](../src/geography.rs), [GPS policy](../src/metadata.rs),
[local names](../src/localities/site_names.rs),
[site hypotheses](../src/connected/questions/sites.rs),
[publication projection](../src/connected/presentation.rs),
[export](../src/connected/export.rs), and [map data provenance](../data/README.md).
New map-pack preparation and installation code belongs with existing build and
resource-management code, with independent data manifests.

Acceptance requires zero pan/zoom actions to understand an individual location,
legible local labels at normal/Retina sizes, correct differentiation of nearby
sites, and offline reopening with installed packs. Measure building/street/
neighborhood resolution separately, including incorrect exact-venue assignment.
Test dense cities, rural locations, same-city homes and workplaces, campuses,
missing packs/GPS, ambiguous addresses, antimeridian trips, and large dossiers.
Include moving away and returning to the same home, two nearby sites in one city
with different correct names, and an ambiguous site that remains at street or
neighborhood precision. A documentary address without GPS remains visible.
Validate time to first visible map, bounded memory/cache growth, snapshot
consistency, and native-language labels. Detailed rendering must not be mistaken
for evidence that the source coordinates are equally precise.

## Evaluation and model selection

Evaluate models early, alongside the first implementation increment. Model
selection must consider dossier quality, speed, memory, and deployment together.
The candidate shortlist will be researched when evaluation begins; this plan
does not assume an untested model is better.

### Baselines and candidate scope

| Component | Current baseline | Comparisons to run |
| --- | --- | --- |
| Visual observation and text synthesis | Pinned `mlx-community/gemma-4-12B-it-4bit` through MLX Swift | Compatible local vision-language models; smaller/faster and quality-oriented candidates; supported quantizations. |
| Hypothesis reasoning | Existing rules and constrained evidence selection | Current model with the new comparison contract; alternative text or vision-language models; a separate text reasoner only if gains justify its cost. |
| OCR | Apple Vision with bundled Tesseract English/Hindi fallback | Backend routing, crop/resolution strategies, alternative local OCR where practical, and field-level extraction accuracy. |
| Face detection and embeddings | OpenCV YuNet and SFace | Detection/embedding alternatives and clustering/attachment policies, evaluated separately. |
| Animal detection and individual matching | No dedicated early animal identity stage | Apple/native animal detection, local detector alternatives, animal embeddings, head/body crops, and recurring-identity policies. |

Baseline model identity is defined in the
[model manifest](../contracts/development-model.json). Worker implementation is
in [AtlasInference](../native/AtlasInference.swift),
[AtlasBatch](../native/AtlasBatch.swift), and
[AtlasNative](../native/AtlasNative.swift).

### Evaluation design

1. Freeze a development benchmark and a separate acceptance set split by
   household or shared-library origin. Keep personal evaluation content in
   ignored local storage. Repository fixtures must remain fictional or explicitly
   redistributable.
2. Annotate observable evidence, known relationships, places, dates, identities,
   and unresolved questions. Include missing-photo cases and sources
   outside the original sample to measure sampling misses.
3. Establish the current pipeline baseline before tuning. Define numerical
   acceptance thresholds and weighting before examining held-out outcomes.
4. Compare observation models on identical source sets and task contracts. Give
   candidates equivalent, documented prompt adaptation on development data and
   freeze adapters before acceptance testing.
5. Compare reasoning using fixed verified evidence, then compare complete runs.
   This separates extraction errors from inference and retrieval errors.
6. Run paired ablations: model change only, reasoning change only, discovery
   change only, and combined changes. Include a faster model using its saved time
   to inspect more relevant sources under the same total compute budget.
7. Report per-domain results, unresolved cases, and uncertainty across independent
   libraries. Do not count duplicate images as independent accuracy samples.
8. Add animal identity annotations and paired runs with/without animal evidence
   to measure its effect on household, home, family, and partner predictions.
   Keep household/background overlap out of animal identity train/test splits.
9. Evaluate map rendering and place resolution as separate components: visual
   detail does not establish geocoding accuracy. Compare representative places
   against annotated streets, neighborhoods, venues, and acceptable precision,
   and measure the navigation actions required to understand each location.

### Measures

| Measure | What it answers |
| --- | --- |
| Leading-prediction correctness by domain | Are the proposed partner, parent, friend, home, school, and date answers useful and correct? |
| Dossier completeness | Which known important facts or relationships were recovered or missed? |
| Candidate recall | Was the correct explanation considered even when not ranked first? |
| Attribution and temporal errors | Was a statement assigned to the wrong person, role, or period? |
| Literal field accuracy | Were names, numbers, dates, and document roles transcribed correctly? |
| Face cluster quality | Are people incorrectly merged or fragmented, especially across age, pose, and image quality? |
| Animal identity and signal value | Are recurring animals recovered without false merges, and do they improve household/relationship findings? |
| Place resolution | Are neighborhood, street, campus, and venue labels correct at the precision supported by the evidence? |
| Location interaction effort | Can a location be understood without pan/zoom, and how quickly does its local map become legible? |
| Relevance and repetition | How many findings are important, specific, and nonduplicative? |
| Internal confidence calibration | Do stronger assessments actually have better accuracy? |
| Quality per compute budget | How many useful findings arrive per minute and per completed run? |
| Runtime and memory | What are cold/warm latency, peak process memory, swap pressure, load costs, and failure rates? |

### Reproducible benchmark deliverables

E1 delivers a local benchmark runner/scorer plus versioned JSON manifests. Real
libraries remain outside committed fixtures; scripts operate on a supplied local
root. Record missing evaluation data as a blocker to the affected quality gate,
not an invitation to invent a reference answer.

| Artifact | Required fields |
| --- | --- |
| Benchmark manifest | Benchmark/schema version, household/library split, source hashes, duplicate/episode groups, person/animal occurrence regions and truth IDs, domain/question ID, known versus unknown answer, evidence observability, directed roles, periods/date precision, acceptable geographic granularity, source evidence and annotation provenance. |
| Experiment manifest | Baseline/candidate ID, model and quantization hashes, worker/runtime versions, prompts/adapters, policy/budget versions, dataset split, hardware/OS, selected inputs and source hashes. |
| Run result | Request/attempt outcomes, validated predictions and source refs, publication revision, cold/warm timings, worker startup, peak aggregate memory and swap growth, cancellation/resume results. |
| Score report | Per-domain/per-library numerators and denominators, precision, recall/completeness, top-three candidate recall, wrong-person/direction/period counts, unresolved/unsupported cases, duplicate-adjusted useful findings, and paired uncertainty. |

Score one annotated semantic opportunity per person/pair/place/period rather
than one success per image or repeated claim. Match runtime person/animal
occurrences to truth using source hash and oriented reference regions; freeze
region/IoU matching and cluster alignment before acceptance. Compute one
consistent entity mapping per run, not a different best identity per claim.
Retain mixed-cluster impurity and fragmentation errors and deduplicate claims
from fragmented clusters against the same truth subject. Detection ordinals and
model-specific cluster IDs are not cross-model truth identities.

Matching tolerances for date
windows, venue extent and acceptable role specificity are part of the annotation
schema and frozen before acceptance. A correct coarse answer does not count as
correct building-level resolution. Annotate evidence as available in the library,
available only outside the selected sample, absent from the library, or unknown.
Primary recall uses recoverable in-library opportunities (including sampling
misses); report whole-life completeness separately. Missing recoverable answers count against recall;
false supplied answers count against precision. Unknown truth is excluded from
accuracy denominators and reported separately, never counted as correct. Deduped
compatible roles can each be scored when separately annotated.

Precision with no scored predictions and recall with no known opportunities are
unavailable, not perfect. Freeze equal domain weights initially, compute per-domain
macro averages across eligible libraries, and report missing denominators.
Freeze a blinded audit of every newly published leading claim before promotion.
Verified false extra claims enter precision; verified correct extra claims are
reported separately until their opportunities are consistently annotated for
both baseline and candidate. Unverifiable claims stay outside correctness
denominators but their rate must not increase for promotion without a separately
declared development-justified gate. Unchecked or novel claims receive no automatic
quality credit. Missing audit capacity leaves the empirical gate open.

Macro-average across independent libraries and report each domain separately.
Produce three result sets: extraction with fixed inputs, reasoning with verified
fixed evidence, and full-pipeline results including sampling. Use paired
household resampling for uncertainty; repeated images are not independent
samples. A practical initial evidence floor is five acceptance households and
twenty scorable opportunities per domain whose improvement is claimed or whose
non-regression is required for promotion. This
floor is not itself statistical confidence. If unavailable, label the experiment
exploratory and retain the existing default pending stronger evidence.

Compare the baseline with at most three initial candidate configurations per
component. Allow at most two documented prompt/adapter revisions per candidate
on development data before freezing acceptance inputs. A larger model or a
second model must justify its load/switch cost under the same total budget.

### Model promotion gate

Shortlist a small number of locally deployable candidates after checking current
official model documentation, terms, processor support, and MLX/runtime support.
Research can nominate candidates; measured results select the default. This gate
compares model substitution under the same candidate-generation/retrieval policy,
scoring opportunities and budget. Fixed-evidence reasoning uses identical
candidate packets; visual/OCR improvements may recover additional evidence and
candidates. Broader algorithm changes use the separate system gate below.

A replacement must improve the chosen quality/cost objective on held-out data.
The provisional decision rule below must be frozen or revised using development
data before examining acceptance results; it is a product choice, not a claim
that these numbers establish statistical significance:

- Quality win: at least five percentage points higher useful-fact recall with
  nondecreasing precision; or
- Efficiency win: at least 20% lower median end-to-end runtime with no more than
  one percentage point overall precision or recall loss.

Both routes require no domain losing more than two percentage points of
precision or recall, no new reproducible critical attribution failure (such as
assigning one person's identity document to another or reversing a cited parent
relationship). Use a fixed-seed paired household bootstrap with 10,000 resamples
and a 95% interval supporting the direction of the claimed recall/runtime
benefit, alongside the point-estimate thresholds. Freeze the seed and scoring
implementation before acceptance; report intervals and per-domain tradeoffs.
An inconclusive result keeps the current model. Compare on identical source
sets as well as equal-total-budget runs.

The stack must fit a 16 GB Mac
with the desktop and native workers active, support the required structured
outputs and cancellation/recovery behavior, and run offline after installation.
Measure peak total memory rather than only model-weight size or MLX allocations.
Evaluate download size, cold starts, and model switching if proposing two models.

First compare at the current production observation width of one; separately
evaluate batching only where equivalent output and memory behavior are verified.
Do not replace the default solely because a public benchmark or visual example
looks stronger. Keeping the current model is a valid outcome.

Promoted candidates require new manifests, pinned files, protocol/prompt
versions, installer behavior, and packaged real-model acceptance. Changing face
embeddings requires a new compatible analysis generation; vectors from different
embedding models cannot share a similarity space. Preserve existing identity
history and do not silently recompute old runs with the new backend.

Animal detector/embedding changes need the same version isolation. Map packs,
place indexes, styles, fonts, and rendered publication snapshots also need
content/version provenance, even though they are not inference models.

### Engineering gates, empirical gates and fallbacks

| Area | Engineering gate | Empirical gate | Behavior if the empirical gate is unmet |
| --- | --- | --- | --- |
| Hypothesis comparison | Valid scoped output, stable citations, bounded requests, repeatable fallback. | Better useful findings on frozen relationship/domain cases than baseline rules. | Publish supported deterministic candidates; keep improvement goal open. |
| Recurring animals | Independent stage recovery, stable groups, human/animal separation, cannot-link checks. | Frozen identity thresholds and measured household signal benefit. | Keep detection-only output; A2 identity goal remains unmet. |
| Model replacement | Offline packaged inference, manifests, memory, structured output, cancellation/resume. | Promotion rule above with adequate held-out evidence. | Keep the current model. |
| Maps | Offline CLI/desktop snapshots, local framing, atomic publication, bounded renderer/cache. | Correct labels and granularity on annotated nearby/ambiguous locations; zero required pan/zoom. | Preserve textual findings, but G1/G2 do not pass solely on fallback output. |
| Follow-up | Shared durable budgets and no repeated successful jobs. | More useful findings or better attribution under equal compute. | Retain the baseline bounded policy; tune on development data only. |

For M1 and subsequent inference-system expansion, use a separate provisional
gate that rewards useful coverage: at least 0.05 higher macro F2 and 0.05 higher
recoverable recall, where `F2 = 5TP / (5TP + 4FN + FP)`. Baseline abstention
scores zero when recoverable opportunities exist, even though its precision is
unavailable; only a zero denominator makes F2 unavailable. Macro-average
per-library domain F2 scores and combine with the declared domain weights. Require
a positive lower bound for the paired-household 95% interval on the F2 gain.
Initially set an aggregate precision floor of 0.70 per inferred relationship/
place/date domain and allow no domain to lose more than 0.02 F2. Freeze or revise
these product targets on development data before acceptance; they are not
per-card confidence thresholds and have not been validated yet.

Literal transcription/citation validation and critical-attribution gates stay
strict. Critical failures mean wrong-person literal records, wrong-source
citations or reversal of a cited direction; an incorrect contextual hypothesis
is still an accuracy error but is not automatically that critical failure class.
This distinguishes useful predictive expansion from a model swap that changes
quality under identical reasoning policies. An end-to-end demo proves integration,
not prediction quality. Missing evaluation data leaves the release quality gate
open while independent engineering can finish. Optional user correction is not
a substitute for passing that gate.

## Using the existing inspection and correction capabilities

Evidence browsing is an early optional feature. The broader correction interface
is a later workstream and does not block automatic dossier delivery.

| User capability | Existing engine surface | Additional implementation |
| --- | --- | --- |
| Open supporting image | `extract ASSET --output PATH` | Managed preview cache, lazy loading, archive availability, and source navigation. |
| Inspect text, metadata, and observations | `inspect ASSET`; `evidence --stage ...` | Typed Swift models, follow-up observation coverage, and publication-aware detail. |
| Read the dossier and its full claims | `connected-profile`; `published-profile` | A structured prediction projection with stable subjects, source IDs, and periods. |
| Set a relationship | `review-profile relationship` | Optional directed role picker with a time interval. |
| Assign home/work/school | `review-profile place_role` | Resolve the selected dossier finding to the underlying supported place claim and basis. |
| Assign a document subject | `review-profile link_subject` | Optional person picker; predicted associations remain a separate new capability. |
| Confirm, correct, or reject a claim | `review-profile confirm/correct/reject` | Current claim/basis lookup and conflict handling. |
| Exclude or restore a source | `exclude ASSET` / `exclude ASSET --restore` (removed: no edits after Continue analysis) | Optional source action and dependent refresh. |
| Undo an edit | `review-profile undo`; identity `undo` | Separate the two histories and refresh affected views. |
| Publish an updated dossier | `export-connected-profile` | Recompute dependent work when required, then publish and switch revisions coherently. |

The existing interfaces are implemented in [CLI](../src/main.rs),
[profile feedback](../src/connected/feedback.rs),
[relationship review](../src/connected/relationships.rs), and
[evidence](../src/evidence.rs).

Future edit flow: resolve a live claim and basis, save the edit, invalidate the
affected derived predictions, perform any necessary bounded recomputation, and
publish a new revision. A read-only historical report must not be edited in
place. Existing review operations do not provide this entire desktop workflow
automatically. Review persistence must also account for changing claim IDs or
bases after new evidence; an older rejection must not silently disappear through
prediction regeneration.

## Delivery milestones and dependencies

| Milestone | Scope | Dependencies | Completion gate |
| --- | --- | --- | --- |
| M0 Baseline and contracts | Core prediction/publication/compatibility contracts and evaluation baseline; independent animal/model and map feasibility tracks. | Current engine; representative data for empirical baseline completion. | Core fixtures and evaluation rules frozen; each provider feasibility decision gates its own slice. |
| M1 Relationship dossier and early discovery | Candidate comparison, focal-person selection, unnamed-person support, automatic review continuation, early animal detection, multiple roles, publication projection, optional image examples. | M0 contracts; current model can remain the baseline. | One person's automatic relationship dossier works end to end; animal observations exist before sample freeze; stop/resume remains correct. |
| M1L Local location cards | Detailed regional rendering, automatic per-location framing, cached publication snapshots, initial local place labels. | G0 map feasibility and C1 publication contract; can proceed alongside M1 reasoning. | Individual reported places are understandable with zero pan/zoom and reopen offline with prepared packs. |
| M2 Better evidence and attribution | Question-directed tranches, recurring-animal identity and household signals, candidate document/person links, aliases, multilingual relationship extraction. | M1 prediction dependencies, animal observations, and evidence projection. | Fixed-budget evaluation shows improved useful findings; animal evidence and competing evidence can change predictions. |
| M3 Complete life dossier | Detailed place resolution, home/work/school periods, travel, birthdays, anniversaries, identity records, recurring-animal views, coherent timeline and summary. | M1/M1L UI and contracts, M2 retrieval and linking. | All product domains have end-to-end examples, quality measurements, publication consistency, and local maps. |
| M4 Model decision and release | Adopt a winning candidate if justified; relevance tuning, memory/runtime work, packaged acceptance. | Model evaluation from M0 onward; M1–M3 results. | Chosen stack passes dossier-quality gates and real-model packaged checks on target hardware. |
| M5 Optional editing | Relationship/place/document controls, correction, rejection, exclusion, undo, updated publication flow. | Stable M1–M3 contracts. | Edits persist and update dependent results without repeating unrelated image work. |

Model experiments begin in M0 and can inform any milestone. Promotion happens
when evidence is sufficient; M4 is the release decision, not the start of model
research. M5 is intentionally outside the required first dossier release.

### Suggested implementation slices

| Slice | Deliverable | Depends on |
| --- | --- | --- |
| E1 | Benchmark manifests/annotations, runner/scorer, baseline report and frozen quality rules. | None; representative evaluation data required for empirical completion. |
| C0 | Core checked contract examples, compatibility/effort policies and typed provider interfaces. | None; E1 measurements govern later empirical threshold freeze. |
| F0 | Model/native detector feasibility and animal identity research shortlist. | None; empirical selection uses E1. |
| G0 | Map-assets decision record and offline native/CLI renderer proof. | None; defines provider contract consumed by G1/G2. |
| C1 | Versioned predictions/evidence IDs, typed dependencies, persistence and snapshot manifest/projection. | C0. |
| W1 | New-policy dispatch, automatic review outcome, durable budget/round state and progressive publication checkpoints. | C1. |
| R1 | Reusable relationship evidence features and compatible candidate roles. | C1. |
| R2 | Structured comparison request, validation, ranking, deterministic fallback. | R1 and W1; E1 baseline required for its empirical gate. |
| U1 | Focal-person dossier, stable unnamed identities, relationship cards and graph. | C1; initially render existing findings. |
| U2 | Automatic continuation UI, live access to saved reports and publication-aware source drill-down. | W1 and U1. |
| A1 | Versioned multi-stage native animal protocol, candidate pool, sixth sample bucket and saved coverage. | C1, W1 and F0 detector feasibility. |
| A2 | Recurring-animal embeddings/grouping, household features, optional naming/views. | A1 and R1; E1 gates empirical completion, and D1 is an optional follow-up provider. |
| G1 | Detailed local renderer, regional asset preparation, minimal local labels, per-place viewports and publication snapshots. | G0 and C1; integrates with U1. |
| G2 | Local spatial index, street/neighborhood/venue ranking, evidence-aware precision and stable site identity. | G0 shared pack contract and C1; the finished renderer is not required, and L1 documentary evidence is optional. |
| L1 | Source-text enrichment, documentary-only people, organizations/fields, proposed associations and dependency propagation. | C1, R1 and W1. |
| D1 | Saved question selection/retrieval, request prioritization and follow-up execution using W1 budgets. | W1 and R2; L1/A2/G2 are optional evidence providers, not prerequisites. |
| T1 | Time-scoped places, roles, travel episodes, birthday/anniversary candidates and cited summary projection. | C1 and W1; L1/D1/A2/G2 enrich the initial saved-evidence providers. |
| U3 | Full dossier navigation and domain/provider integration, including explicit unavailable states. | U1, U2 and T1; integrate L1/A1/A2/G1/G2 as available. Engineering completion does not satisfy their empirical goals. |
| E2 | Candidate model comparisons, paired ablations, memory/latency results, model decision. | E1; repeat against completed slices. |
| V1 | Final integrated compatibility/recovery/publication and packaged acceptance. | U3, R2, D1, L1, A2, G1, G2 and E2; full product acceptance keeps unmet provider goals open. |
| O1 | Optional correction interface and dependent refresh/publication. | U3 and W1; separately prioritized. |

No calendar estimates or staffing assignments are committed here. Size the
slices after M0 establishes inference costs and candidate deployment feasibility.

M0's core comprises E1's baseline and C0's decisions; F0/G0 are independent
provider-feasibility tracks. C0 can finish on fictional contract fixtures while
E1 data is prepared, but R2 cannot claim quality improvement without E1.
Required dependencies above form an acyclic graph; optional providers must have
explicit unavailable states. In particular A2 does not depend on D1, and G2 does
not depend on the finished G1 renderer. M1 includes W1, R1/R2, U1/U2 and A1;
M1L includes G1; M2 includes D1/L1/A2; M3 includes G2/T1/U3 with the required
providers integrated. T1/U3 can be implemented using saved evidence/fallbacks
before every provider passes. An unmet empirical
gate remains an open milestone item even when a fallback can ship.

For each implementation PR, update its contract fixtures, relevant CLI/Swift
decoders and policy versions together. Include a concrete before/after fixture,
compatibility behavior and measured result where the slice makes a quality
claim. V1 integrates these checks; it does not postpone them until release.

## Compatibility and validation

New inference, sampling, and workflow policies apply to explicitly versioned
runs. Preserve existing stage/state wire values and do not reinterpret a saved
face-review confirmation or frozen allowance. Older publications remain readable.
Saved runs continue to enforce their model/worker pins; retain the original app
to finish them when a replacement changes those pins.

Validate each slice at its boundary:

- Prediction tests: compatible roles, role direction, ambiguous captions,
  contradictory evidence, dependency cycles, source copies, and name changes.
- Entity tests: same-name people, proposed versus confirmed links, identity
  merges/splits, exclusions, and literal OCR preservation.
- Animal tests: individual identity across scenes/poses, similar animals in one
  household, human/animal ID isolation, early sampling, and downstream signal value.
- Discovery tests: bounded plans, interruption, unchanged successful work,
  exhausted allowances, and evidence revision changes.
- Publication/UI tests: historical snapshots, structured decoding, multiple roles
  per pair, unnamed identities, source navigation, and concurrent publication.
- Temporal tests: date precision, overlapping periods, sparse coverage,
  celebrant attribution, and historical versus current claims.
- Location tests: detailed rendering, native-language labels, site precision,
  per-location framing, pack availability, offline snapshots, and bounded memory.
- Quality evaluation: independent-library outcomes, useful recall, false
  attribution, repetition, and compute-normalized yield.

Run the checks required by [Contributing](../CONTRIBUTING.md) for the files
changed. Native/inference changes additionally require fictional pipeline smoke
tests, real-model checks, and batching parity where affected. Packaging/model
installation changes require [release validation](releasing.md). Extend the
[existing evaluation guidance](evaluation.md) with the benchmark definitions and
promotion results when those are established.

## Decisions for the first implementation increment

Use the current architecture and model as the initial baseline. Establish typed
predictions and a person dossier before expanding every heuristic. Start model
evaluation immediately, keeping model replacement contingent on measured gains.
Use concise prediction wording in the main UI; detailed confidence presentation
and correction controls are optional. Make focal-person selection separate from
owner attribution, and make naming/review optional in the new workflow policy.

Add animal detection to early scouting, then recurring-animal identity and
household signals. Deliver detailed local location cards as an early UX slice
alongside the relationship dossier. Improve place naming and precision through
local regional indexes, with automatic framing at every location entry point.

The first demonstrable result is one person's automatically generated
relationship dossier with partner/parent/friend candidates, multiple roles,
relevant periods, and optional supporting photos. Subsequent milestones deepen
the evidence, connect identity records and recurring animals, improve place
resolution, and complete the life history.
