# Predictive dossier evaluation

Status: E1 engineering tooling implemented; representative baseline and empirical
gates remain open. No representative annotated development/acceptance libraries
were supplied to this implementation slice. The committed fixtures are authored
fictional records. They establish scoring, recovery, and contract behavior only.
No model replacement or recurring-animal quality result follows from them.

The Python 3.9+ tools under `scripts/evaluation/` use the standard library, do not
download assets, and do not make network requests. Keep real annotations, source
paths, results and measurements in ignored `.local/` storage or outside Git.
The existing [evaluation guidance](evaluation.md) and
[implementation specification](predictive-dossier-implementation-plan.md) remain
authoritative for representative-data and hardware acceptance.

## Commands

Validate the supplied fictional contract example without opening source files:

```sh
PYTHONDONTWRITEBYTECODE=1 python3 scripts/evaluation/benchmark.py validate \
  --benchmark scripts/evaluation/fixtures/benchmark.json \
  --experiment scripts/evaluation/fixtures/experiment.json

PYTHONDONTWRITEBYTECODE=1 python3 scripts/evaluation/benchmark.py score \
  --benchmark scripts/evaluation/fixtures/benchmark.json \
  --experiment scripts/evaluation/fixtures/experiment.json \
  --result scripts/evaluation/fixtures/result.json \
  --output .local/evaluation/fictional-score.json

PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover \
  -s tests/tooling -p 'test_predictive_evaluation.py'
```

The example hashes identify the ASCII strings `source0`, `source1`, and
`source2`. They are not photographs or real household measurements. Passing
`--local-root PATH` to `validate` streams and verifies all source hashes and
rejects paths/symlinks escaping that root. Missing files fail explicitly.

For a real development study, prepare a benchmark manifest and pinned experiment
manifest outside Git, then use an explicit local adapter executable:

```sh
python3 scripts/evaluation/benchmark.py run \
  --benchmark /local/evaluation/benchmark.json \
  --experiment /local/evaluation/baseline.json \
  --local-root /local/evaluation/sources \
  --adapter /local/evaluation/atlas-adapter \
  --timeout 7200 --output .local/evaluation/baseline
```

Adapters are executable programs with JSON stdin and one JSON library result on
stdout. `--adapter-arg VALUE` adds one argument without shell interpretation.
The runner checks the executable SHA-256 against `adapter_sha256`; freeze any
additional script/model dependencies in the experiment manifest. Each request
includes the library ID, local root, source paths/hashes, selected source hashes,
and an allowlisted set of execution pins. Truth entities, annotation values,
opportunities, household IDs and annotation provenance never enter the request.
The adapter must not read the benchmark annotations independently.

[`engine_adapter.py`](../scripts/evaluation/engine_adapter.py) invokes the shipped
engine evaluation CLI. It checks the engine, configuration, worker, frozen
evidence and all model-file content pins. Freeze its argument list with
`adapter_arguments_sha256` (canonical JSON SHA-256); the configuration path and
configuration file SHA-256 are passed as `--config` and `--config-sha256`.
Changing a dependency creates a different isolated workspace and request ledger.

The adapter implements all three tracks:

* `fixed_evidence_reasoning` reads a SHA-pinned export from
  `export-evaluation-evidence PATH`, derives typed candidates, and optionally
  adopts matching saved comparison results. Default replay performs no inference.
  Setting configuration `run_reasoning: true` invokes `run-evaluation-reasoning`
  in an isolated workspace with the configured pinned inference worker/model.
  It uses identical verified evidence and candidate-generation policy, the
  shared bounded comparison ledger, and both halves of the frozen allowance.
  The original extraction model pin remains recorded separately. Reusing the
  same request adopts successful comparisons without redispatch; a changed
  request cannot overwrite another run. Changing only an ablation label does
  not run or simulate a replacement model.
* `fixed_input_extraction` writes a deterministic ZIP containing only the selected
  source bytes, runs the automatic pipeline at 100% through `documents`, and
  checks that both imported assets and the frozen image sample exactly equal
  the requested hashes. Non-eligible inputs fail this assertion rather than
  silently changing the fixed-input experiment. The result includes typed
  extraction rows, source regions and the actual pipeline outcome.
* `full_pipeline` runs `run-pilot` from explicitly configured local Takeout ZIPs
  under declared visual and total time allowances, including automatic sampling,
  enrichment, comparison and follow-up. The projection checks every imported
  source against the allowed library and exports actual saved publication,
  occurrences, attempts and ledger results. Partial/interrupted outcomes remain
  visible. No source files or model assets are downloaded.

The JSON configuration uses `schema_version: atlas-engine-adapter-config-1`,
`engine`, `engine_sha256`, and `libraries` keyed by library ID. A replay library
specifies `work`, `evidence`, and `evidence_sha256`; an execution library specifies
`workspace_root` and, for full pipeline, `archives` entries with `path`/`sha256`.
The execution `pipeline` object requires `native_worker`/`native_worker_sha256`,
`inference_worker`/`inference_worker_sha256`, `model`/`model_sha256`,
`total_timeout_seconds` (1–43200), `visual_max_seconds`, `sample_percent`, and
`analysis_assets` (the prepared shared asset root every fresh run freezes).
`fixed_input_max_bytes` defaults to 1 GiB. Workers and model assets are local and
read-only. Separate immutable configurations provide identical-input and
equal-total-budget studies; the ablation label never silently changes a budget.
Execution experiments must include `budget_limits` with concrete
`total_timeout_seconds`/`visual_max_seconds` and optional `fixed_input_max_bytes`,
matching the pinned adapter configuration. Paired comparisons reject changed
allowances; equal-budget promotion remains open when concrete limits are absent.
Engine asset IDs are converted from `A<sha256>` to content hashes, and person and
animal occurrences retain their oriented regions. Geographic values retain
resolved granularity; unresolved coordinates never receive building-level credit.

Pipeline experiments first call `prepare-evaluation-run`, which freezes an
evaluation-only component policy before import. Ordinary application runs retain
all components. The baseline reference is explicitly `current_rules`, the same
current deterministic candidate/evidence policy without the toggled components:

| Ablation | Comparison + source-text enrichment | Question discovery | Recurring animal identity |
| --- | --- | --- | --- |
| baseline / model_only | off | off | off |
| reasoning_only | on | off | off |
| discovery_only | off | on | off |
| combined | on | on | off |
| animal_evidence | on | on | on |

Model-only substitution uses a different pinned provider under the same switches;
native species scouting remains a shared input. These flags alter runtime
dispatch, not only reporting labels. A fixed-evidence comparison executes only
comparison; fixed-input extraction intentionally stops before these post-document
components. Model changes must be explicit in its provider pins.

`current_rules` is not the historical legacy app baseline. The native adapter
rejects `reference: historical_legacy`. Legacy connected publications contain
free-text guess labels/alternatives and human-readable periods and do not retain
the contemporaneous oriented occurrence regions. Recomputing through new rules
or attaching current memberships would change the baseline. A historical adapter
must consume an immutable original `published-profile` export with its SHA-256,
the matching original person/animal occurrence export (source hashes, regions,
runtime IDs and its SHA-256), and a versioned typed projection of the original
claims/periods. That projection must report unmappable labels as unresolved and
emit the existing `atlas-predictive-result-1` contract; it must not generate new
predictions. This specific historical export/projection is still unavailable.

No supplied representative household manifests were found in the authorized
local evaluation storage. Extraction/full-pipeline routes have command, pin,
isolation and exact-input regression checks; they have not been claimed as a
completed three-track representative quality study. Aggregate app memory, swap
and cancellation acceptance remain null unless independently measured.

The runner writes the pinned experiment and per-library request ledger before
dispatch. Identical successful jobs are reused. Failed jobs remain saved unless
`--retry-failed` is explicit; each logical job has at most two attempts. Recovery
charges an abandoned running attempt its entire reserved deadline. Timeouts and
keyboard cancellation terminate the adapter process group. Adapter output is
read from temporary files with a 64 MiB JSON ceiling. This avoids retaining an
unbounded stdout buffer in memory; adapters must also bound their own disk use.

Before inspecting acceptance results, freeze the reviewed development rules:

```sh
python3 scripts/evaluation/benchmark.py freeze \
  --benchmark /local/evaluation/benchmark.json \
  --development-evidence /local/evaluation/development-report.json \
  --output /local/evaluation/frozen-benchmark.json
```

The freeze records the evidence-file hash, rules hash, timestamp and declaration
that acceptance results have not been inspected. It cannot independently prove
that declaration; retain the study audit trail. An existing freeze cannot be
rewritten through this command. Update experiment `benchmark_sha256` after the
freeze and set `adapter_frozen: true` for acceptance.

`compare` takes the frozen benchmark plus baseline/candidate experiment and run
result paths. It validates and scores both inputs itself:

```sh
python3 scripts/evaluation/benchmark.py compare \
  --benchmark /local/evaluation/frozen-benchmark.json \
  --baseline-experiment /local/evaluation/baseline.json \
  --candidate-experiment /local/evaluation/candidate.json \
  --baseline-result /local/evaluation/baseline/result.json \
  --candidate-result /local/evaluation/candidate/result.json \
  --gate system --output .local/evaluation/decision.json
```

Use `--gate model` for model substitution under identical reasoning/retrieval
policy. A successful command means the comparison was computed; inspect
`decision` and `empirical_gate`. Missing evidence returns `retain_baseline` and
explicit blockers, never a fabricated successful quality score.
An eligible individual comparison reports `passed_for_this_paired_comparison`
and `release_ready: false`; the complete three-track study, both input/budget
comparisons, ablations and independent packaged acceptance still need review.

## Manifest contracts

Complete fictional JSON examples are in
[`scripts/evaluation/fixtures/`](../scripts/evaluation/fixtures/). Validators are
in [`contracts.py`](../scripts/evaluation/contracts.py). Canonical JSON uses
sorted object keys, compact separators, UTF-8, and no nonfinite numeric values.
Hashes cover those bytes. Arrays retain their declared order.

| Manifest | Required contents |
| --- | --- |
| `atlas-predictive-benchmark-1` | Benchmark ID, fictional/redistributable/private data class, annotation provenance, complete scoring rules, libraries and optional development freeze. |
| Library | ID, household/shared-origin IDs, development/acceptance split, sources, truth entities, semantic opportunities. IDs for households, origins, copy groups, episodes and truth entities are global within the benchmark. |
| Source | SHA-256, root-relative path, copy group and episode group. Source hashes, copy/episode groups, households, origins and truth IDs cannot cross development/acceptance splits. |
| Truth entity | Truth ID, kind, oriented normalized `[x,y,width,height]` occurrence regions keyed by source hash. Source-only entities use a `source_identity` digest anchored to source/region/literal evidence, never merely a display name. |
| Opportunity | ID, domain, semantic question ID/slot, ordered truth subjects, directed/explicit flags, known/unknown truth, observability, typed period, accepted values/predicates, date tolerance, geographic granularity, source evidence and annotation provenance. |
| `atlas-predictive-experiment-1` | Baseline/configuration/component IDs, model/quantization/worker/prompt/adapter hashes, worker/runtime/policy/budget versions, hardware/OS, split/track/ablation, input/budget comparison basis and selected source hashes by library. |
| `atlas-predictive-result-1` | Experiment hash and one result for every split library, including failures. Each result saves outcome, publication revision, attempts, runtime entities/predictions, measurements, cancellation/resume result and optional blinded audits. |

Tracks are `fixed_input_extraction`, `fixed_evidence_reasoning`, and
`full_pipeline`. Ablations are `baseline`, `model_only`, `reasoning_only`,
`discovery_only`, `combined`, and `animal_evidence`. Save both identical-input and
equal-total-budget experiments. Initial configuration indices are 0 for the
baseline and 1–3 for candidates; adapter revision indices are 0–2. The study owner
must retain the cross-experiment registry so relabeling does not evade those
investigation caps. Observation width starts at one.

Runtime predictions contain `id`, `domain`, `slot`, `subjects` (runtime entity
IDs), `directed`, `predicate`, `value`, `period`, `leading`, `rank` and
`source_sha256s`. Null is explicit when value/time is unknown. Supported domains
are relationships, places, dates, identity, animals, employment, education and
travel. Each compatible role can be its own opportunity. `source_evidence_complete`
declares whether the annotated support list is exhaustive; only an exhaustive
list can establish wrong-source attribution from an otherwise valid library
source omitted from that list.

Periods keep day/month/year/recurring-window/unknown precision. Day tolerances
are frozen per opportunity. Month/year precision is exact. Recurring windows
match exact month-day bounds, calendar and `wraps_year`; February 29 is not
silently shifted. Geographic answers must match the annotated acceptable
granularity. Optional truth `extent` uses WGS84 latitude/longitude plus a radius
in meters; containment does not grant finer precision. Documentary values compare
exactly against accepted literals; they are never assembled across records.

Required measurement keys are `elapsed_seconds`, `cold_seconds`, `warm_seconds`,
`startup_seconds`, `peak_aggregate_memory_bytes`, and `swap_growth_bytes`.
Unavailable measurements are null. Aggregate memory must include the app and
active workers, not just model weights or MLX allocations. The runner records
its own adapter wall time separately; it cannot infer cold/warm/startup or total
process memory from an arbitrary adapter. For release eligibility, the experiment
also records manually evidenced `hardware_acceptance` flags `target_16gb`,
`offline`, `packaged`, and `cancellation_resume`.

## Frozen scoring behavior

`atlas-predictive-scoring-1` is encoded in
[`rules-v1.json`](../scripts/evaluation/rules-v1.json). Product thresholds remain
provisional until reviewed against real development data. Changing the supported
policy requires a new version and implementation, not reinterpretation of an
old experiment.

Occurrence alignment runs once per library result, independently of claims.
Within each source/entity kind it greedily matches descending IoU at the frozen
0.5 threshold, with deterministic stable-ID tie breaks and one-to-one occurrence
assignment. A runtime cluster maps to its unique majority truth identity; tied
majorities stay unmapped. Several runtime fragments may map to the same truth
identity. Reports retain cluster impurity, unmatched occurrences and
fragmentation. Human and animal kinds cannot cross-match. Source-only mappings
require an exact source-identity anchor, with no fuzzy name matching.

The scorer deduplicates predictions after that mapping by semantic slot,
subjects, predicate/value and typed period. Undirected subjects are canonicalized;
directed parent/child endpoints retain order. It never remaps a cluster to make a
particular claim correct. A uniquely attributable wrong person, reversed explicit
direction, wrong period/role/value, and wrong source are counted separately.
Ambiguous opportunity matching stays an extra claim requiring audit.

Known recoverable opportunities include evidence outside the selected sample.
Missing them reduces recall. Known whole-life opportunities absent from the
library have a separate completeness denominator. Unknown truth does not count
as correct. Precision with no scored predictions and recall with no recoverable
opportunities are null. F2 is `5TP / (5TP + 4FN + FP)`; baseline abstention is zero
when recoverable opportunities exist. Candidates up to rank three supply a
separate candidate-recall metric.

Metrics are computed per library/domain, macro-averaged across eligible
libraries, then combined with equal domain weights. Numerators, denominators,
missing denominators, duplicates and unsupported/unresolved claims remain in the
report. Paired confidence intervals resample entire households using seed
`20261205`, exactly 10,000 draws, and 95% percentile intervals. Multiple libraries
from one household move together. Repeated photos never become independent
bootstrap samples.

Every newly published leading semantic claim requires a blinded audit before
promotion. An audit names its prediction, provenance, `blinded: true`, and one of
`verified_correct`, `verified_false`, or `unverifiable`. Verified false extras
enter precision. Verified correct extras are reported separately until both
variants have consistently annotated opportunities. Unchecked and unverifiable
claims earn no automatic credit. Conflicting annotations/audits require
adjudication. An increasing unverifiable rate blocks promotion.

Both gates require the acceptance evidence floor (five independent households,
twenty recoverable opportunities per scored domain), no remaining critical
attribution/citation failures, complete candidate runs, measured aggregate
memory/swap and target packaged/offline/recovery evidence. Fictional data always
blocks empirical promotion, even with apparently perfect test scores.

The model gate applies the plan's 0.05 recall gain/nondecreasing precision route
or 20% median runtime reduction with at most 0.01 overall loss, at most 0.02
per-domain precision/recall loss, and a positive paired interval for the claimed
benefit. The system gate requires 0.05 macro F2 and recoverable-recall gains, a
positive paired F2 interval, a 0.70 precision floor for inferred relationship,
place and date domains, and at most 0.02 domain F2 loss.

## Remaining empirical work

- Prepare consented, independently annotated development and acceptance
  libraries with occurrence regions, source copy/episode groups and adjudicated
  domain opportunities. The scorer cannot create missing ground truth.
- Supply pinned datasets/provider configurations to the implemented three-track
  adapter; run the baseline before tuning and freeze adapted prompts before
  acceptance. Repeat model/reasoning/discovery/animal ablations on those data.
- Collect real cold/warm/startup, aggregate memory, swap, cancellation/resume and
  packaged macOS 15/16 GB results. Current host/tooling tests do not substitute.
- Add the animal-specific retrieval/merge/attachment/fragmentation and household
  signal reports to the representative study. General animal-domain opportunity
  scoring and occurrence diagnostics do not establish the 99% merge precision /
  80% cross-day attachment product gates.
- Audit every new leading claim and record per-domain/household uncertainty.
  Until those resources and results exist, retain the current pinned model and
  leave E1/E2/V1 quality claims open.

## Measured engineering experiments

The actual engine/scorer mechanics command is:

```sh
PYTHONDONTWRITEBYTECODE=1 python3 scripts/evaluation/mechanics.py \
  --engine target/debug/library-atlas --output .local/evaluation/engine-mechanics-v1
```

On 2026-12-05, all six labels completed against the authored fixed-evidence
fixture, producing two typed predictions each. The five paired decisions were
`retain_baseline`, with the empirical gate open. The detailed pinned experiments,
run ledgers, scores and 10,000-resample paired reports are in that ignored output
directory. Since this fixture has no saved alternate-model/discovery outputs,
the labels are intentional no-ops. Replay timing variation is not an efficiency
claim. No representative benchmark manifests were found in the authorized
archive/local evaluation locations; no household accuracy scores were invented.

Real local text-only worker smoke checks used the archived, read-only current
Gemma 4 12B 4-bit baseline (`mlx-community/gemma-4-12B-it-4bit`, revision
`73bcf09092aa277861d5a191b989b666f7f32e8f`). Model content digest:
`fa86b75870c0216a20532a9d26e431be781970a8c725eb679f680df0b052ef74`;
worker digest:
`a042428af5e21d635433052b6ae71d976f6da8568ed0b5cd6feee12202f13d13`.
Metal required the explicitly authorized local process outside the sandbox;
the sandbox attempt reported unavailable Metal and retained its failed ledger.

| Fictional contract smoke | Attempts | Prompt / repair tokens | Output tokens | Charged worker time | Reported MLX peak bytes |
| --- | --- | --- | --- | --- | --- |
| R2 supplied-candidate comparison | 1 | 900 / 927 | 62 | 20.770 s | 7,307,835,362 |
| L1 literal enrichment, validator v2 | 1 | 1124 / 1152 | 171 | 26.311 s | 7,434,196,124 |
| L1 literal enrichment, validator v3 | 1 | 1124 / 1152 | 171 | 26.431 s | 7,433,229,476 |

Artifacts are `.local/measurements/r2-real-model-smoke-metal.json` and
`.local/measurements/l1-real-model-and-token-contracts-v2.json`. The real tokenizer
measured canonical item/ref-bound output examples, with an extra chat wrapper,
at 345 comparison tokens and 1088 enrichment tokens (limits 900 and 1400).
The v3 rerun in `.local/measurements/l1-real-model-and-token-contracts-v3.json`
also measured the complete 256-character Hindi quote ceiling with maximum item
counts at 1120 tokens, below the 1400-token output allowance.
These are MLX allocations and individual worker occupancy, not aggregate app RSS
or the complete 16 GB acceptance result.

Enrichment validator v1 rejected the baseline's otherwise exact named quotes
because its integer span offsets were inaccurate. V2 keeps the complete raw
response and canonicalizes offsets only when the unchanged quote has exactly
one occurrence in the supplied source span. Ambiguous repeated quotes still
require exact offsets; invented digits, subjects, role, direction or polarity
remain rejected. V3 adds conservative Hindi directed/negative and symmetric role
constructions and rejects a positive Hindi prefix followed by negation. The
validator version participates in the job input fingerprint, so changed rules
cannot reuse a result silently. Hindi names retain Devanagari combining marks;
unverified constructions remain visible as literal source text.

## Packaged rehearsal correction

The first three-photo packaged rehearsal reached visual-observation success but
ended with enrichment errors. Its unchanged record is
`.local/measurements/predictive-packaged-rehearsal-v1-gaps.json`;
`analysis_complete_without_gaps` is false. This is not full packaged acceptance.
The saved model responses attached neutral `works_at_site`/`lives_at` statements
to place names and neutral `planned_travel` statements to anonymous booking
headings. Repairs removed mentions but retained dangling statement references.
The attribution validator correctly rejected these outputs.

One corrective prompt/schema revision, `source-text-enrichment-v2`, explicitly
permits all-empty or entity-only output, distinguishes non-person headings and
venues, requires a named-person statement subject and existing non-null object,
and removes neutral statements that the validator already rejected. Its repair
instructions remove references to omitted mentions. Attribution, quote, scope,
direction and polarity validation are unchanged.

The v2 targeted run passed all three non-person snippets in one attempt each:
two named places retained entity-only output, and the anonymous booking retained
the all-empty output. The named-parent control failed both attempts because the
model quoted only "father is", reversed direction, then invented a speaker.
This failed control prevents treating v2 as a general improvement. All raw
outputs, measured packets and charges are preserved in
`.local/measurements/l1-nonperson-v2-corrective-rehearsal.json`.

A second bounded revision, `source-text-enrichment-v3`, adds a complete positive
relationship example with different names, requires both named participants in
the statement quote, explains possessive/inverse direction, and keeps speaker
null for ordinary third-person text. Its schema is unchanged from v2 and the
validator remains unchanged. The six-case targeted rerun includes the three
non-person snippets, original parent control, an explicit negative relation and
an inverse-child relation. Its separate artifact is
`.local/measurements/l1-source-snippets-v3-corrective-rehearsal.json`; a completed
engineering run must still satisfy every named control and does not establish
representative quality or packaged acceptance.

Fresh workspaces freeze the current contract in `dossier_enrichment_contract`.
Older jobs infer and retain their original v1/v2 pin even when the explicit
marker is absent. Original prompts, schemas, successful receipts and terminal
attempt history remain intact; a revision does not grant old failures a new job
or retry. Compatibility regressions verify that an existing v1 success is reused
without a worker or added charge, and an exhausted v1 failure retains exactly
its original attempts even with a provider available.
