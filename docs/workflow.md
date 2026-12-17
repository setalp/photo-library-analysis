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
photo episodes. The model compares partners, both parent directions, siblings,
relatives, friends and colleagues; visual predictions remain labeled “Possible.” The
automatic pass that checked selected shared photos for cues such as approximate
life stage is off in this build (`RELATIONSHIP_SCENES`); observations saved by
earlier runs are still read. Source observations never assert the relationship themselves. Shared
settings alone produce observations, not friendship, partnership or household roles.
When no role is settled, a rule guess uses counts over every scanned photo:
the person pictured with the owner most in their years together, often just
the two, is a likely partner (one per period, so earlier and later partners
are each found). Without an age reading of similar age there is no partner
guess (the counts fit a child or a parent too), and a pair-photo "couple"
reading never counts when either person looks a child or teen. It is likely
only with days at the owner's home or trips just the two of them; on counts
alone a sibling or best friend fits too, so it stays a rough guess; someone often pictured just with the likely parent is a likely second
parent; a recurring group photographed together in a few years is colleagues or
classmates, by the owner's age then (from a document birth date); people pictured
mostly with the owner's family are likely relatives. The reader sees the counts
behind each guess.

Person and animal feedback and undo are accepted only while the run waits at the
review. `feedback`, `undo` and `animal-feedback` are refused with `review_closed`
once Continue is confirmed. Continue (`run-pilot --finish-face-review`) is
refused unless exactly one person is marked “This is me”: without it no report
is produced. Only a run whose completed face scan found no face at all (hidden
groups still count as faces found) continues without an owner: `pilot-status`
reports `no_faces_found`, the app asks first, and the report says to start a
new run with a larger sample. Animal previews use a separately persisted, bounded native
preparation allowance; user matches do not invent physical sightings or
household relationships.

Workspaces saved by older run policies cannot be resumed. A report made by
another app version is neither rebuilt nor deleted: `publication-status`
reports `current_version: false`, opening it fails with `other_version`, and
the app asks for a new run. Only explicit Continue records review confirmation. Status includes `remaining_estimate_kind` and `estimate_basis`: an
initial known-image estimate becomes measured after current-run observations, and
feedback waiting never has a countdown. Before the sample is frozen, the image
count is the expected focused sample: owner-with-named photos (at most a third
of the share and at most 84, the most the pair tiers for the first thirty named
people take) plus a twentieth of the share, never less than a third of the
share up to 84. Once Continue is confirmed and no named person shares photos
with the owner, the sample is not focused and the whole share counts. A focused
sample skips the preview: preview images count when the run saved a preview
selection, or, without one, when the sample will not be focused. While the on-device scan runs
(`scan_and_images`), its remaining photos are added at about 0.25 s each, or at
the run's own recent scan pace. Queued document requests are added at about
30 s each, or at the run's own pace. Once image analysis is over, `report` is an
upper bound for the report's model work: the text jobs and follow-up photos the
frozen allowance still permits, each part capped by its remaining time
allowance. Archive import and maps are not estimated.

### Reading progress and elapsed time

The desktop shows the activity and its own counter. Import counts photos and
metadata entries. The saved import outcome lists skipped, reused and failed
entries separately. The scan counts face, text and pet checks, so one photo
can contribute several checks. A retry counts as another attempt on the same
check. The saved scan summary keeps the first pass's reuse and failure counts,
the number of retry attempts and the final failures. Pair checks count saved
answers and attempted pairs. A stopped pass leaves unattempted pairs outside
the completed count.

Stage outcomes record `wall_seconds` for the work measured in that stage.
The status field `checkpoint_seconds` sums the saved timings. It excludes
human review, pauses and work that has yet to reach a checkpoint.
For a new run's forecast, Atlas uses completed visual work recorded across
all sessions of matching runs. It excludes native checks, interrupted time
reservations and observations reused from previews.
Observation also records `charged_seconds` for the shared time allowance,
which can include native work from before review. The document stages read
the same saved jobs. Their `rule_only` and `model_completed` counts partition
the successful chunks in each snapshot. Use the latest snapshot for totals.
Cached passes report their reuse counts. Follow-up progress counts photos,
and skipping profile writing for too few findings counts as zero failures.
Completing a text pass leaves the report in progress through writing, map
preparation and final verification.

| Command | Purpose |
| --- | --- |
| `pilot-status` | Inspect saved phase, outcomes, and remaining work. |
| `published-dossier`, `publication-status` | Read the latest dossier, or its ID and whether this app version can open it, without inference. |
| `publication-evidence`, `publication-source-evidence`, `extract-publication-source` | Resolve saved claims, animal/place sources and verified originals. |
| `import-map-pack`, `prepare-publication-maps`, `map-work-status` | Explicit local map preparation and independent resumable rendering. |
| `prepare-animal-model`, `animal-model-status`, `run-animal-model` | Prepare and resume a local animal identity provider. |
| `people`, `suggest-people`, `feedback`, `undo` | Inspect person groups; edit them only before Continue. |
| `animal-review`, `animal-feedback --json` | Read preliminary animal groups; before Continue, name, merge or undo with an expected revision. |
| `inspect`, `evidence` | Inspect source evidence. |

One pipeline job owns the workspace lock; snapshot reads can run alongside it. Low-level commands support diagnostics and manually staged
runs. They retain the same saved budgets and worker/model checks.

### Slow and throttled machines

A fanless Mac slows down over a long run. Model request deadlines follow the
measured speed: three times the slowest of the last five completed image
requests, between 240 s and 960 s (`visual::paced_deadline`). Pair scenes and
other model jobs scale their allowances the same way.
When a request still stops the worker, observation replaces the worker in
place and continues; after repeated stops it pauses to let the machine cool
(2, 4, 6 minutes) and hands back to the controller at the fifth stop in a row
without a finished photo. Photos of the owner with named people are
observed first, then other named people, so a cut never falls on the
relationship evidence first. The status reports `machine_slowed` when recent
requests take 1.5 times as long as the run's first ones (the app shows a
notice) and `unobserved_photos` when a finished run skipped selected photos.
Progress lines are written at most four times a second per stage.

### Languages and countries

Nothing assumes one country. Document labels are recognised in English, Hindi
and about a dozen more languages (Spanish, Portuguese, French, Italian, Dutch,
German, Turkish, Indonesian, Russian, Arabic, Chinese, Japanese, Korean), as are
document file and album names. Identity cards from any country are recognised
by their own wording, or by a state header with a birth date and sex line, and
holder names are read in any script. Numeric dates are read in the order of the
country where the document was photographed (month first in the United States
and a few others, day first elsewhere), falling back to the library's usual
country; written months in common languages and `年月日` dates are understood.
Relationship sentences in documents ("Ana é irmã de João", "Anna und Jan sind
Geschwister") are read in the same languages, never from a denial, question or
hearsay. Maps for the library's own places are downloaded during the run from a
worldwide grid; the one bundled map cell only checks that map setup works.
Home and work timing uses the place's own weekend. A shared family name is never
treated as a sign of kinship.

### Photo selection

The on-device face and text scan is separate from the model sample and much
wider. Faces: ten times the sample size you choose, at least 5,000 photos (or
half the library, if that is smaller) and at most 20,000. A 1% sample scans
faces on a tenth of the library, a 5% sample on half of it. Text: 5% of the
library up to about 40,000 photos, then growing with the square root of the
library size, at most 7,000 scans, or twice the sample if that is more. At
about 0.2 s a photo this is minutes for most libraries and at most about 70
minutes for the largest, and gives real counts of who appears with whom across
years.
Animals: the first tranche checks twice the sample; the second checks every
photo of the face scan, since animal detection rides on the same on-device
request and pets appear in far fewer photos than people. It also checks
photos from the dates where the first tranche saw an animal (same event first,
at most six new photos a date, skipping near-duplicates), up to one in twenty
more photos than the face scan, so one pet gets several sightings to review.

The model sample is chosen for what it can show. Measured on a real run, only
photos of the owner with named people changed the dossier, so as soon as
anyone named shares photos with the owner the sample is focused: each named person's best photos with the owner, by rank in photos
shared with the owner: four each for the first twelve, two each for the next
eighteen and one for everyone after (all of them for someone with fewer; a
photo with two named people side by side counts for both), plus
a twentieth of the share for dated occasions, no
place-period or animal photos (places come from GPS routines and animal cards
from detection and review), no preview and no random reserve. A focused sample
is never smaller than a third of the share, up to 84 photos, so one named
person does not cut it to a handful and the next percentage never jumps to a
full sample. A library where no one is named keeps the full share and a 5%
random reserve. Expanding a sample later adds the
difference between the two percentage shares. Follow-up work is sized from
the share you chose, not the smaller focused sample: extra photos a tenth of
it (6 to 64), comparisons a quarter (12 to 96) and detailed follow-ups a
twentieth (4 to 24). Small libraries of up to 30 requested photos get 12
text enrichments, all available immediately. Larger runs reserve half the
text jobs for later passes. The reserve opens when follow-up photos have
contributed evidence or discovery ends. Restarting with a pending selection
keeps the reserve intact. Once discovery ends, remaining slots can go to
eligible saved text even when no follow-up photos were added.
Labelled fields and authored captions take priority. The engine records
eligible sources beyond the current job limit in `outside_allowance`.
Provider failures and deferrals still affect completion. After a focused first
pass, follow-ups are narrow: at most one round of six photos, no broad
reserve, and only photos of the owner with a named person in an open
relationship question who still has fewer analysed photos with the owner
than their rank's share (some failed or were excluded, or the third of the
share ran out). When
no such person is left, no round runs. On a real run the broad photos and the
extra photos of the same people added nothing. A library that is not focused
keeps up to three rounds and a broad reserve of a fifth of the extra photos.
A follow-up round that
analyses no photo ends the rounds, and a photo picked for a round is refused
only when the owner or the named people changed since it was picked. The
separate relationship-photo observation is off: on a real run it changed no
role, which pair scenes and library statistics decide.

1. Photos of the owner with a named person, up to a third of the share, named
   people in turn (`owner-with-named`); everyone with such a photo gets one
   before anyone gets a second. In a focused sample people are ranked by
   photos shared with the owner across the scanned library; the first twelve
   stop at four, the next eighteen at two, later people at one
   (`sampling::pair_quota`). Each person's photos: the two
   faces side by side first (the pair-photo guess needs a clear left and
   right), then the clearest, one per year and one per day before a second
   from the same day. The pair-photo guess uses the same ranking and counts; its time allowance is 22 s per photo asked
   (about 19 s measured), scaled with the machine's pace.
2. The rest by weighted category: recurring people 4, dated occasions and place
   periods 2 each, animals 1, document text and general scenes 0 (documents are
   read by the separate text step). Unused shares go to weighted categories
   first; zero-weight pools and then the seeded order of the whole frame fill
   what is left.
3. Within recurring people, each named person's clearest photos come first: with
   the owner, then two people in the frame, then one, then larger and sharper
   faces, one per year before a second from the same year.

Scene-only and random photos rarely support a finding; home, work and trips
come from GPS routines and pets from the scan.

### Dossier output

People are paired from every photo where reviewed face matches put the owner
with a named person (`face-copresence-v1`, at most four reviewed people in the
photo), not only from photos the model observed: the owner usually holds the
camera, so those photos are few and rarely in the sample. Named people with no
finding who appear on five or more days are listed under People as "Also often
in your photos", and given to the profile writer.

Each finding says what it rests on ("From 9 photos on 7 days between 2016 and
2022"); one from a single photo says so and reads as a hint. Homes and
workplaces come period by period from where all located photos are taken, are
named from the offline map by nearest building and street, and say how many
days photos were taken there. Trips are stays over 30 km from that period's
home and workplace, from all located photos, and carry their place and dates;
everyday stops near home are not listed, and names on documents are shown once in readable case. The profile
text is the reader's first section; sentences naming a place or person that no
finding names are dropped. The JSON snapshot keeps only the sources something
in it refers to.

Identity cards in many countries print their holder, number and birth date
without labels, and receipts name their payer in "received ... from". A layout
reader extracts these alongside the model, without any country's number format:
on an identity card, the number printed under an identity number label, or else
the first row of capital letters and digits (whole or in groups, at least four
digits, 6 to 20 characters, at least 8 digits when there are no letters, not a
date), is the card's number, and its first printed date is the birth date when
no issue or expiry label competes for it. Phone, payment card and bank account
numbers are their own findings and never an identity number, told apart by
context rather than length: a phone number has a phone label in any language, a
leading "+", or sits right under an address (never on an identity card, whose
long ID number often sits there); a payment card number passes its check digit
on a document that reads as a payment card; a bank account number is an IBAN, or
follows an account label on a document with a bank word. These are attached only
to the document's own person (its holder, recipient or labelled subject), a
phone only when printed a few lines below their name, never to an issuer's or a
letterhead's contact line, and on an invoice, receipt, bill or delivery note to no one (the
numbers there are the business's); the report shows them in full. A single
word is never a holder's name (it is as often a country code, a place or a lone
surname), though initials beside a full word are; when the line above the
first accepted name looks like a name that could not be read, no holder is
chosen rather than the next person's. Documents are linked to the owner when
they carry every word of the name the owner typed (accents folded), and not
when the name is another named person's or the typed name is a title with a
surname alone; when several different fuller names carry it and none has
twice the documents of the next, only the spellings they all contain are
linked. Only an owner who typed no name gets a guess from the most documents,
never under a name containing another named person's given name, and every field from guessed documents
says "probably yours". The validator accepts a card's
first name line (never a parent's or spouse's) or a receipt's payer as the
subject.

If reliable readings attributed by name give incompatible birth dates,
ownership stays unresolved. The report retains the competing dates and their
sources for review and withholds other personal fields from the owner. An
uncertain reading stays visible for review without overriding stronger evidence. A model
preference alone cannot settle this conflict. Compatible partial dates,
such as a year and a full date within it, can still support each other.
Animal identity predictions carry their own model generation. Text comparison
checks its frozen worker and language model independently.

OCR keeps every nonblank reading in order with its original confidence.
Atlas clips boxes extending up to 2% beyond the image if at least 80% of the
box remains visible. For overhangs up to 5%, at least 90% must remain visible.
When geometry is unusable, Atlas saves the raw region for auditing and passes
the text on without a box. The reader can show the full photo. Cropping and
highlighting require a usable box. Coverage counts readings without positions
separately from missing or empty text. Opening an individual finding also
shows the warning for any cited reading that lacks a position.

Text without a position and a score below 0.8, or without a score, stays
uncertain. Personal fields such as birth dates and ID numbers read without a
position require independent corroboration even when the OCR score is high.
Duplicate images and repeated model readings cannot supply that corroboration.
The document reader recognises field labels even when OCR drops punctuation.
Any recovered holder or ID label must be present in the source. When a field
relies on a printed holder, the name readings carry their own confidence and
position checks, including both parts of a split passport name. Different
holder labels or languages and text outside the model's input limit still
count when checking for multiple people. A generic field with several
possible holders stays unassigned.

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

The source run must be complete and the destination must not exist. The new run
stops at the identity review like any other. Use the app's ZIP picker for removable volumes.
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
continues with explicit gaps if coverage cannot be prepared. It considers
the busiest regions first. A neighbouring region can cover a group of photos
when every view fits inside its padding. The run may download up to 24 regions
and check up to 72 additional regions locally using receipts that match
installed packs. A pack removed before planning can be selected for download
again. A failed local-only check after planning never triggers a download.
All regions share the same limits
of 512 MiB downloaded, 2 GiB installed and 20 minutes. Repeated report exports
reuse the original render queue for identical targets, packs and renderer pins. Unnamed building outlines are left out of a region: they were most of
a city's data and no lookup uses them. No photo coordinates
or identity information are sent in map requests. The run freezes its animal configuration and records
initial map manifests; resume omits this flag and never follows a later global
animal selection.
Explicit map-only recovery can add or relocate regional packs without changing
analytical model inputs or repeating analysis. Given `--inference-worker` and
`--model`, a place renamed by map work rewrites the written profile.

For an existing dossier, `prepare-publication-maps --prepare-regions` prepares
additional coverage under a separate persistent asset allowance. It reuses the
existing render allowance; do not add `--new-allowance` unless deliberately granting
more render time. Ordinary publication loads never adopt unrelated global
packs. See [regional preparation](regional-map-preparation.md) for exact limits,
cache behavior and the public source pin.

Missing benchmark acceptance does not disable animal predictions. Only animals
named at review appear in the dossier; their sightings can support explicitly
uncertain recurring-animal and household suggestions. An unnamed animal gets no
card. Identity accuracy is unmeasured on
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
fields; a suggestion may carry a `hint` (`mutual_best`, `best` or
`ranked_best_by_other`, at most three per group) chosen by rank, not by a
cosine threshold, because one pet's sightings across days score no higher than
other animals. Unnamed groups show their best hint as “Possibly the same animal
as …” with a Merge button; the merge picker lists hinted groups first and tags
only those. Merges stay explicit and undoable; hints are derived when reading
the review, so saved previews keep their shape. Named animals also get a guessed role
in Animal connections (“Probably your pet”, “Possibly Sam's pet”, “Recurring
animal away from home”) from when, where and with whom they are photographed;
see the animal decision record. Appearance scores are ranking values, not identity probabilities or
ownership evidence. A saved animal review made under another preview policy is
refused (`Unsupported animal preview policy`); one with no recorded grouping
policy keeps its IDs, revisions and saved edits. See the animal decision record for the limited measured improvement.
