# Contributing

Start with [source setup](README.md#build-from-source). Use the pinned Rust
toolchain and Cargo/Swift lockfiles. Keep changes focused and describe the
resulting behavior, checks performed, and remaining limitations.

## Checks

Engine and tooling tests use fictional data and mock workers; they need neither
Xcode nor model weights. On Linux, install SQLite development libraries.

```sh
cargo fetch --locked
cargo fmt --all
sh scripts/check.sh
```

For desktop changes, also run:

```sh
xcrun swift-format format -i desktop/*.swift native/*.swift worker/Package.swift
sh scripts/check_desktop.sh
```

Native or dependency changes require an app build and the fictional smoke test:

```sh
ATLAS_DIAGNOSTIC_BUILD=1 sh scripts/build_app.sh
cargo build --offline --locked
python3 tests/native/smoke_pipeline.py
```

For a release build, prepare and supply the asset seeds as described in the
[release instructions](docs/releasing.md). Inference or MLX changes also require
single/batch parity with real model weights;
packaging changes require portable app verification. See
[release validation](docs/releasing.md#automated-and-hardware-checks).
[Evaluation](docs/evaluation.md) lists optional harnesses and benchmarks.

## Data and compatibility

Keep Takeout exports, databases, face crops, model weights, generated reports,
and measurements under ignored `.local/` storage or outside the checkout. Use
fictional or explicitly redistributable fixtures in tests. The repository check
inspects both working files and staged blobs for private artifacts and credentials.

Preserve saved JSON names, source IDs, workspace versions, and recovery behavior.
Sampling, retries, budgets, and report disclosure are behavior changes. Keep
regressions for interrupted runs, concurrent review, exclusions, and frozen samples.
Synthetic tests establish mechanics; independent model accuracy remains separate
[evaluation work](docs/evaluation.md).

Do not attach private photo-library content or credentials to public issues.
