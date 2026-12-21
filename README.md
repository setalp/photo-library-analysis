# Library Atlas

A local photo-library explorer for Apple Silicon Macs. Import Google Photos
Takeout ZIPs and explore an automatically generated, source-backed dossier about
you: named connections and animals, places, work, education, travel and dates.

Photos, names, and reports stay on your Mac. Setup downloads public dependencies
and model weights; analysis runs offline using local face detection, OCR, and
Gemma inference. An [optional AI dossier](#optional-ai-dossier) sends a filtered
text version of the report, never photos, to Google's Gemini with your own key,
only when you ask for it.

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

## Use

1. Launch Library Atlas. Required resources prepare automatically; the first
   launch downloads the local inference model. Later launches reuse verified files.
2. Choose a sample percentage, select **Start run**, and select your Takeout ZIPs.
3. After preparation, one **People and animals** checkpoint lets you name important
   people and pets, merge duplicate groups, and mark **This is me**. Leave other
   groups unnamed, then select **Continue analysis**. Continue needs exactly one
   person marked **This is me**. Only when the face scan found no face at all
   can you continue without one; the report then has no owner, and a new run
   with a larger sample is the way to include you. After Continue, people and
   pets can no longer be changed.
4. Analysis and dossier generation then continue automatically. The dossier is
   only for the person marked **This is me**; unnamed people and animals are
   excluded. Names select important connections, without asserting a relationship
   or pet ownership. Open **View report** to explore findings and sources. An open
   report window switches to the latest saved report by itself, once any open
   detail sheet closes. The report itself is read-only.

The time display starts with a labeled estimate for known image analysis and
updates from current-run timings. Archive preparation, your feedback time and
newly discovered follow-up work are outside that estimate.

Maps and animal analysis are automatic. Verified animal resources and initial map
coverage are included in the app. After import, new runs prepare additional public
map regions within saved download, storage and time limits, before image analysis.
Existing runs retain their saved model and resource selections. Each spatially resolved location has
its own automatically framed local map when regional coverage is available.
Rendering and place lookup remain offline. English labels are used. Downloading
map regions does reveal roughly where your photos were taken: the requests name
the public map areas around them (up to 24 areas per run, busiest first), never
photos, coordinates or names. Atlas can also reuse verified regions already
on this Mac without making extra network requests.
See [regional map preparation](docs/regional-map-preparation.md) for source pins,
coverage and resource limits. Missing coverage leaves the location and sources readable.

Native animal observations work during early scouting. The shared animal model
supports possible recurring identities and source-backed household associations.
Appearance matching without held-out validation remains provisional evidence;
physical presence, independent sightings, time and competing evidence still
constrain predictions. Findings show their uncertainty and sources. Missing
benchmark validation is not a switch that disables these findings. See
[animal/model decisions](docs/predictive-model-animal-decision.md).

Stopping preserves completed work. Reopening resumes interrupted work; an
explicitly stopped run waits until you resume it. Runs are stored under
`~/Library/Application Support/LibraryAtlas/Runs`.

### Optional AI dossier

When a run finishes with you marked as its owner, the app offers a longer dossier
written by Google's Gemini, which researches you and the people around you on the
web and tells your life as a story, followed by a quiz of 100 statements about you. It is off until you add your own Gemini API key, on a
Google project with billing enabled; the key is the only thing you enter. It stays
in your Keychain and is sent only to Google, in a request header. Each dossier
costs about $3–6, plus about $0.50 for each person researched (up to 40) and less
than $0.10 for each Google Maps request (up to 20): about $20–30 when 40 people are
researched. Each quiz costs about $1–4. Both are billed to that project, and the app
shows the estimate for your library before anything is sent. Nothing is sent until you press **Create my
dossier**, which shows the cost; **See what will be sent** shows the text word for
word first. What that text holds:

- **No photos.** No photo, face crop or thumbnail leaves your Mac.
- **Almost everything else, as written:** the names you gave people, children
  included, ID numbers, phone numbers, emails, addresses, usernames, links and
  every place, schools included, with its street and the names your offline maps
  have around it. The text opens with an overview: where and with whom each named
  person is pictured, your life year by year with your homes and workplaces in
  order, the years your photos do not place, the groups of people pictured
  together (a class, a team, a family), the camera and phone models your photos
  name, and every amount of money read in your photos. Then come your places, and
  your photos day by day: who is pictured on each day, so no one is placed on a
  trip or at an event from another day.
- **Hidden.** Bank and card numbers become labels such as `BANK-01` and
  `CARD-01`. They are found by their format, so one in an unusual format can slip
  through. People you left unnamed are not in the text at all.
- **Names and research.** You are called by your name in Photos, with its earlier
  versions and usernames commonly made from it, for the web research to try.
  Adults you named with a full name are researched too, their public profiles and
  social pages included: classmates and colleagues can settle a school or an
  employer, and your circles say something about you. Possible children are
  researched only lightly; everyone else is named but not researched. The dossier
  names no one you did not name in Library Atlas: a name read from your documents
  or screenshots counts only when it is yours or one you gave someone, and anyone
  else is described by what they were to you. Public figures may be named.
- **Partners.** Photos a partner or a shared album brought into your library are
  marked as someone else's, and trips seen only in your partner's photos are
  listed as theirs, with where your own camera was on those days.
- **People research first.** After Google Maps, up to 40 of those adults, those in
  most of your photos, are researched one by one, each in a request of its own
  that sends your name, theirs, the years and areas they appear in your photos,
  who they are pictured with, and the years your photos do not place. Gemini reads
  the answers before writing the dossier. **See what will be sent** shows each
  request.
- **Google Maps.** Before the dossier, Google Maps is asked which building is at
  up to 20 homes and workplaces, those with the most days: each of those requests
  sends that place's position (where your photos were taken on the most days), its
  dates and the names your offline map has around it. The dossier shows Google
  Maps' answers (a building and a runner-up) with their sources, and may repeat
  them in its own text.
- **Sensitive guesses** about your income, religion, politics, sexuality, health
  and ethnicity or caste are included, each with its reasoning. About anyone else,
  only your partner's and parents' work and income are estimated, for your
  household's finances; never anyone's address or contact details.
- **What Google keeps.** The app deletes each stored request as soon as its result
  is saved; one it could not delete then is tried again later. Otherwise Google
  keeps it for up to 55 days.
  Google keeps search requests for 30 days and a copy for abuse checks for 55
  days; these can't be deleted.
- **Limits.** Google's terms bar using other people's personal data without the
  consent the law requires, and this step sends other people's names, children's
  included, and researches named people.

The dossier and quiz are saved privately in the run's `cloud` folder.
**Delete AI dossier** removes them, the text that was sent and its private values
from your Mac. The local report is never changed.

Keep the previous app until its paused runs are finished: saved runs pin the
model and worker versions used to create them. Another version shows such a run,
including its people review, as unable to continue; reopening it with the
matching version continues it. A report made by another app
version is not rebuilt or opened; the report window asks you to start a new run.
Reports stay readable when original archives or models are unavailable.

## Development

See [Contributing](CONTRIBUTING.md) for checks and repository conventions,
[Architecture](docs/architecture.md) for the code layout,
[Workflow](docs/workflow.md) for CLI usage, and
[Releasing](docs/releasing.md) for packaging and validation.
The [implementation ledger](docs/predictive-dossier-progress.md) separates completed
engineering checks from the representative prediction-quality gates still open.

## Dependencies

| Dependency | Purpose and pins |
| --- | --- |
| MLX, MLX Swift LM, Hugging Face Transformers for Swift | Local inference; [Package.resolved](worker/Package.resolved). |
| OpenCV, YuNet, SFace | Face detection and recognition; [Package.swift](worker/Package.swift) and [faces.py](scripts/build/faces.py). |
| Gemma | Separately downloaded model; [manifest](contracts/development-model.json). |
| Tesseract, Leptonica, tessdata | English/Hindi OCR; [ocr.py](scripts/build/ocr.py). |
| GeoNames, Natural Earth | Offline locality lookup and map; [attribution](data/README.md). |
| OpenStreetMap regional data, Noto Sans | Prepared detailed local maps and English labels; [pack contract](contracts/map-pack-v1.md). |
| Rust crates | Engine dependencies; [Cargo.toml](Cargo.toml) and [Cargo.lock](Cargo.lock). |
| Google Gemini (optional) | The AI dossier and quiz, with your own key; [prompts](contracts/README.md). |

Dependencies retain their upstream terms. Build scripts collect dependency
notices into app bundles. This repository does not declare a project-wide license.
