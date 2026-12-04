# Evaluation

Automated tests check software behavior on fictional fixtures. They do not
establish model accuracy, face-identity accuracy, or timing on personal libraries.
The routine check commands are in [Contributing](../CONTRIBUTING.md).

## Native and model harnesses

Run these after building the relevant workers. Except for the grammar check,
Python harnesses describe their inputs with `--help`. Generated images,
workspaces, and measurements belong under `.local/` or outside the repository.

| Check | Harness and fixtures |
| --- | --- |
| Native import, OCR, recovery, selection | [smoke_pipeline.py](../tests/native/smoke_pipeline.py); generates fictional inputs and cleans up afterward. |
| Observation grammar | [check_observation_grammar.py](../tests/native/check_observation_grammar.py). |
| OCR crop agreement | [check_text_verification.py](../tests/native/check_text_verification.py), [OCRFixtures.swift](../tests/native/OCRFixtures.swift). |
| Document extraction | [check_document_holdout.py](../tests/native/check_document_holdout.py), [RenderDocumentHoldout.swift](../tests/native/RenderDocumentHoldout.swift), [expectations](../tests/fixtures/prelaunch-holdout-v1.json). |
| Source attribution | [check_attribution.py](../tests/native/check_attribution.py), [AttributionFixtures.swift](../tests/native/AttributionFixtures.swift). |
| Interrupted-run recovery | [check_completion_soak.py](../tests/native/check_completion_soak.py), [check_completion_artifacts.py](../tests/native/check_completion_artifacts.py). |
| Packaged inference and batch parity | [check_release.py](../tests/native/check_release.py), [check_batching.py](../tests/native/check_batching.py); see [release validation](releasing.md#automated-and-hardware-checks). |

Fixture audits require a declared, nonempty selection and count missing
observations as failures. The document audit reads current facts through the
engine from a temporary SQLite snapshot. Historical extraction jobs cannot
satisfy current expectations. Keep expected answers out of worker inputs.

Comparison regressions cover attribution, negation, uncertain wording, invalid
citations, and stale authored readings. Published comparison text must retain
its evidence wording. Test assembled relationship claims and readers, including
their low-confidence disclosure and competing explanations.

## Independent acceptance

Keep development and acceptance libraries separate by household or shared-album
origin. Set numerical thresholds, annotation counts, weighting, and uncertainty
methods before inspecting acceptance results. Freeze and hash prompts, schemas,
sampling policy, model configuration, and evaluation rules.

Have a second reviewer annotate a subset and adjudicate disagreements. Include
random sources, difficult cases, and photos outside the analysis sample to
separate sampling misses from extraction errors. Record failures and unresolved
cases. Repeated images help measure recovery and timing, but do not add
independent accuracy samples. Acceptance cases used to guide fixes become
development data for the next evaluation.

## Report latency

Run the opt-in synthetic benchmark in release mode:

```sh
cargo test --offline --locked --release --test report_performance -- --ignored --nocapture
```

The default uses 10,000 fictional metadata records, 300 observed photos, and 12
named people. Set `ATLAS_BENCH_ASSETS=50000` for a larger inventory. It measures
profile derivation, a participant correction, and publication; it excludes import
and inference. Record machine details and aggregate timings locally. These
numbers are not representative-library acceptance results.
