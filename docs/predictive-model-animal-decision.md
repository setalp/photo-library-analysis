# Predictive dossier model and animal feasibility

Decision record F0 v1, 5 December 2026. This records research and capability
checks, not representative-library accuracy. The current inference model remains
the default. No alternative dossier inference weights were downloaded and no
empirical promotion gate has passed. The pinned A2 animal embedding model was
later converted and checked locally after storage recovery; those engineering
results below do not establish recurring-animal quality.

## Baseline and runtime

The baseline is `mlx-community/gemma-4-12B-it-4bit`, revision
`73bcf09092aa277861d5a191b989b666f7f32e8f`, 4-bit affine quantization with group
size 64. [The existing manifest](../contracts/development-model.json) pins every
required file. Retain those pins and old run compatibility.

The worker uses `VLMModelFactory` with a local model directory and guided JSON
generation. Its measurement envelope reports prepared input-token counts; the
advertised maximum input is 8,192 tokens. The dossier contracts must still use
their smaller prepared-input/output ceilings and include wrappers. Reuse that
measurement route for C0 instead of estimating tokens from characters.

[The lockfile](../worker/Package.resolved) pins MLX Swift 0.32.3 at
`19601207e9a0de51e03ee6ec0c3c5f3784275075` and MLX Swift LM 3.32.3 at
`3b339ad6e3b3f44c8121ecff5131c7fd55e075e6`. The available archived checkout's
`VLMModelFactory.swift` registers `qwen3_5`, `qwen3_5_moe`, `gemma4`, and
`gemma4_unified`, and explicitly lists the Gemma E4B model. That is code-level
feasibility evidence; it does not prove candidate weight loading, processor
parity, grammar behavior, cancellation, or packaged operation.

## Bounded inference shortlist

Consider at most these three alternatives to the baseline. Public Hugging Face
API metadata was fetched on the record date; hashes below are published weight
object digests, not locally verified downloads. A complete experiment manifest
must also pin and verify config, processor, tokenizer, template, and license
files. The listed size is weight storage, not total runtime memory.

| Candidate | Frozen repository revision | Weight bytes and SHA-256 | Reason to test |
| --- | --- | --- | --- |
| `mlx-community/gemma-4-e4b-it-4bit` | `475b9088d29754a3379866cf5aeb6b41acd313c2` | `model.safetensors`: 5,146,800,534 bytes; `932b8271fc3fe65adcc78b96c10c6268bbfb13e8f67d1358727c0d6ee97e1eff` | Same family, smaller weights; test quality/cost rather than assuming parity. |
| `mlx-community/Qwen3.5-4B-MLX-4bit` | `32f3e8ecf65426fc3306969496342d504bfa13f3` | `model.safetensors`: 3,034,300,695 bytes; `5fb9acd0246866381cf8c5c354c6db1019f6498eec4ccb4f5edcc71ffeacb2db` | Smaller local vision/text configuration, 4-bit/group 64. |
| `mlx-community/Qwen3.5-9B-4bit` | `8b2b98c00a6b4d291155e4890773ca8f769aee53` | First shard: 5,349,771,222 bytes, `a68b87558c6ef43f74c2bd63ce7e9092ceddc3101f3def0030774bae5f42aadd`; second shard: 600,449,850 bytes, `b0a770bf8469c7f3f18756a0e0283f1c1174344a83e059a4e483f6af4907352d` | Quality-oriented comparison within the existing runtime family. |

The [Gemma conversion card](https://huggingface.co/mlx-community/gemma-4-e4b-it-4bit)
declares `gemma` terms, while the current
[upstream Google card](https://huggingface.co/google/gemma-4-E4B-it) declares
Apache-2.0. Preserve the exact conversion's metadata and resolve its applicable
license before promotion or redistribution. Both shortlisted Qwen conversions
declare Apache-2.0; see the
[4B conversion](https://huggingface.co/mlx-community/Qwen3.5-4B-MLX-4bit),
[4B upstream](https://huggingface.co/Qwen/Qwen3.5-4B), and
[9B conversion](https://huggingface.co/mlx-community/Qwen3.5-9B-4bit).

Use one resident model, observation width one, the same verified evidence packets,
and the same cumulative effort policy. Run fixed-input extraction, fixed-evidence
reasoning, and full-pipeline/equal-total-budget comparisons separately. At most
two documented prompt adaptations per candidate precede a frozen acceptance
run. Public model benchmarks nominate candidates; they provide no dossier
quality credit. The plan's household floor, blind claim audit, paired bootstrap,
critical-attribution rules, aggregate memory measurements and packaged checks
remain required. No second resident reasoner is selected.

## A1 detector decision and actual probe results

Use `VNRecognizeAnimalsRequest` with explicit
`VNRecognizeAnimalsRequestRevision2` as the initial detector. The installed SDK
declares revision 2 and `supportedIdentifiers()` available from macOS 12, within
the application's macOS 15 target. It returns classified localized observations;
it does not identify recurring individuals. The OS supplies its weights, so pin
request revision, worker protocol, and OS build in the detector generation.
Do not assume an OS update preserves model bytes.

A metadata probe ran on arm64 macOS 27.2 build `26B5101f`, Xcode 27.2 build
`27B5028f`, Swift 6.4. It reported:

```text
VNRecognizeAnimalsRequest.defaultRevision = 2
supported revisions = 1, 2
revision 1 supported identifiers = Cat, Dog
revision 2 supported identifiers = Cat, Dog
VNGenerateImageFeaturePrintRequest supported revisions = 1, 2
```

The probe used only API metadata. A subsequent in-memory blank 320 × 240 image
probe failed in the sandbox with Vision ANE-plan/CVPixelBuffer errors. An
approved unsandboxed repeat also failed: the ANE compiler reported `Failed to
allocate memory for file backing`. A CPU-fallback probe then failed before
execution with Swift `error: other(28)`. At that point `df` showed 104 MiB free,
followed by a full disk. These are environmental failures, not detection
accuracy results. Storage recovery permits a fresh bounded native test; actual
detector execution and macOS 15 acceptance remain open.

The current [Apple VN request documentation](https://developer.apple.com/documentation/vision/vnrecognizeanimalsrequest)
describes supported-identifier queries. The newer
[Swift request revision documentation](https://developer.apple.com/documentation/vision/recognizeanimalsrequest/revision-swift.enum)
describes revision 3 head detection on supported systems. Do not confuse that
API with the probed VN revisions or make it the macOS 15 baseline.

The alternative reviewed is an Ultralytics YOLOv8n Core ML export. The
[official export guide](https://docs.ultralytics.com/integrations/coreml/)
supports YOLOv8 and a local Core ML path; the
[official model repository](https://huggingface.co/Ultralytics/YOLOv8) declares
AGPL-3.0, with other terms described by
[the publisher](https://www.ultralytics.com/license). No alternative detector
weight or production pin is selected. This route adds conversion/dependency and
licensing work without measured evidence of benefit over the native baseline.

Implementation constraints for A1:

- Reuse the oriented CGImage decode; preserve current face/OCR processing quality.
  Convert Vision rectangles to normalized top-left coordinates using
  `[minX, 1 - maxY, width, height]` and validate full extents.
- The current `scout` throws across stages. A multi-stage envelope needs
  independent stage outcomes, source hash, orientation/dimensions, revisions,
  and successful-stage reuse. Animal failure must not discard faces/OCR.
- Return successful zero detection distinctly from unavailable/failed/unprocessed.
  Keep `scene_status: unknown` until physical versus depiction/toy evidence exists.
- Run the stage on the frozen face-scout source pool plus broad reserve before
  sample freeze, including images that produced no human face. Update candidate
  planning, recovery and the sixth sampling bucket together.

## A2 individual identity experiment

The first animal-specific backbone to test is
[BVRA/MegaDescriptor-T-224](https://huggingface.co/BVRA/MegaDescriptor-T-224),
revision `3ea58ff6c6195bc748bb86c111ff40c32bdddcba`.
`pytorch_model.bin` is 204,267,588 bytes with published SHA-256
`62f53e6335d5f8ea4d764c91b442f8daa5ce7f316d388cc890e06c943218190c`.
Its card describes a Swin-T animal re-identification backbone with 224 × 224
inputs and CC BY-NC 4.0 terms. Those terms constrain distribution/use; an
experiment does not authorize silently making it a general production asset.

Limit the initial comparison to three crop configurations of this same backbone:

1. Oriented whole-body detector crop with a small frozen padding policy.
2. Source-supported head crop where available, with missing heads explicitly
   unavailable rather than substituting a guessed region.
3. Body crop with background masked using a separately pinned, validated mask
   provider; if that provider is absent, this configuration stays unavailable.

These isolate crop/background effects without conflating species classification
with identity. Head/body vectors must carry their configuration in the embedding
generation. Do not mix them or reuse SFace thresholds. A generic Apple image
feature print can be an engineering retrieval comparator, but it is not evidence
that an animal-specific identity requirement is satisfied.

The concrete next adapter experiment is:

1. Fetch the frozen T-224 object into ignored local storage and verify its hash.
   Install a separate, pinned conversion environment, recording package versions.
   Load the state dict with a restricted weights-only loader, reproduce the
   publisher's preprocessing, remove the classification head as required, and
   verify the resulting embedding dimension and finite values.
2. Export batch-one static RGB 224 × 224 inference through Core ML Tools to an
   ML Program targeting macOS 15; embed normalization consistently. Apple's
   [PyTorch conversion guide](https://apple.github.io/coremltools/docs-guides/source/convert-pytorch.html)
   supports direct conversion without ONNX. Conversion is a hypothesis to test,
   not a completed feasibility claim.
3. Compare source-framework and native-Core-ML embeddings on deterministic
   synthetic rasters and licensed animal crops, recording absolute/cosine error,
   cold/warm latency and peak memory. Pin the converted package digest and
   preprocessing. Package native inference without Python or runtime downloads.
4. Run the three configurations on explicit household/pet-identity splits with
   query/gallery days and backgrounds separated. Enforce same-frame physical
   cannot-links after duplicate-box suppression, and include depictions, mirrors,
   background-only examples and similar animals. Freeze thresholds on development
   data, then evaluate held-out data including detection misses.
5. Apply the plan's nonvacuous 99% merge precision / 80% cross-day accepted
   attachment-recall targets at one threshold, household/identity macro averages,
   constraint-violation count, fragmentation, and paired household-signal ablation.
   Failure keeps detection-only output with A2 explicitly unmet.

Also reviewed, without expanding this first three-configuration experiment:

- [MegaDescriptor-L-384](https://huggingface.co/BVRA/MegaDescriptor-L-384), revision
  `33b3c6f4ee0c386a4126cc3dcd23843920613fa1`, CC BY-NC 4.0;
  `pytorch_model.bin` 1,935,177,938 bytes, SHA-256
  `ccfe757f50f7984a115ffe00921cd4c09e260e645215463b23814586040227a3`.
  Larger conversion/download cost is not justified before T-224 measurements.
- [MiewID-msv3](https://huggingface.co/conservationxlabs/miewid-msv3), revision
  `4f1d7f2b521149e5fe34bb85f377248ce9971a7d`; `model.safetensors`
  205,809,924 bytes, SHA-256
  `adff92b39678f37eb74861c6399a741639a8907ec2382738e903d6120727b348`.
  Its card describes 440 × 440 wildlife individual embeddings including a dog
  evaluation. The inspected model metadata has no license declaration, and the
  [linked repository](https://github.com/WildMeOrg/wbia-plugin-miew-id) does not
  settle weight distribution rights. Do not silently adopt it.

Public [WildlifeDatasets](https://wildlifedatasets.github.io/wildlife-datasets/datasets/)
lists DogFaceNet and CatIndividualImages. The
[DogFaceNet author repository](https://github.com/GuillaumeMougeot/DogFaceNet)
links downloadable data and describes aligned web-sourced dog faces. These can
support exploratory retrieval tests after per-dataset rights and training overlap
are checked. They do not establish household-separated, cross-day home-library
acceptance or animal-to-person household signal value.

## Local resources and evaluation requirements

Use the pinned baseline weights from the [model manifest](../contracts/development-model.json)
and verify their checksums before benchmarking. Native dependency assets come
from the build setup documented in [releasing](releasing.md). Existing build
products may be reused after provenance verification.

The historical fictional release fixture measured 248.3 seconds and an MLX
allocator peak of 7,933,935,820 bytes on an Apple M4 with 16 GiB. This measures
fixture execution. End-to-end memory and animal recognition quality need separate
evaluation. Keep private workspaces, model weights and receipts in ignored storage.

## A1 engineering checkpoint

The animal-discovery implementation now includes `atlas-native-v4` with a
`scout-multistage` operation, one verified/oriented decode, independent
face/OCR/animal outcomes, stage-specific retries, and a shared envelope runtime
reservation retained after interruption. The legacy `scout` operation remains.
Automatic-dossier candidate plans add a frozen animal pool from face-scout IDs
and the broad reserve; their versioned selection basis has six equal-weight
coverage buckets. Legacy plans omit the new empty field and retain five buckets.
Animal observations use their own `AN` IDs and never enter human face membership.

Measured engineering checks on 5 December 2026:

- `cargo test --offline --locked --test animals --test selection --test selection_v2 --test expansion`
  with debug info/incremental compilation disabled: 28 tests passed (5 new animal,
  23 existing selection/expansion). These cover malformed animal payloads while
  face/OCR results survive, terminal-success reuse, charged interruption,
  detector-only output, old-worker unavailability, successful-zero denominators,
  pre-freeze animal coverage and unchanged legacy selection.
- `swiftc -typecheck` targeting `arm64-apple-macos15.0` with the production
  bridging headers passed for the updated native source.
- A local test worker linked the updated Swift source with the unchanged
  archived face/OCR objects and libraries. It is at
  `.local/checks/animal-native/AtlasNative`; this test link is not a portable
  packaged release artifact.
- [The native animal harness](../tests/native/check_animals.py), using
  [generated non-animal rasters](../tests/native/AnimalFixtures.swift), passed all
  eight EXIF orientations, successful zero detections, source-hash mismatch
  rejection, and preservation of successful animal output when the face stage
  lacked models. The sandbox first rejected Vision pixel-buffer access; the
  approved hardware-access run passed in 0.61 seconds at the harness process
  level. This is a warm synthetic contract run, not a detector latency benchmark.

The earlier actual-runtime blocker is therefore resolved for this host's
synthetic native checks. Positive animal detection quality, recurring individual
matching, household signal benefit, macOS 15 hardware execution and final
packaged acceptance remain separate open gates. No real animal image or
representative household was used in these checks.

## A2 engineering and actual model experiment checkpoint

`animals::identity` implements deterministic complete-link matching, independent
day requirements, same-frame physical cannot-links after duplicate suppression,
generation isolation, uncertain associations, immutable membership revisions,
merge/split lineage and separate optional names. Thresholds must come from a
frozen policy; the 7 December update adds a measured-generation provisional
default. Engineering receipts cannot claim accepted identity quality.
`animals::household` requires valid membership and physical source evidence,
retains root photos/episodes, and
keeps neighbor/visitor and pet-sitting alternatives. It accepts no inferred
home, partner or ownership input.

The native `animal-embed` adapter verifies a prepared Core ML package tree and
manifest, applies the shared oriented crop, emits finite normalized vectors, and
keeps one resident adapter. Rust dispatch is width one, at most 512 declared
crops per revision, a shared visual-ledger deadline up to 90 seconds, two
attempts, and successful-vector reuse. Embedding generation fingerprints include
the exact package, crop configuration and preprocessing. Body crops require the
observed detector region; head crops require source-region evidence. A masked
configuration explicitly reports its missing validated mask provider.

The [conversion/scoring utility](../scripts/evaluation/animal_identity.py) has
`probe`, `convert`, `parity`, `score`, `freeze-policy`, and `accept-policy`
commands. Scoring includes detector misses, accepted cross-day attachment,
pairwise and household-macro precision, identity fragmentation, same-frame and
depiction constraints, background false links and household bootstrap intervals.
Zero accepted links have null precision and fail acceptance. Fictional engineering
fixtures cannot pass the empirical gate, even with perfect arithmetic scores.

After the user's storage cleanup, the exact T-224 weight downloaded and verified
against the recorded SHA-256. The source checkpoint wraps an older timm model;
the pinned timm `checkpoint_filter_fn` handles its documented key migration and
derived buffers, followed by strict trained-parameter loading. The published
configuration uses ImageNet mean/std while its README example uses 0.5/0.5.
The experiment freezes the configuration's ImageNet normalization and explicit
224-pixel scale-fill preprocessing under
`rgb-224-scale-fill-imagenet-model-normalization-1`; it does not claim the two
publisher examples are equivalent. Core ML Tools warns that PyTorch 2.6 was not
in its tested matrix (latest listed 2.5); actual numeric checks below are the
evidence for this tested combination, not a general compatibility claim.

Primary sources for the pinned conversion stack are
[PyTorch 2.6](https://pypi.org/project/torch/2.6.0/),
[timm 1.0.15](https://pypi.org/project/timm/1.0.15/),
[Core ML Tools 8.3](https://pypi.org/project/coremltools/8.3.0/), and
[Apple's tracing workflow](https://apple.github.io/coremltools/docs-guides/source/convert-pytorch-workflow.html).
Source metadata digests: `config.json`
`27ef9cc22f677980785e0778fada1bbc03a9f6a294333756f308638f2e83b86c`;
`README.md` `0d02729894086de23776227aa59d5d76b076303238156bb2f2a47e7985914d8c`.

Local artifacts are under ignored `.local/animal-conversion/`:

| Artifact/configuration | Measured engineering result |
| --- | --- |
| `body-v1/manifest.json`, generation `a3b81b1d88202585e27ded9ea51c87ee5a3e0199d29c2583bcb44cc6cde779c6` | Core ML conversion succeeded; 768-dimensional native embeddings. |
| `body-v1/parity.json` | Four identical RGB224 rasters: black, gradient, noise, and a licensed cat image. Minimum source/native cosine 0.999999935; maximum component error 2.38e-7. First request including compile/load 3.71 seconds; subsequent requests 15–17 ms. |
| `body-v1/head-manifest.json`, generation `9da51758d139c5783f722b24a7e7b24fa1481b6b2cfd58de1b8c4dfa5a3c57f8` and `head-parity.json` | Distinct generation dispatch works with the same standardized rasters and numeric agreement; warm 12–14 ms. This checks runtime/preprocessing, not a head-versus-body retrieval advantage or an automatic head-region provider. |
| `body-v1/masked_body-manifest.json`, generation `a1de266ee22709f01236474d8b2a3fbd49427e7c1423202c2112acef0624803d` and `masked-body-parity.json` | Explicitly unavailable: validated mask provider not prepared. No vectors or accuracy scores manufactured. |

The positive image is Chelsea the cat, CC0 by Stefan van der Walt as stated in
the [scikit-image primary documentation](https://scikit-image.org/docs/stable/api/skimage.data.html#skimage.data.chelsea).
The v0.25.2 source raster is saved as `chelsea.png`, SHA-256
`596aa1e7cb875eb79f437e310381d26b338a81c2da23439704a73c4651e8c4bb`.
Apple Vision revision 2 detected one cat with score 0.6374. That actual test
exposed a negative 2.22e-16 top-left edge from coordinate arithmetic; the worker
now clamps numerical edge roundoff before the strict Rust extent validator.
The subsequent native run emitted a valid zero edge. One positive image is not
a detector quality benchmark or an identity dataset.

The body check observed native peak RSS 400.9 MB and Python peak RSS 613.4 MB;
head check observed 401.7 MB and 599.8 MB. These separate process peaks are not
simultaneous aggregate app memory. Source/native comparisons used identical
prepared RGB224 rasters; crop/resize quality and multi-view identity were not
evaluated. The candidate remains experimental and noncommercial-license
restricted; it is not shipped as a general production asset.

Still open: independent household/pet annotations with different days and
backgrounds; development-frozen matching thresholds; end-to-end detection and
cross-day identity acceptance; background/depiction/similar-animal quality;
automatic head/mask provider quality; household-signal ablation; aggregate app
memory and macOS 15 packaged execution. The original detector-only gating
decision is superseded by the 7 December provisional-prediction decision below.
A2 recurring-identity quality is not yet established.

A1/A2 self-review notes: independent stage failures preserve other stages;
legacy five-bucket contracts remain frozen; no animal IDs enter human identity;
identity labels do not affect frozen selection; short interrupted runtime
reservations remain charged; unaccepted groups now feed only provisional household suggestions (see the 7 December decision below);
new split children include predecessor lineage to avoid reusing the retained
identity ID; derived membership is unchanged on identical replay. Independent
integration review and complete application packaging remain required.

Independent A2 review identified and corrected two provenance defects. Accepted
receipts now bind the exact embedding generation and a canonical matching-policy
fingerprint; reusing the receipt after a threshold or model change cannot enable
production identity. Household inputs inherit the canonical observed copy and
episode families, reject invented capture dates, and require two independent
connected evidence components. Two exported copies with different source IDs
cannot establish recurrence. Physical-scene proofs also walk their observed and
alias dependency closure, so wrapping a predicted home/relationship dependency
in an observed row cannot turn it into physical animal evidence. Regression
fixtures cover these cases; they establish engineering behavior only.

The initial per-run prepared-asset route remains as compatible CLI commands:
`prepare-animal-model MANIFEST [--policy POLICY] --experimental`,
`animal-model-status`, and `run-animal-model --native-worker PATH`.
The 7 December shared-setup flow below supersedes its desktop panel and opt-in.
Preparation verifies local package pins and registers the immutable generation;
it downloads nothing. A policy supplies all matching thresholds explicitly.
`animals::cli::run_configured` is the automatic pipeline hook after scouting and
visual configuration. Without preparation it returns a detector-only status.
With preparation it uses the already frozen visual allowance, width one, and a
90-second durable reservation per crop including lazy native startup. Fully
cached runs start no native process. Optional engineering crop files are bounded
and generation-scoped; their scene claims must resolve to canonical observed
proofs before identity grouping.
Lazy startup also verifies the run's frozen native executable digest before any
new embedding request. Missing or changed workers do not prevent reuse of cached
successful vectors. Partial crop results retain a separate provider-partial
status; experimental identity acceptance is not a substitute for runtime success.

`animal-scene-observation-2` extends only new-policy image contracts with up to
four source-filtered native animal aliases, oriented boxes, scene status and two
concrete human interactions per region. It retains canonical AN/face IDs in the
saved `Grounded` response, never model-created geometry. Physical presence needs
an ordinary single-scene photo, visible references and no uncertain reflection;
screens, artwork and toys remain distinct. Interactions require physically
present native faces and cannot state ownership or inferred household roles.
Source-backed scene cards work without prepared identity weights. This is a
versioned model-observation path with uncalibrated semantic accuracy, not a new
identity-quality acceptance result.

The scene extension is gated by `atlas-automatic-dossier-2`. Existing automatic
v1 runs retain their original observation contract and six-bucket animal
selection; v2 adds the source-aware scene field. Older `Grounded` JSON omits the
default-empty extension and remains decodable. Native/scene/model pins and the
original response revision remain in projected provenance.

Independent domain review also found that a multi-source derived evidence row
could accidentally union independent copy/episode components throughout the
dossier. `hypothesis-ranker-v2` preserves each row's component set and counts the
union per candidate; only actual shared source/copy/episode relationships join
components. Four regression cases cover unrelated derived rows, aggregated
support, real transitive duplicates and independent opposition. The version bump
prevents silently reusing comparison/ranking inputs under changed semantics.

The independent D1 recovery review led to recorded-response replay shared by
native and model jobs. A crash after a durable raw response no longer requires
redispatch: source/contract references are revalidated under the original input,
adoption and completion share the writer, and the full interrupted reservation
remains charged. Native partial envelopes close before their remaining stage
subset is retried; already successful stages and face membership work survive.
Missing providers remain durable gaps. Six regression cases exercise successful
and partial native replay, model replay without model assets, stage-only retry,
explicit provider absence, and exact-value discovery gain without counting
exported copies. These are engineering fixtures, not accuracy measurements.

The R1 completion review advances the ranker to `hypothesis-ranker-v3`: evidence
tier, net independent support, validated ordinal assessment, observed recency,
then stable candidate ID. Recency applies only to relationship questions without
a closed effective interval and only to supporting evidence inside the bound
observed period. All compared dates use their shared coarsest available precision;
unknown, recurring or out-of-period dates cannot acquire an invented day. The
same substantive tuple resolves incompatibility ties; candidate IDs control only
display order. Examples select one representative per canonical copy/episode
component, rather than filling eight slots with exports of the same event.
Seven ranker regressions now cover independence, recency, historical roles,
partial date precision and example diversity. No ranking weights were tuned to
fictional fixtures, and development-household calibration remains unavailable.

### Live scene contract check, 2026-12-05

One bounded check used only the CC0 Chelsea cat image, the exact verified
development baseline weights, current `AtlasNative`, and `AtlasInference`
SHA-256 `2ae8fbcbfdbba6f0fa499670f1ff21a3d8c7f745578003eddfe5963b79713f2f`.
The first attempt exposed an unsatisfiable empty face-ID enum inside a zero-length
interaction array. Guided generation compiles item schemas even for empty
arrays. The corrected schema uses a satisfiable inert item schema when
`maxItems=0`, and the scene marker advances from provisional v1 to v2 so the
contract fingerprint changes. A regression covers both no-face and zero-animal
contexts.

The rerun passed engine validation: one physical cat linked to the supplied
native box/AN alias, concrete fur/eye details, no human interactions, and no
identity or household claim. It measured 2,143 input tokens and 239 output tokens,
3.087 seconds startup and 45.573 seconds total including startup and validation.
Reported peak MLX memory was 8,251,475,872 bytes; sampled inference-process RSS
was 1,459,240,960 bytes. These are distinct measurements and do not establish an
aggregate application memory peak. The model also emitted an unknown setting
with negated support; that is not geographic or household evidence.

Raw request/schema, native detection, model response, validated result and report
are local ignored artifacts in `.local/checks/animal-scene-live/`; the harness is
`.local/checks/animal-scene-live.py`. Its sole image is the previously recorded
public engineering asset. The model process was stopped after the check. This
demonstrates one real scene-contract execution, not recurring-animal retrieval,
species breadth, household attribution accuracy, or the held-out 99%/80% gate.

### Provisional household suggestions, 2026-12-07

Explicit product steering supersedes the earlier blanket empirical-acceptance
gate on animal household suggestions. Missing held-out evaluation no longer
disables useful inferences. `animal-dossier-2` publishes possible recurring
animals and possible household pets when physical region evidence, canonical
copy/episode independence and repeated days support them. Uncalibrated identity
uses `proposed_multisignal` binding, capped below the highest evidence tier.
Benchmark acceptance remains separately false/unavailable. Similar-looking
animals, visitors and pet-sitting remain alternatives. A repeated place alone
supports “Seen repeatedly at …”, not ownership. Explicit negative ownership
evidence prevents a leading pet suggestion; user corrections retain priority.
Species detection alone, depictions, toys, uncertain reflections and same-frame
cannot-links retain their prior constraints. No predicted home supplies physical
animal or household support.

A bounded native experiment ran the existing pinned
`BVRA/MegaDescriptor-T-224` (Swin-T) Core ML body model, generation
`a3b81b1d88202585e27ded9ea51c87ee5a3e0199d29c2583bcb44cc6cde779c6`,
on eight transformations of the CC0 Chelsea cat and four synthetic controls.
Its 12 sequential embeddings took 1.412 seconds including native startup.
Relative to the original resized raster, JPEG quality 0.35 scored 0.951285,
horizontal mirroring 0.957391, a 5% crop on each edge 0.952527, a 15% crop
0.829730, and lighting/contrast changes 0.991093–0.998927. The minimum across
all 28 cat-variant pairs was 0.825014. The highest of the 32 cat/control pairs
was 0.092030; controls were black, gradient, seeded noise and checkerboard.

`animal-public-transform-policy-2` therefore uses a provisional complete-link
group threshold of 0.85 and uncertain-pair threshold of 0.75, with the existing
0.8 same-source duplicate-box IoU. This preserves moderate transformations while
leaving strong-crop matches uncertain. It is a versioned engineering heuristic,
not a calibrated identity boundary: no different real cats, pose changes,
household populations, actual cross-day pairs, or ownership ground truth were
tested. The global default is restricted to this exact 768-dimensional prepared
generation. Other models need an explicit policy. Acceptance counts and quality
measurements remain zero; these transformation scores are never probabilities
or held-out precision/recall.

Local ignored artifacts are `.local/checks/animal-robustness/report.json`,
`vectors.json`, `fixtures.swift`, `run.py` and the generated rasters. The source
remains the previously recorded CC0 Chelsea image; no private photos or old runs
were used. Reproduction sources are checked in under
`scripts/evaluation/animal_robustness.swift` and `animal_robustness.py`.
The checked-in reproducer reran successfully in 0.797 seconds with identical
pairwise scores; its separate report is
`.local/checks/animal-robustness-reproduced/report.json`. Runtime varies with
warm caches and is not a throughput benchmark. Both native workers were stopped.

### Preview grouping and ranked review choices, 2026-12-07

An authorized saved-vector replay on one real library found vectors for nearly
every detection. No compatible pair met the frozen 0.85 physical identity
threshold. `animal-preview-candidates-2` tentatively groups using the frozen
0.75 uncertain threshold and preserves species and same-frame constraints;
the few pairs it grouped were already inside an explicit saved merge.
The physical identity threshold and household evidence requirements are unchanged.

The preview saves up to eight nearest external groups per observation (at most
8 × 512 pairs), ranks compatible groups by their strongest saved pair, and
shows up to eight choices. `appearance_ranking_not_identity` results are review
suggestions. Naming a candidate does not establish matching evidence. Ready
previews preserve their names, membership, history and bounds. Interrupted old
previews retain their frozen policy and reuse recorded vectors.

A positive-only replay used one explicit saved merge. Every compatible
embedded query group ranked a confirmed counterpart first, and most directed
suggestions were confirmed. Unverified links have no known label, so the
replay measures candidate retrieval on one run, not precision. The figures stay
in the ignored local receipts below, because they describe a private library.

Reproduce aggregate counts with
[`animal_preview.py`](../scripts/evaluation/animal_preview.py) using
`--database <authorized-run-db> --output <ignored-local-report>`. It opens
SQLite read-only and exports no source IDs, vectors, labels or images. Local
receipts include `.local/checks/animal-preview-v2-replay-20261207.json` and
`.local/checks/animal-ranking-positive-replay-20261207.json`. Fictional checks
cover ranking bounds, complete-link grouping, incompatible generations,
same-frame constraints and frozen-policy replay.

### Rank-based review hints, 2026-12-15

A later run's real vectors, with one user-confirmed multi-sighting pet group as
ground truth, showed that the thresholds above never fire on real photos: the
same pet across days scored well below them and overlapped the scores of other
animals. Automatic merging at a lower threshold, mutual-nearest grouping and
group-centroid scores all mixed other animals into the pet's groups.

Ranks carry more signal than values: for most pet sightings the nearest
compatible sighting in another photo was the same pet, while score margins did
not separate right from wrong. The review therefore marks per group its own
best match (`best`, or `mutual_best` when reciprocal) and at most two groups
that rank it best (`ranked_best_by_other`), all same species and from different
photos. They are hints for an explicit, undoable merge, never automatic
membership; the saved preview policy is unchanged. Aggregate numbers stay in
the ignored local receipt `.local/checks/animal-review-hints-20261215.json`;
one run's small sample is not a benchmark.

### Possible pets from the library's pattern, 2026-12-16

A finished run published a named animal with many sightings but no animal
connection. Pet ownership could only come from a photo-model interaction
between the animal and a person in the same photo; pets photographed on their
own, the usual case, never qualified, place recurrence was barred from "pet" on
purpose, and animal-only photos no longer get a share of the photo-model
sample.

`animal-pet-guess-1` (`household::guess_pet`, `animal_domain::possible_pets`)
now guesses from detections, reviewed groups and photo metadata only, for every
animal in the dossier's scope (named animals today):

- **Probably / Possibly your pet**: seen at the owner's home of that period
  (within 0.5 km of the routine home) or in photos with the owner on at least
  three days (two for an animal the user named) over at least 30 days; "probably"
  from 90 days. Long recurrence alone (four days over 180 days, not mostly
  away) gives only a rough guess.
- **Possibly <person>'s pet**: never at the owner's home and pictured with one
  other named person on at least two days and half of its days.
- **Recurring animal away from home**: long recurrence mostly at one place away
  from home, such as a relative's house.
- One sighting, a single outing (a zoo, a street animal) or trips only: no row.

Each is a relationship-style row in Animal connections with its basis (home
days, days with people, named by the user; publication adds photo and day
counts), worded as a guess the owner can reject. Several pets get one row each.
Photo-model associations, from sampled photos that also show an animal, keep
their own stricter path.

### Follow-up preprocessing audit, 2026-12-07

Read-only audit after the low-yield private-vector replay found no obvious channel,
normalization or output mismatch. The publisher's exact
[T-224 training notebook](https://github.com/WildlifeDatasets/wildlife-tools/blob/main/baselines/training/MegaDescriptor-T-224.ipynb)
and [inference notebook](https://github.com/WildlifeDatasets/wildlife-tools/blob/main/baselines/inference/MegaDescriptor-T-224.ipynb)
use ImageNet mean/std; inference uses square224 resizing, matching the prepared
export/native approach. A conflicting model-card example using mean/std0.5 and
scalar resizing is not evidence to change the pinned preprocessing. Saved
source/native parity on identical prepared RGB224 rasters has minimum
cosine0.999999935 and maximum component error2.38e-7. This is conversion parity,
not identity quality.

Full-source crop parity remains unverified: the 3000-pixel scout decode, tight
region/integer expansion, interpolation and color handling must be compared on
identical oriented/non-square crops. The existing eight-orientation smoke checks
geometry and zero detection; it does not close this empirical boundary. Do not
attribute every matching failure solely to model capacity before that comparison.

Two bounded later comparison candidates were identified from current primary
sources without downloading or running additional models during the active run:
[MegaDescriptor-T-CNN-288](https://huggingface.co/BVRA/MegaDescriptor-T-CNN-288),
revision`cada2715d0c4efd87146c93771c817ff36da6d63`, uses a446MB checkpoint under
CC-BY-NC-4.0 and reports EfficientNet-B3/12.2M parameters/1.6GMACs;288-pixel adapter
and artifact/config validation are required. [DINOv2 Small](https://huggingface.co/facebook/dinov2-small),
revision`150c8e7bb7cef2d30ec31b13a517af14840ee3f7`, supplies an88.2MB safetensors
artifact under Apache-2.0,21M parameters and384-dimensional generic features;
its processor resizes to256 then center-crops224. Neither local latency, memory
nor recurring-animal accuracy was measured here. Retain the current model until
controlled comparisons justify a replacement.

### Explicit animal display identity and source leaves, 2026-12-08

`animal-dossier-4` separates the participant's display identity from physical
matching membership. After analytical associations are computed, an explicit
saved merge may attach its remaining native detection cards to the existing
participant animal card. Each attached occurrence keeps its scene status and
embedding availability and carries a participant-link marker. A name alone does
not merge animals, and a rejected physical cannot-link or changed generation
cannot be bypassed by display folding. Membership revisions and model policies
are unchanged.

The card is the combined presentation; its typed animal entity retains the
physical membership subject and gains explicit correction and native-entity
dependencies. The native entities, their source evidence, and source buttons
remain addressable. Association predictions are computed before folding and
retain their original support; an unknown scene or unavailable embedding gains
neither physical validity nor household evidence through the display merge.
When all explicitly linked sightings are unresolved, a display entity can exist
without a physical membership revision or association prediction. The later
library-pattern pet guess (`animal-pet-guess-1`) is different: it runs after
folding and counts every sighting on the combined card, attached ones
included.

Source-backed geographic observations legitimately terminate at immutable asset
leaves. The animal proof closure now accepts such a leaf only when it exists in
the canonical source index, arrives through an Observed dependency, and belongs
to the referring evidence's root sources. Unknown/unrelated sources, estimates,
prediction edges, alias/entity edges to raw assets, and cycles remain invalid.
This fixes lost geographic support without changing independence requirements.

New occurrence fields are optional on old publications. False participant links
and absent embedding states are omitted on serialization, preserving the old
publication basis on decode and re-encode. Fictional regressions cover complete
source/entity graph validation, unchanged analytical support after folding,
guarded merges, provenance rejection, and old-wire snapshot fingerprints. No
saved run or immutable publication is migrated in place by these changes.

### Optional review after the preview, 2026-12-08

`animal-review-supplement-1` makes later cached detections available in People
without expanding the frozen preview allowance or changing its original groups.
Review reads may organize only previously unrepresented observations using a
validated membership from the frozen generation; missing, invalid or incompatible
membership falls back to detection rows. Existing saved groups are never expanded
or reclustered. All applicable cached cannot-links and native species/source-region
constraints apply. No model preparation, vector calculation or worker call occurs.

The supplemental list is a view until an explicit edit selects a group. Only those
selected additions are saved; undo restores the earlier saved groups and exposes
the supplemental rows again. Revision guards include visible detection geometry,
cached membership receipts and active animal naming inputs. Existing hidden source
members remain in stored merges. `total` and `embedded` retain their frozen-preview
meaning; optional `supplemental_observations` counts currently visible observations
outside that preview, including those subsequently edited.

The separate dossier name editor has been removed; animal names come only from
the review before Continue, and saved dossier rename events are no longer read.
Names remain display information, separate from physical identity membership and
analytical evidence.
