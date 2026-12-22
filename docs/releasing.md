# Releasing

Use the [source setup](../CONTRIBUTING.md#build-from-source) and
[build notes](workflow.md#build-notes) for prerequisites. The app targets Apple
Silicon M1+, 16 GB RAM, and macOS 15+. It uses ad hoc signing without Developer ID
or notarization. CI uploads review artifacts. To publish, bump the version in
`Cargo.toml` and `desktop/Info.plist`, merge, then run the manually triggered
[Release workflow](../.github/workflows/release.yml) on `main`: it builds the
asset-bundled app, checks it on macOS 15 and publishes a GitHub release tagged
`vVERSION`. It refuses a version that is already released.

GitHub's macOS runners are often short: a job can wait 15 minutes and be dropped
("not acquired by Runner … even after multiple attempts"), or lose its runner
mid-job. The [Retry lost runners](../.github/workflows/retry-lost-runners.yml)
workflow re-runs the failed jobs of Checks, App build and Release when every
failure is one of these, for up to three attempts. Any other failure is left for
a person.

## Produce local artifacts

```sh
sh scripts/bootstrap.sh
sh scripts/check.sh
sh scripts/check_desktop.sh
sh scripts/build_app.sh
python3 scripts/build/verify_app.py ".local/Library Atlas.app"
sh scripts/package_app.sh
```

Every normal build bundles prepared animal/map resources so the app can install
them automatically. `scripts/build/default_assets.py` prepares the defaults:
bootstrap downloads the pinned MegaDescriptor-T-224 weight and converts it to
Core ML with the pinned toolchain (through `uv`, or the current Python if it
already has those exact versions); the build then has the engine produce one
fixed public map grid cell (`prepare-regional-pack`, central Mumbai) from the
immutable regional source and writes the verified seeds to
`.local/analysis-seeds`. Finished inputs and seeds are reused. Core ML
conversion is not byte-reproducible, so the engine gives any body-crop
conversion of the pinned weight its built-in provisional matching policy. Runs
prepare map regions around the library's own photos themselves; the seed cell
only guarantees a working map setup.

To bundle other seeds, set `ATLAS_PREPARED_ASSETS` to a seed directory created
from pinned local inputs:

```sh
python3 scripts/build/analysis_assets.py prepare \
  --animal-manifest /path/to/prepared-animal/manifest.json \
  --map-pack /path/to/prepared-region --output /path/to/verified/seeds \
  --engine target/release/library-atlas
```

The builder validates file inventories, hashes, notices and actual engine installation.
The catalog contains no developer paths or private-library data. The current
animal asset is CC-BY-NC-4.0: local review inclusion does not authorize unrestricted
commercial distribution. Regional pack/font attributions are retained.
`ATLAS_DIAGNOSTIC_BUILD=1` (for bootstrap and build) explicitly builds an app without these assets;
Pull request CI uses and labels that route as diagnostic, not a complete end-user
distribution. On `main` and on manual trigger, the `bundled` job also builds the app
with these assets and checks that they are bundled. `verify_app.py` rejects any
binary built for a macOS newer than 15; the Release workflow also launches the
packaged app on a macOS 15 runner before it publishes.
The main inference weights are downloaded automatically on first launch.
The default output is
`.local/dist/Library-Atlas-VERSION-macOS-arm64.dmg`, with matching `.sha256` and
`.manifest.json` files. Use `--format zip` for ZIP, or
`--output .local/dist/candidate-2` to select another output directory. Existing
output filenames are not overwritten.

The packager mounts or extracts the final archive and verifies it. The portable
verifier checks signatures, file hashes, executable flags, deployment targets,
library paths, engine/worker manifests, and model pins without the build checkout.
Main inference weights and developer-specific paths must not be bundled.
Prepared animal/map seeds are verified under `Contents/Resources/AnalysisAssets`,
including their notices. Other dependency notices are collected under
`Contents/Resources/ThirdPartyLicenses`.

Do not modify or re-sign a packaged candidate. Rebuild and package again after
changes. Checksums identify the tested bytes; an ad hoc signature does not
identify a verified developer.

## Automated and hardware checks

[Checks CI](../.github/workflows/checks.yml) runs engine/tooling and desktop tests.
[App-build CI](../.github/workflows/app-build.yml) builds with Xcode 26.6, exercises
fictional native OCR, packages the app, and tests installation on macOS 15 without
a model. Those checks do not establish real inference support on a 16 GB Mac.

Run the packaged workers on hardware with Metal access and the pinned model:

```sh
python3 tests/native/check_release.py \
  --app ".local/Library Atlas.app" --model /path/to/pinned/model \
  --analysis-assets "$HOME/Library/Application Support/LibraryAtlas"
```

The harness relocates the app, checks single/batch greedy token parity and cache
mechanics, then exercises a fictional run with stop/resume. It covers unequal
prompt lengths, early row completion, cache wraparound, rows that finish before
the next row's position, independent image prefills, and shared-prefix caching
and grammar fast-forward against full prefill and one-token decoding. For focused inference checks:

```sh
python3 tests/native/check_batching.py --worker .local/bin/AtlasInference --cache-only
python3 tests/native/check_batching.py --worker .local/bin/AtlasInference --model /path/to/pinned/model
```

For an actual native animal preview and durable name/undo/reopen check, pass one
already-authorized local animal engineering image to
`tests/native/check_animal_feedback.py` with `--app`, `--model`,
`--analysis-assets`, `--image` and `--output`. The temporary source/run is deleted;
only non-photo measurements are retained. This does not estimate identity accuracy.

The cache-only check uses synthetic CPU arrays without model weights, but MLX
still needs host access to Metal initialization. Record harness output, archive
checksum, hardware, memory, OS, and toolchain with each release.

The release harness requires a terminal `complete` state: a saved
report with analysis gaps is recorded as a failed acceptance result. Use
`--output PATH` to preserve its measurements and fictional job diagnostics.
It exercises the desktop's people/pets checkpoint, including zero-GPS regional
preparation and no source inference before Continue. When the face scan finds
no face (`pilot-status` reports `no_faces_found`), it continues with no owner
and expects a report that says so. Current
artifacts, measured checks and unmet empirical gates are recorded in
[predictive release readiness](predictive-release-readiness.md).

## Clean-machine acceptance

Test the final downloaded DMG/ZIP on an **M1, 16 GB, macOS 15** Mac without the
source checkout, developer tools, or a cached model. Repeat basic launch and
analysis on a newer Apple Silicon Mac.

1. Download through a browser and verify the checksum with
   `shasum -a 256 -c Library-Atlas-VERSION-macOS-arm64.sha256`.
2. Install in Applications and launch. Follow the README's
   [per-app opening instructions](../README.md#2-install) if macOS blocks it.
3. Check model download, cancellation, retry, file verification, and reuse after
   quitting/relaunching. Partial downloads must not count as installed. Model
   download and bundled animal/map installation must begin automatically, with
   no setup controls or folder pickers. Missing/corrupt shared assets must restore
   from verified same-generation bundle resources before a fresh run can start;
   valid generations and frozen run selections remain unchanged.
4. Import fictional Takeout ZIPs and verify automatic regional preparation after
   import, bounded download/storage/time accounting, and reuse without another
   download. Stop during preparation and reopen; a completed selection must persist
   without advancing past Stop. Include a no-GPS case that makes no map download.
   Verify the combined people/animal checkpoint
   appears before full image/text analysis. Name/merge people and pets, mark yourself,
   or leave groups unnamed; Continue once. Verify analysis then runs automatically,
   and open its saved dossier. Stop/resume and verify completed work is retained.
   Check labeled early/measured image estimates and feedback waiting. Verify that
   people and pet edits after Continue are refused.
   Test an external-volume ZIP when available.
5. Disconnect the network after regional preparation and repeat analysis. Bundled
   workers and prepared resources must work without developer directories.
6. Record results and publish the exact tested archive, without rebuilding it.

## Publish and upgrade

Create a draft GitHub Release for the tested source revision, attach the archive,
checksum, and manifest, and state the hardware tested and remaining limitations.
Publish manually after validation; the scripts do not upload releases.

Stop analysis and quit before replacing the app. Keep the previous app until its
paused runs finish: runs pin worker/model bytes and can reject a newer build.
Do not remove those pins to force an upgrade. Models and runs remain in Application
Support when the app is replaced. There is no automatic updater.

For a full local candidate, the opt-in Swift integration check
`tests/desktop/check_automatic_preparation.swift` exercises its actual packaged
engine and seeds in an empty temporary support directory. It checks automatic
first installation, cached reuse, same-generation repair and absence of a run;
pass the app path and a measurement JSON destination to its compiled executable.
It never runs inference or opens a private library. The ordinary desktop suite
uses fictional resources and includes bounded map retry and cancellation checks.
