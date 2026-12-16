# Predictive dossier contracts v1

The Rust producer is `src/prediction/`; the Swift decoder is
`desktop/DossierData.swift`. The checked fictional cross-language fixture is
`predictive-dossier-v1.fixture.json`. This contract is independent of legacy
`Claim`, `Fact`, `cross_episode_question` and their evidence-selection sanitizer.
New runs use `atlas-automatic-dossier-2`, which adds explicitly attributed animal
scene observations. Workspaces from older run policies (automatic v1,
`atlas-fresh-pipeline-3`) cannot be resumed; the app asks for a new run.

## Identity, evidence and revisions

`SubjectRef` explicitly carries kind, ID, backend generation and nullable
membership revision. Directed candidates explicitly bind subject and object.
Documentary people have no face membership; same spelling in different documents
does not merge identities. Organizations and physical sites have separate kinds.

Evidence IDs digest typed features, producer version, original source/regions,
copy/episode closures, observation dates, attribution, transcription quality and
explicit dependencies. Display labels and generated prose never supply evidence
identity. Transcription (`not_applicable`, `literal_source`, `supported_ocr`,
`uncertain_ocr`) is separate from attribution (`source_bound`,
`proposed_multisignal`, `ambiguous`). Uncertain OCR cannot supply the highest tier.

Prediction IDs hash domain, semantic slot, directed semantic subjects and a saved
period-segment ID. Membership and period-bound changes revise analytical results
without changing semantic identity. Period matching uses stable original source
overlap, retains evidence IDs separately, and reuses only unique one-to-one
segments. Splits/merges create successor segments; effective time is not copied
into ambiguous successors. Identity lineage retains full membership endpoints.

Analytical revisions include evidence, candidate assessments, periods, aliases,
membership, upstream result revisions and policy/model/prompt pins. Job inputs
exclude their own results, display text, runtime ledgers and publication pointers.
Publication bases additionally pin entity display state, selected prediction
revisions, source policy, cited summary and map render inputs.

New fingerprints canonicalize JSON object keys and stabilize JSON number
round-tripping before hashing. This avoids changing the legacy parser's behavior
or reinterpreting old saved coordinate fingerprints. Unstable numeric payloads
are rejected. Unordered references use sorted sets; direction/ranking arrays
retain meaningful order.

Dates preserve precision, null bounds, source calendar and known offset. Gregorian
recurrence requires conversion provenance and explicit `wraps_year`. February29
stays February29. Unknown conversions preserve literal text. Observed and
effective periods are separate; reversed known bounds are rejected.

## Persistence producers

All following kinds use schema version1 in existing `derived_plans`:

| Kind | Producer | Mutability |
| --- | --- | --- |
| `dossier-evidence-v1` | evidence index | Immutable content ID |
| `dossier-evidence-index-v1` | publication adapter | Immutable content ID, separate analytical revision |
| `dossier-prediction-v1` | publication adapter | Immutable `prediction ID@analytical revision@result fingerprint` |
| `dossier-entities-v1` | entity provider | Immutable revision |
| `dossier-periods-v1` | period provider | Immutable revision |
| `dossier-job-v1` | job ledger | Mutable attempts/status; input and prepared packet immutable |
| `dossier-ledger-v1` | job ledger | One cumulative run allowance |
| `dossier-followup-v1` | retrieval provider | Saved finite tranche/checkpoint |
| `dossier-publication-v1` | publication adapter | Immutable manifest and snapshot |

People and pet names, merges and the “This is me” choice are made only at the
review, before Continue. Animal naming there is a typed `user_correction`
dependency, not a source quote. Display names never become evidence. A saved
report cannot be edited. Continue needs exactly one person marked “This is me”
(none only when a completed face scan found no face at all, hidden groups
included; that report has no owner) and sets the run to pending in the same
save, so a run stopped right after it resumes; afterwards `feedback`, `undo`
and `animal-feedback` are refused with `review_closed`.

Every dispatched attempt first reserves runtime in a writer transaction. Startup,
measurement, execution and repairs share that reservation. Missing completion
charges the full deadline on recovery. A persisted attributable raw response is
revalidated and adopted without dispatching the same successful work again.
Settled measured occupancy includes failed
and malformed responses. Each attempt retains its raw response, failure category
and charged time even after a successful repair. Stale late results are terminal
`inapplicable`; they never automatically requeue or refund consumed work.

`analysis-effort-v1` freezes the specification's N/U/B/H/J formulas and eligible
source IDs at sample freeze. Input changes create new jobs under the same
allowance. Cached success is free. Content repairs are limited to schema/reference
errors, one per logical job, two total dispatches per job, and the shared repair
and occupancy ceilings. Model requests have at most360seconds, native
envelopes90seconds, startup240seconds, reduced to remaining occupancy.

Provider results explicitly distinguish available/partial/unavailable. Domain
coverage distinguishes assessed/partial/not_assessed/no_evidence/unavailable;
omitted work is never negative evidence. Candidate retrieval caps contextual
neighbors at32 per entity/pass and candidates at64 per entity/domain; direct
grounded statements bypass contextual caps. Crowd membership is stored once.

## Saved publication and source CLI

Commands retain the `library-atlas --work WORKSPACE` convention:

| Command | Boundary |
| --- | --- |
| `published-dossier [--publication-id ID]` | Immutable manifest, typed dossier and Markdown; no inference |
| `export-dossier` | New coherent publication from available evidence/current validated results |
| `publication-evidence PUBLICATION PREDICTION` | Saved prediction, evidence text/regions, source refs and a separate `current_overlay` of excluded sources (empty unless the run holds exclusions) |
| `extract-publication-source PUBLICATION SOURCE --output PATH` | Exact hash-verified bytes using saved archive membership; no policy decode |
| `publication-source-evidence PUBLICATION SOURCE...` | Saved animal/place source evidence and the same `current_overlay` |
| `locate-publication-source PUBLICATION SOURCE ARCHIVE` | Verify an alternate archive locator against immutable source membership/content |
| `publication-status` | Latest saved publication ID and whether this build can open it (`current_version`), independent of run completion |
| `prepare-animal-model MANIFEST [--policy POLICY] [--experimental]` | Verify and register explicit local identity assets |
| `run-animal-model --native-worker PATH` | Resume bounded animal embeddings/grouping and publish |
| `animal-model-status` | Read model availability and empirical policy state |
| `evaluate-dossier REQUEST` | Annotation-blind engine evaluation projection |
| `map-work-status PUBLICATION` | Separate finite map queue status |
| `prepare-publication-maps PUBLICATION [--new-allowance] [--inference-worker PATH --model PATH]` | Map-only recovery; never resets inference. With a worker and model, a place renamed by map work rewrites the written profile |

Only the latest publication is kept. The transaction that saves a report (or
confirms an unchanged one) deletes every older publication, the evidence rows
and findings only those held, and older evidence indexes; their JSON/Markdown
files are deleted right after commit. A request naming a deleted publication
fails with missing_saved_artifact; the app compares the shown ID with
`publication-status` and loads the latest report. A saved report whose schema,
rule or reader versions differ from the running build is refused whole with
`other_version`, never read in part, rebuilt or deleted; `publication-status`
reports `current_version: false` and the app asks for a new run.

Responses carry `schema_version` and `publication_id`; evidence adds
`prediction_id` and `basis_hash`. Errors distinguish other_version,
unsupported_schema, missing_saved_artifact, unavailable_source and hash_mismatch; current-state
`inspect` remains a different endpoint. Source output never overwrites different
bytes. Cached source readers hold shared file locks through extraction lifetime.
Exclusions, when a run holds any, change current analysis; they do not purge
the latest report's saved source evidence. No current command adds them.

Artifacts are prepared outside the writer. Commit recomputes the semantic basis
under the writer lock, saves the manifest and changes the latest pointer together.
There are at most two immediate refresh retries; subsequent changes persist a
refresh-needed outcome and preserve the previous (latest) publication. Convenience files
are updated after commit. Every JSON/Markdown/map artifact has a relative path,
size and content hash. Reads of the saved report verify core JSON/Markdown immediately;
map PNG validation happens lazily at display/repair so a damaged map does not
block text or source access. Readers never substitute current derived data. Snapshot paths cannot escape the workspace through traversal or
symlinks.

Map pack/renderer protocols are documented separately in `map-pack-v1.md`.
English labels are sufficient, per the user's implementation clarification.
Native animal discovery uses `atlas-native-v4` / `atlas-native-multistage-1` with
independent `faces-1`, `ocr-1` and `animal-detections-1` results. Species detection
is separate from individual matching; unavailable identity is not a pet match.

## Validation status

### Relationship inference extension

The 9 December generality revision uses `dossier-person-appearance-v2`,
`candidate-policy-v4`, `hypothesis-comparison-v5`, `hypothesis-ranker-v6` and
`role-compatibility-v2`. Current runs use `hypothesis-comparison-v8` and
`hypothesis-ranker-v7`; a workspace from an older run policy cannot be resumed
and a saved report from another build is refused (`other_version`). V2 appearances keep actor-bound descriptions
and producer counts; unlinked freeform scene narrative is not copied into every
actor's evidence. V5 comparison
gives each role/polarity a chance within the packet, records omitted evidence counts,
and scopes grammar citations to each candidate and polarity. Missing support cannot
be treated as model disproof; missing opposition cannot be silently ignored by a
positive model assessment. A preferred relationship needs substantive evidence
inside the actual measured packet. Parent directions are incompatible; caregiving
may coexist with family or partnership.

Each assessment occupies its candidate's ordered `prefixItems` slot, with exact
array length and candidate/polarity-specific citation enums. The `items` descriptor
is retained for the pinned worker's model-visible schema description; the length
cap excludes additional items. Rust separately validates candidate order, citation
uniqueness and semantics. V5 fixes a v4 grammar regression allowing duplicate
candidate aliases; its semantic prompt is unchanged. Immutable results retain
their original contract version.

`relationship-scene-selection-v2` preserves round-robin dispatch order and uses
canonical copy/episode groups. Its default-empty optional policy field preserves
legacy plan serialization and hashes. The observation input/worker contract stays
`relationship-scene-v1`, allowing unchanged successful observations to be reused.
Uncovered named pairs are counted as a gap. Source-only Unicode name matches select
retrieval candidates; they do not establish identity, presence or relationships.
The current selection is v3, described below. The relationship-scene pass itself
is off in this build (`RELATIONSHIP_SCENES` in `runtime.rs`): measured on a run, it
added person descriptions but changed no role. Pair scenes and library statistics
decide roles, and saved scene observations are still read.

The subsequent provider-independent evidence revision uses
`hypothesis-comparison-v6`, `hypothesis-ranker-v7`,
`relationship-scene-selection-v3` and `question-selection-v2`.
V6 reviews observations and the strongest ordinary explanation before choosing
a relationship. Its typed evidence fit is a model interpretation, never new source
evidence or calibrated confidence. A preferred relationship requires a distinguishing
pattern or a cited attributable statement. Reliable contrary statements in the
same evidence period prevent a preferred/leading role; more generic photos cannot
outvote them. Existing union observation periods do not establish effective role
changes, onset/end dates or current status.

Comparison packets optionally retain canonical `source_groups` computed from the
full analytical copy/episode index. Empty maps preserve historical packet bytes.
Measured fitting removes groups for discarded source rows, and the model-visible
pair history summarizes only supplied rows. Evidence selection preserves opposition
and actor pairs, then favors independent groups, context and temporal coverage.

Scene selection v3 keeps initial two-per-pair nomination rounds and allows up to
eight nominations for uncertain pairs after discovery or during the finite final
pass. Shared images use a stable owner/named face roster and may incidentally
cover additional pairs. The 24-source, 600,000 ms cumulative scene allowance and
two-attempt ceiling remain unchanged. There is no separate relationship pass.
Empty/v2 scene plans remain accepted; SceneInput and observation jobs remain v1.
Question selection v2 prioritizes both members of a pair over counterpart-only
sources, without letting owner-only photos match every relationship question.
Native membership remains a retrieval hint, never proof of a relationship.

The developer cloud comparison is a separate fictional-input experiment. It does
not add cloud inference to ordinary app runs. Both arms use the same frozen
requests and expanded user text; local grammar decoding and cloud JSON-object
decoding/compute are recorded as differences. Both outputs use the same frozen
Rust validator. Credentials, provider responses and experiments stay outside Git.

`dossier-person-appearance-v1` preserves concrete saved face-bound descriptions,
actions and directed interactions as `person_appearance` evidence. Context labels
alone still cannot select a role. `relationship-scene-v1` adds bounded observations
of already-analyzed owner/named shared photos, including approximate visible life
stage. Life stage is an appearance estimate, not a birth date or proof of kinship.
The source observer never emits relationship roles. Original visual/native records
and pinned workers/models remain unchanged.

`candidate-policy-v3`, `hypothesis-comparison-v3` and `hypothesis-ranker-v5` compare
directed parent roles, sibling/family, partner and friend hypotheses. V3 records a
bounded evidence summary (model interpretation, never source evidence) and returns
a positive `preferred_candidate` or `none`; concrete observations and independent
source groups are required before a visual hypothesis can lead. Such conclusions
use “Possible,” retain alternatives, and never become source facts. Names select
relevance only. The absent optional `model_preference` field serializes exactly as
before, preserving historical candidate fingerprints. Compact request aliases
retain the full durable ID/source mapping in the saved packet.

While the relationship-scene pass is off, fresh analysis spends no follow-up
allowance on it. When on, it checks at most 24 selected already-analyzed photos
within the existing follow-up allowance.

Engineering checks use fictional data and do not establish prediction accuracy.
The implementation ledger records integration status, tokenizer measurements,
empirical gates and release blockers. This document describes the wire boundary;
it is not a claim that all provider or release acceptance gates have passed.

## Source-text enrichment contract pins

`dossier_enrichment_contract` freezes the source-text prompt/schema contract for
each workspace. New work uses `source-text-enrichment-v3`. Existing enrichment
jobs retain their exact `prompt_version`; a workspace without an explicit marker
infers its pin from those jobs. Mixed or unsupported pins are rejected. A new
prompt does not reset successful receipts, exhausted attempts, repair counts or
time charges. A saved report made under another contract is refused
(`other_version`), not read or rebuilt; the app asks for a new run.

All three contract files remain bundled. V1 retains its original request and
repair templates. V2 adds explicit empty/entity-only outputs and excludes neutral
statements and null statement objects, which attribution validation already
rejected. V3 preserves that schema and adds a complete named relationship example,
both-participant quote requirements, possessive/inverse direction and explicit
speaker rules. Its repair template is separately pinned. The validator is
`source-span-validation-v4`: exact source quotations, subject/type binding,
direction, polarity and context validation as in v3, plus relationship
sentences in further languages. Outside English and Hindi, a symmetric
relationship needs both people, a word for it and no denial, question or hearsay
word; a parent edge needs labelled name and parent fields, and a free-text
parent or child word supports only `relative_of`.

Every normal and repair request is measured with its pinned schema and prompt;
6144 input tokens, 1400 output tokens, one repair/two combined attempts, and the
shared frozen J/runtime allowance continue to apply. A v1/v2 saved prepared packet
must never be regenerated with a v3 template. New development validation uses
fresh isolated stores, preserving prior failed measurements. Non-person success
alone cannot establish acceptance: explicit named, negative and directional
relationship controls must also pass, and representative quality remains a
separate empirical gate.

## Worker reasoning profiles

When a request asks for it, `gemma4-thought-json-v1` requires advertised
worker capability and the pinned Gemma template SHA-256. Actual thinking-prefixed
normal/repair inputs are separately measured: at most 6144 input tokens, 768
reasoning tokens, 900 comparison-answer tokens, and 8192 combined context tokens.
The native worker requires natural thought-channel closure before constrained
JSON and fails on exhaustion; it never forces closure or exposes raw reasoning.
Receipts bind the profile/template, measured input, closure, phase timing and
separate/total generated counts. The original frozen job/runtime allowance and
one-repair limit still apply. Requests without reasoning use the existing path.

The native-only `gemma4-thought-json-v2` evaluation capability allows up to 3,840
reasoning tokens under the same template pin, measured-input ceiling and 8,192
combined-token ceiling. V1 retains its 768-token ceiling. The evaluation runner
allows 600 seconds per V2 response and at most 5,400 seconds per explicitly
requested experiment. This capability does not change the saved app RunPolicy,
default model selection or production allowance; the app's profile is V4 (below).
The larger-budget comparison is retained separately in the ranked-inference
report.

The separate native-only `gemma4-thought-json-v3` diagnostic profile retains V2's
limits and uses thought-channel sampling (temperature 1, top-p 0.95, top-k 64,
per-request seed 0). Its JSON answer remains constrained and greedy. The receipt
must identify this sampler; V1/V2 retain their original greedy behavior. Numerical
input-framing and repeated-16-token-sequence diagnostics contain no reasoning
text or token IDs. The default app policy does not select V3. Evaluation and
production stays on the existing comparison policy.

The `gemma4-thought-json-v4` production profile keeps V2's greedy sampler,
limits and template pin, and adds budget forcing: when a thought reaches its
token budget without a natural close, the worker appends the model's own
`<channel|>` delimiter and continues with the constrained answer. Its receipt
reports `reasoning_closed: true` and `reasoning_forced_close: true`. V1-V3 keep
failing on exhaustion. The app requests V4 with 128 thought tokens and falls
back to V2 on workers that do not advertise V4.
