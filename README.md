# Library Atlas

A local photo-library explorer for Apple Silicon Macs. Import Google Photos
Takeout ZIPs, review recurring people, and explore a cited profile of the places,
activities, and occasions in your library.

Photos, names, and reports stay on your Mac. Setup downloads public dependencies
and model weights; analysis runs offline using local face detection, OCR, and
Gemma inference.

This is an [Ente toy](https://github.com/ente-toys). Findings can be incomplete or
wrong. Check the cited photos and reported uncertainty before relying on an
interpretation.

## Requirements

- Apple Silicon M1 or newer, **16 GB memory minimum**, and **macOS 15 or later**.
- Space for a **6.77 GB model download**, plus your analysis workspaces.
- Google Photos Takeout exports in ZIP format; select all parts of the export.

These are runtime targets; see [release validation](docs/releasing.md) for the
checks required before a release claims support for that hardware.

## Install

When release downloads are available, get the macOS ARM64 DMG or ZIP and its
checksum from this repository's Releases page. Open the DMG and drag **Library
Atlas** into **Applications**, or extract the ZIP and move the app there.
Xcode, Rust, and Python are not needed to run the downloaded app.

Downloads are ad hoc signed and are **not notarized by Apple**. If macOS blocks
an app you trust, attempt to open it, then use **System Settings → Privacy &
Security → Open Anyway**. See [Apple's instructions](https://support.apple.com/en-us/102445).

### Build from source

Install full Xcode with **Swift 6.3+** and the Metal Toolchain, native ARM64 Rust,
Python 3.9+, and CMake. Rust is pinned in `rust-toolchain.toml`. Xcode's build-host
requirements are newer than the app's runtime target; see the
[build notes](docs/workflow.md#build-notes) for toolchain selection.

From the repository root:

```sh
sh scripts/bootstrap.sh
sh scripts/build_app.sh
open ".local/Library Atlas.app"
```

Bootstrap prepares dependencies in ignored build directories. Model weights are
installed separately on first launch. For CLI development, use
`sh scripts/bootstrap.sh --with-model` to download them during setup.

## Use

1. Launch Library Atlas and complete the model download and verification.
2. Choose a sample percentage, select **Start run**, and select your Takeout ZIPs.
3. At the face-review checkpoint, name people, mark yourself, and correct groups.
   Select **Feedback completed** to continue analysis.
4. Open **View report** to explore findings and their source photos. You can
   correct names and exclude sources from the analysis.

Stopping preserves completed work. Reopening resumes interrupted work; an
explicitly stopped run waits until you resume it. Runs are stored under
`~/Library/Application Support/LibraryAtlas/Runs`.

Keep the previous app until its paused runs are finished: saved runs pin the
model and worker versions used to create them.

## Development

See [Contributing](CONTRIBUTING.md) for checks and repository conventions,
[Architecture](docs/architecture.md) for the code layout,
[Workflow](docs/workflow.md) for CLI usage, and
[Releasing](docs/releasing.md) for packaging and validation.

## Dependencies

| Dependency | Purpose and pins |
| --- | --- |
| MLX, MLX Swift LM, Hugging Face Transformers for Swift | Local inference; [Package.resolved](worker/Package.resolved). |
| OpenCV, YuNet, SFace | Face detection and recognition; [Package.swift](worker/Package.swift) and [faces.py](scripts/build/faces.py). |
| Gemma | Separately downloaded model; [manifest](contracts/development-model.json). |
| Tesseract, Leptonica, tessdata | English/Hindi OCR; [ocr.py](scripts/build/ocr.py). |
| GeoNames, Natural Earth | Offline locality lookup and map; [attribution](data/README.md). |
| Rust crates | Engine dependencies; [Cargo.toml](Cargo.toml) and [Cargo.lock](Cargo.lock). |

Dependencies retain their upstream terms. Build scripts collect dependency
notices into app bundles. This repository does not declare a project-wide license.
