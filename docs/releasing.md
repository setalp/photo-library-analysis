# Releasing

Use the [source setup](../README.md#build-from-source) and
[build notes](workflow.md#build-notes) for prerequisites. The app targets Apple
Silicon M1+, 16 GB RAM, and macOS 15+. It uses ad hoc signing without Developer ID
or notarization. CI uploads review artifacts; public releases are manual.

## Produce local artifacts

```sh
sh scripts/bootstrap.sh
sh scripts/check.sh
sh scripts/check_desktop.sh
sh scripts/build_app.sh
python3 scripts/build/verify_app.py ".local/Library Atlas.app"
sh scripts/package_app.sh
```

No model weights are needed to build or package. The default output is
`.local/dist/Library-Atlas-VERSION-macOS-arm64.dmg`, with matching `.sha256` and
`.manifest.json` files. Use `--format zip` for ZIP, or
`--output .local/dist/candidate-2` to select another output directory. Existing
output filenames are not overwritten.

The packager mounts or extracts the final archive and verifies it. The portable
verifier checks signatures, file hashes, executable flags, deployment targets,
library paths, engine/worker manifests, and model pins without the build checkout.
Model weights and developer-specific paths must not be bundled. Dependency
notices are collected under `Contents/Resources/ThirdPartyLicenses`.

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
  --app ".local/Library Atlas.app" --model /path/to/pinned/model
```

The harness relocates the app, checks single/batch greedy token parity and cache
mechanics, then exercises a fictional run with stop/resume. It covers unequal
prompt lengths, early row completion, cache wraparound, separate decoding groups,
and independent image prefills. For focused inference checks:

```sh
python3 tests/native/check_batching.py --worker .local/bin/AtlasInference --cache-only
python3 tests/native/check_batching.py --worker .local/bin/AtlasInference --model /path/to/pinned/model
```

The cache-only check uses synthetic CPU arrays without model weights, but MLX
still needs host access to Metal initialization. Record harness output, archive
checksum, hardware, memory, OS, and toolchain with each release.

## Clean-machine acceptance

Test the final downloaded DMG/ZIP on an **M1, 16 GB, macOS 15** Mac without the
source checkout, developer tools, or a cached model. Repeat basic launch and
analysis on a newer Apple Silicon Mac.

1. Download through a browser and verify the checksum with
   `shasum -a 256 -c Library-Atlas-VERSION-macOS-arm64.sha256`.
2. Install in Applications and launch. Follow the README's
   [per-app opening instructions](../README.md#install) if macOS blocks it.
3. Check model download, cancellation, retry, file verification, and reuse after
   quitting/relaunching. Partial downloads must not count as installed.
4. Import fictional Takeout ZIPs, finish face review, run inference, and open the
   report. Stop/resume during analysis and verify completed work is retained.
   Test an external-volume ZIP when available.
5. Disconnect the network after setup and repeat analysis. Bundled workers and
   resources must work without developer directories.
6. Record results and publish the exact tested archive, without rebuilding it.

## Publish and upgrade

Create a draft GitHub Release for the tested source revision, attach the archive,
checksum, and manifest, and state the hardware tested and remaining limitations.
Publish manually after validation; the scripts do not upload releases.

Stop analysis and quit before replacing the app. Keep the previous app until its
paused runs finish: runs pin worker/model bytes and can reject a newer build.
Do not remove those pins to force an upgrade. Models and runs remain in Application
Support when the app is replaced. There is no automatic updater.
