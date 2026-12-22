# Contributing

Start with [source setup](#build-from-source). Use the pinned Rust
toolchain and Cargo/Swift lockfiles. Keep changes focused and describe the
resulting behavior, checks performed, and remaining limitations.

## Build from source

Install full Xcode with **Swift 6.3+** and the Metal Toolchain, native ARM64 Rust,
Python 3.9+, CMake, and [uv](https://docs.astral.sh/uv/) (it runs the one-time
animal model conversion in a throwaway Python environment). Rust is pinned in `rust-toolchain.toml`. Xcode's build-host
requirements are newer than the app's runtime target; see the
[build notes](docs/workflow.md#build-notes) for toolchain selection.

From the repository root:

```sh
sh scripts/bootstrap.sh
sh scripts/build_app.sh
open ".local/Library Atlas.app"
```

Bootstrap prepares dependencies in ignored build directories, including the pinned
animal model. Every normal app build bundles that model and a map seed, so the
app can always start a fresh analysis; the first build downloads the small map
seed. See [release preparation](docs/releasing.md) for supplying other seeds.
CI sets `ATLAS_DIAGNOSTIC_BUILD=1` for bootstrap and build to skip these
resources; such an app cannot prepare a fresh analysis. Inference weights download
automatically on first launch and are reused afterward. For CLI development, use
`sh scripts/bootstrap.sh --with-model` to download them during setup.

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
sh scripts/build_app.sh
cargo build --offline --locked
python3 tests/native/smoke_pipeline.py
```

Bootstrap and the app build fetch and bundle the animal model and a map seed by
default; the one-time model conversion needs [uv](https://docs.astral.sh/uv/).
Set `ATLAS_DIAGNOSTIC_BUILD=1` for both commands to skip them when you only need
a build that compiles (such an app cannot start a fresh analysis). The bundled
animal model is licensed for non-commercial use; see the
[release instructions](docs/releasing.md) before distributing a build. Inference or MLX changes also require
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
