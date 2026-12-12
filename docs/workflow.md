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
  --analysis-assets /path/to/shared-root \
  /path/to/takeout-001.zip /path/to/takeout-002.zip
```

Repeat without ZIP arguments to resume, keeping the same sample percentage and
worker/model paths. A fresh run requires `--analysis-assets` and creates policy
`atlas-feedback-dossier-4`, the only run policy:
bounded regional preparation after import, native people/animal preparation, one
combined naming/merging/This-is-me checkpoint, then full image/text analysis and
dossier publication after `--finish-identity-review`. Empty names are permitted
for the owner and unimportant groups. The versioned `owner-named-dossier-v1`
derived scope requires one person marked **This is me** and includes only named
counterparties. It does not infer an owner from frequency. Unnamed groups remain
available in People for naming and merging but do not generate dossier questions,
comparisons or follow-up work. Named animals appear neutrally; names do not prove
ownership. Specific relationship roles use attributable statements or a local
model comparison of face-bound appearances, directed interactions and independent
photo episodes. The model compares family, both parent directions, partners and
friends; visual predictions remain labeled “Possible.” A bounded automatic pass
checks selected shared photos for missing cues such as approximate life stage.
Source observations never assert the relationship themselves. Shared
settings alone produce observations, not friendship, partnership or household roles.

Person/animal feedback and undo save promptly and mark an existing dossier for
refresh. The report window regenerates it from saved evidence in the background,
without rerunning inference. A scope change creates a new publication; all older readers,
models, memberships, successful jobs and frozen budgets remain preserved.
Animal previews use a separately persisted, bounded native preparation allowance;
user matches do not invent physical sightings or household relationships.

Workspaces saved by older run policies cannot be resumed; their saved reports
stay readable. Only explicit Continue records review confirmation. Status includes `remaining_estimate_kind` and `estimate_basis`: an
initial known-image estimate becomes measured after current-run observations, and
feedback waiting never has a countdown.

| Command | Purpose |
| --- | --- |
| `pilot-status` | Inspect saved phase, outcomes, and remaining work. |
| `published-dossier`, `publication-status` | Read an immutable dossier or its lightweight current pointer without inference. |
| `publication-evidence`, `publication-source-evidence`, `extract-publication-source` | Resolve saved claims, animal/place sources and verified originals. |
| `dossier-edit-context`, `review-dossier`, `reconcile-dossier` | Optional conflict-checked editing and refresh under remaining allowances. |
| `import-map-pack`, `prepare-publication-maps`, `map-work-status` | Explicit local map preparation and independent resumable rendering. |
| `prepare-animal-model`, `animal-model-status`, `run-animal-model` | Prepare and resume a local animal identity provider. |
| `people`, `suggest-people`, `feedback`, `undo` | Inspect and edit person identity review. |
| `animal-review`, `animal-feedback --json` | Read preliminary animal groups; name, merge or undo with an expected revision. |
| `inspect`, `evidence`, `exclude` | Inspect source evidence or change exclusions. |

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

The source run must be complete and the destination must not exist. Identity
review is optional in new runs. Use the app's ZIP picker for removable volumes.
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

## Automatic resource preparation and developer commands

The desktop automatically downloads/verifies inference weights and restores missing
animal/map resources from its verified app bundle before creating a workspace.
There are no setup controls or asset folder pickers in the app. Valid shared files
are reused, and failed preparation offers a retry. These workspace-independent
commands remain available for developer preparation and diagnostics:

```sh
target/release/library-atlas install-analysis-assets \
  --animal-manifest /path/to/prepared-animal/manifest.json \
  --map-pack /path/to/prepared-region
target/release/library-atlas analysis-assets-status
```

The default root is `~/Library/Application Support/LibraryAtlas`; `--root` selects
an isolated preparation root. Installation checks inventories and hashes, retains immutable
model generations, and selects a versioned provisional policy for the supported
MegaDescriptor-T-224 body model: the reference generation, or any local Core ML
conversion of the same pinned weight. No separate experimental-feature opt-in or
policy file is needed for it. Other models require an explicit matching policy. Prepared regional packs provide local coverage; the app does not
download the whole planet.

For a fresh CLI run, add `--analysis-assets /path/to/shared-root` to `run-pilot`
alongside the archive paths and ordinary worker/model arguments. The desktop
supplies this automatically.
The versioned regional stage runs after import and before scouting. It selects
fixed public grid cells locally, prepares pinned data within durable limits, and
continues with explicit gaps if coverage cannot be prepared. No photo coordinates
or identity information are sent in map requests. The run freezes its animal configuration and records
initial map manifests; resume omits this flag and never follows a later global
animal selection. Existing CLI workflows and saved reports remain compatible.
Explicit map-only recovery can add or relocate regional packs without changing
analytical model inputs or repeating inference.

For an existing dossier, `prepare-publication-maps --prepare-regions` prepares
additional coverage under a separate persistent asset allowance. It reuses the
existing render allowance; do not add `--new-allowance` unless deliberately granting
more render time. Ordinary publication loads and edits never adopt unrelated global
packs. See [regional preparation](regional-map-preparation.md) for exact limits,
cache behavior and the public source pin.

Missing benchmark acceptance does not disable animal predictions: independent
physical sightings can support explicitly uncertain recurring-animal and household
suggestions. Corrections remain optional. Identity accuracy is unmeasured on
representative animals; the shared setup policy is an engineering default.

Normal app builds always include a verified `analysis-asset-seeds-1` catalog:
the default one from `scripts/build/default_assets.py`, or another prepared by
`scripts/build/analysis_assets.py` and supplied as `ATLAS_PREPARED_ASSETS`. The
catalog and all declared model/map/font files are included in the app, with
upstream provenance and license notices. The current model asset restricts
commercial distribution; this remains a local noncommercial review build.
Inference weights remain a separate automatic pinned download. An explicitly
marked diagnostic build can omit these seeds and cannot prepare a fresh analysis
on a Mac lacking shared assets. See [releasing](releasing.md).

Known damaged same-generation assets are replaced only after a complete verified
staging copy, using an atomic directory exchange. The displaced damaged files
remain in managed quarantine. Valid assets are reused without replacement. An
unknown damaged custom region may need its original seed; it is preserved rather
than deleted or replaced with unrelated data.

People feedback includes pets in the same searchable collection. Naming, merging
and marking a person as “This is me” use type-specific editors; people cannot be
merged with animals, and different animal species cannot be merged. Undo exposes
separate person/animal actions. Pet merge drafts retain an existing name unless
the user explicitly edits or clears it; failed edits can reload current groups
without closing the draft.

New animal previews freeze `animal-preview-candidates-2`. Their automatic groups
are appearance candidates; up to eight suggested groups help the user find other
sightings. `animal-review-1` adds optional `grouping_basis` and `suggested_groups`
fields. Appearance scores are ranking values, not identity probabilities or
ownership evidence. Ready reviews from older builds keep their IDs/revisions and
saved edits. See the animal decision record for the limited measured improvement.
