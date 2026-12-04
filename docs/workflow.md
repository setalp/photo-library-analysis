# Developer workflow

For installation and everyday use, see the [README](../README.md). Run the
commands below from the repository root. Keep development workspaces under
`.local/` or outside the checkout.

## Build notes

Source builds need full Xcode with Swift 6.3+ and Metal, native ARM64 Rust,
Python 3.9+, and CMake. CI uses Xcode 26.6 on `macos-26`; that Xcode requires a
macOS 26.2+ build host. The app's runtime target remains macOS 15. Select Xcode
through `DEVELOPER_DIR` or `xcode-select`; consult
[Apple's requirements](https://developer.apple.com/xcode/system-requirements).
If Metal is missing, install it in Xcode's Components settings or run
`xcodebuild -downloadComponent MetalToolchain`.

Use `sh scripts/build_app.sh --desktop-only` for UI changes after an initial full
build. Rust changes also need `cargo build --release --offline --locked` first.
Worker, dependency, or build-helper changes require the full build. The scripts
reject stale engines and workers before packaging.

`python3 scripts/build/faces.py --check` verifies installed face models without
downloading. Workers and resources live in `.local/bin/`; Xcode products, model
downloads, and other generated files stay in ignored build directories.
`ATLAS_MODEL_DIR` can select an existing verified model when launching the app
executable directly. Native Vision and Xcode macro plugins need a normal macOS
session; a restricted sandbox may block them.

## CLI

The CLI is also used by the desktop app. Inspect its commands with
`target/release/library-atlas --help`. Start a scripted run with:

```sh
target/release/library-atlas --work .local/my-run run-pilot \
  --native-worker .local/bin/AtlasNative \
  --inference-worker .local/bin/AtlasInference --model /path/to/pinned/model \
  /path/to/takeout-001.zip /path/to/takeout-002.zip
```

Repeat without ZIP arguments to resume, keeping the same sample percentage and
worker/model paths. At the review checkpoint, finish identity edits, then add
`--finish-face-review` to continue. Confirmation is saved before analysis begins.

| Command | Purpose |
| --- | --- |
| `pilot-status` | Inspect saved phase, outcomes, and remaining work. |
| `people`, `suggest-people`, `feedback`, `undo` | Inspect and edit identity review. |
| `inspect`, `evidence`, `exclude` | Inspect source evidence or change exclusions. |
| `connected-profile` | Derive current claims. |
| `published-profile` | Read a saved visual publication and its Markdown; use `--publication-id` for an older one. |
| `export-connected-profile` | Publish a new local report revision. |
| `preview-context-discovery`, `discover-context` | Inspect or resume bounded follow-up. |

One pipeline job owns the workspace lock; snapshot reads and short review edits
can run alongside it. Low-level commands support diagnostics and manually staged
runs. They retain the same saved budgets and worker/model checks.

## Desktop development

Generate a fictional workspace after building the app:

```sh
python3 tests/native/prepare_demo.py
open ".local/Library Atlas.app" --args --workspace "$PWD/.local/desktop-demo"
```

To start a new sample from a completed run's selected archives:

```sh
open -n '.local/Library Atlas.app' --args \
  --start-pilot-from '/path/to/completed/run' \
  --workspace '/path/to/new/run' --pilot-percent 2
```

The source run must be complete and the destination must not exist. Identities
need a new review. Use the app's ZIP picker for access to removable volumes.
Keep an original app build to resume runs that pin its worker bytes.

## Optional place names

A workspace may contain `place-names.geojson`, a GeoJSON `FeatureCollection`
with `name` and `kind` properties. Supported kinds are `street` (`LineString`),
`neighborhood` (`Polygon`), `campus` and `complex` (`Point` or `Polygon`), and
`landmark` (`Point`). Coordinates are longitude, latitude. These features name
geometry; source evidence still determines a place's role.

See [Contributing](../CONTRIBUTING.md) for required checks,
[Evaluation](evaluation.md) for optional harnesses, and [Releasing](releasing.md)
for packaging and hardware validation.
