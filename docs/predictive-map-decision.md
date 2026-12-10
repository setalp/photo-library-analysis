# Predictive dossier map decision

`map-assets-decision-v1` covers G0, G1 and G2. The app uses a native offline
renderer, searchable vector packs and a durable render queue. Public data
from Mumbai and Bengaluru exercised both saved scales in the actual queue.
Annotation-based place accuracy, representative regional coverage and clean
macOS 15 / 16 GB acceptance remain open.

Map labels prefer English names when supplied and otherwise use the source name.
Original names remain searchable.

## Renderer decision and evidence

Use one bundled native CoreGraphics/CoreText snapshot worker for the first
implementation. Feed it locally indexed regional vector geometry and labels;
publish immutable PNG cards at 360 × 224 and 720 × 448 pixels with logical size
360 × 224 points. The selected path draws actual streets/buildings/parks/water
and labels when installed data provides them. The Natural Earth outline remains
an optional overview and is not a substitute for detailed local cards.

MapLibre Native was investigated first. Its official macOS documentation offers
CMake Metal targets and a command-line renderer, while calling the AppKit code
unmaintained. The observed upstream main commit was
`730aab57e00d483f87a1b25c89fc46f35f3c5d0f`. A bounded attempt to acquire that
source failed: the sandbox could not resolve GitHub; an authorized escalated
clone began and then failed with `No space left on device` and
`invalid index-pack output`. No clone residue remained. The checkout volume
reported about 125 MiB available. No MapLibre configure, build, or snapshot
completed. This is a resource-blocked spike, not evidence of a renderer defect.
Do not claim MapLibre acceptance or silently promote an untested SDK. A future
change may use a new renderer version after a successful pinned offline spike.
[MapLibre macOS documentation](https://maplibre.org/maplibre-native/docs/book/platforms/macos/index.html)
and [CLI implementation](https://raw.githubusercontent.com/maplibre/maplibre-native/main/bin/render.cpp).

After disposable Rust build output was cleared by the implementing agent, the
fallback native proof compiled on arm64 Xcode 27.2 (27B5028f), Swift 6.4, with a
macOS 15 deployment target. It uses AppKit text drawing over a CoreGraphics bitmap
and ImageIO encoding without any network or map-service APIs. It requires no UI
window. The input is a deliberately fictional neighborhood with 19 geometric
features, four English/Devanagari labels and a marker. Both images were inspected:
streets, buildings, park, water, marker and labels render at both saved scales.

Local proof artifacts, intentionally ignored:

| Artifact under `.local/map-spike/` | SHA-256 |
| --- | --- |
| `AtlasMapSpike.swift` | `4bab3b4e05621729e655153b35180c2648577d517cacd49326ba7afb70b49fda` |
| `AtlasMapSpike` | `957c7c86346430c220e804709bf856a0536114cdf66739f44ba5c9f625b9b034` |
| `fixture.json` | `afc9d2329101603cc374363ab0cdd5cf1b429dbc6a1d0fe4e85b6574d879b47f` |
| `map-1x.png` (11,980 bytes) | `246953951c06919df1cfcbf35e0dc9979c4b15484ee6acab00554862b304c65b` |
| `map-2x.png` (28,365 bytes) | `faaa03ec601196e44af1977fedad0b7b91ec370659ff9f6110fabcd82d667efd` |

`spike-manifest.json` records hashes and sizes; `measurement.json` records six
warm process invocations alternating scales. Their median whole-process wall
time was 0.022079 seconds; child peak RSS reported by Python `getrusage` was
27,770,880 bytes. First worker-reported rendering time was 0.068586 seconds at
1×, followed by 0.018750 seconds at 2×. These are tiny fictional-fixture results,
not representative map latency, aggregate app memory, or 16 GB hardware
acceptance. `/usr/bin/time -l` could not obtain its additional metrics because
`sysctl kern.clockrate` was denied; it is not the RSS measurement source.

The initial fictional proof uses system-font fallback. Available font-file hashes are recorded
for investigation, not as proof of the glyph runs actually selected. Production
must register and pin bundled fonts, style and icons; use the same fonts for both
scale variants. Do not copy Apple's system fonts into a package. Noto's OFL fonts
are a feasible production choice; exact downloaded files, license notices and
rendered-script checks were still required at that checkpoint. The implemented
worker now registers the exact Noto Sans font recorded below. Protomaps distributes reusable OFL
font assets and MIT-derived sprites, but its compiled glyph assets are for
MapLibre and are not automatically CoreText font files.
[Protomaps asset licenses](https://github.com/protomaps/basemaps-assets).

Reproduce the local proof (while the ignored source exists):

```sh
swiftc -O -target arm64-apple-macos15.0 -module-cache-path .local/module-cache \
  .local/map-spike/AtlasMapSpike.swift -o .local/map-spike/AtlasMapSpike
.local/map-spike/AtlasMapSpike .local/map-spike/fixture.json .local/map-spike/map-1x.png 1
.local/map-spike/AtlasMapSpike .local/map-spike/fixture.json .local/map-spike/map-2x.png 2
```

## Regional data, production and distribution

Select OpenStreetMap-derived regional geometry as the initial common source for
rendering and search. Maintain an Atlas pack producer that converts fixed public
regional extracts to the contract below. This producer runs during explicit
asset preparation; analysis and map rendering read installed packages only.
Geofabrik publishes OSM regional PBF extracts and identifies its derived data as
ODbL 1.0, requiring attribution and the applicable database share-alike terms.
Its India extract was listed at approximately 1.6 GB during this review. A whole
India import should not be attempted on the currently constrained workspace.
[Geofabrik distribution and license](https://www.geofabrik.de/en/data/download.html),
[India source catalog](https://download.geofabrik.de/asia/india/).

BBBike supplies fixed public city extracts suitable for an initial catalog.
Verified examples are Mumbai under the upstream ID `Bombay` (35 MB compressed
GeoJSON listing, 25 MB PBF, 11 MB Shortbread MBTiles/PMTiles) and London (283 MB
compressed GeoJSON, 192 MB PBF, 77 MB Shortbread tiles). These are source catalog
entries; Mumbai was subsequently prepared and tested below, while London remains
an unprepared candidate. The explored city index
did not provide Bengaluru/Chennai entries; do not assume equivalent Indian-city
coverage. Its published Bombay checksum list used MD5 and omitted the GeoJSON
entry when checked. Atlas must pin independently calculated SHA-256 bytes in its
own pack/catalog manifest after downloading and validating an upstream release.
[BBBike city catalog](https://download.bbbike.org/osm/bbbike/),
[Mumbai files](https://download.bbbike.org/osm/bbbike/Bombay/),
[London files](https://download.bbbike.org/osm/bbbike/London/),
[upstream checksum format](https://download.bbbike.org/osm/bbbike/Bombay/CHECKSUM.txt).

An alternative MapLibre pack can use Protomaps v4 regional PMTiles plus all local
style/font/sprite dependencies. Upstream discourages hotlinking the daily
archives and has limited retention, so prepare a pinned local copy or operate
an immutable distributor. Coordinate-filtered remote PMTiles requests during
analysis are not acceptable. Build fixed catalog regions independently of user
photos and download by package ID. No Atlas hosting account, permanent immutable
pack URL or finished public pack catalog was available in this review.
[Protomaps download rules](https://docs.protomaps.com/basemaps/downloads),
[offline assets](https://docs.protomaps.com/basemaps/maplibre).

Overture can supply a later search adapter from pinned GeoParquet releases. Its
inspection PMTiles explicitly lack a production guarantee. Its address-country
table omits India, address point semantics vary, and address IDs are not stable
across changes. It therefore cannot supply the initial global address guarantee.
Keep provider feature IDs separate from Atlas site identity. Each adopted theme
needs its own source/license manifest.
[Overture access contract](https://docs.overturemaps.org/getting-data/cloud-sources/),
[address coverage and ID limits](https://docs.overturemaps.org/guides/addresses/),
[theme-specific attribution](https://docs.overturemaps.org/attribution/).

Provide local-file installation before relying on hosted distribution. A local
installation must validate the same manifest and hashes as a download. The
desktop setup flow should disclose aggregate transfer/installed sizes and that
the distributor sees the selected public region ID. A deferred setup leaves
typed `missing_pack` cards with text and sources; it does not satisfy G1.

## Shared pack and provider contract

`atlas-map-pack-v1` is frozen with its implementation fixtures. G1 and G2
consume the same immutable manifest, through separate render/search APIs:

- Schema, pack ID, pack revision, producer/version, upstream release and source
  SHA-256 hashes; package and per-file SHA-256 hashes and byte lengths.
- WGS84 coverage bounds and explicit feature-type availability: streets,
  buildings, water, parks, names, neighborhoods, campuses, addresses. A covered
  rectangle does not establish completeness of any feature class.
- Streaming GeoJSON/GeoJSON-sequence import into local SQLite feature rows and
  a bounding-box spatial index; separate name/alias lookup. GeoJSON is
  longitude-first. Public engine coordinates use named latitude/longitude fields.
- Persist original provider identity, geometry, names/native-language variants,
  source release, license and precision. Use persistent Atlas site IDs outside
  the provider database; package updates replace mappings, not person-site IDs.
- A renderer receives bounded local features, saved camera, logical dimensions,
  scale, marker/footprint and style/font hashes. It never resolves names remotely
  or decides home/work roles. Search returns ranked feature candidates and
  precision, separately from person-site role predictions.
- The archive carries local style, font files, icon assets and attribution.
  Validate paths, symlinks, expanded size and every file hash before atomic
  installation. Reject all remote render resources.
- Report artifacts carry render-input hash, content hash, relative path, camera,
  size/scale and renderer/viewport/data/style/font versions. Commit both variants
  with the dossier manifest. Published snapshots are durable report assets.

Initial v1 engineering ceilings, to be checked on real packs:

| Resource | Ceiling / behavior |
| --- | --- |
| One regional package | 2 GiB download; 4 GiB installed; reject larger before extraction |
| Installed packages | 12 GiB soft ceiling; show required space before setup |
| Evictable preview cache | 256 MiB, LRU; lease active entries until decoding ends |
| Pack eviction | Explicit whole-package removal initially; no automatic removal of in-use packs |
| Publication snapshots | Never part of preview eviction; survive pack removal and export |
| Render concurrency | One worker, serial with model inference |
| Per viewport | Both variants within 10 seconds; at most two charged attempts |
| Per publication checkpoint | At most 12 new viewports and 30 seconds |
| Per analysis run | 300 seconds cumulatively; crash charges reserved deadline |

The last four limits are the supplied plan's `map-preparation-v1`, not newly
tuned values. Queue excess work as `render_deferred`; drain a finite map-only
queue into newer publications without restarting inference. Cancellation pauses
that queue. A new allowance requires the explicit map recovery action.

Use the plan's viewport policy unchanged: 20% padding per side, 1,000 m point
span expanded for known extent/accuracy, 300 m minimum span, shortest-arc
antimeridian handling and aspect fitting. Unknown accuracy stays null. Physical
extent, source spread, measured accuracy and display framing are separate data.

## Implemented G1/G2 engineering and real public source

`src/maps` implements typed geometry, pack verification/import, SQLite R-tree and
name lookup, conservative feature resolution and the independent durable queue.
`native/AtlasMap.swift` draws local geometry and English labels with CoreGraphics,
CoreText/AppKit and ImageIO. It draws polygon holes and multipolygons, clips to the
saved viewport, gives street/neighborhood labels priority, and prevents label
collisions. Pins cover the worker bytes, source manifest, style and font.

The queue enforces the table's limits, reserves deadlines before dispatch and
charges abandoned reservations. Hash verification is inside the deadline; each
128 KiB chunk checks cancellation. SIGTERM/SIGINT in the map CLI trigger a durable
pause. Completed unchanged requests reuse their recorded PNG hashes; corrupted
artifacts fail instead of acquiring new hashes. Pack readers hold leases; removal
is explicit and fails while in use. Historical PNGs survive pack removal.

New map JSON fingerprints stabilize serialization before persistence without
decimal coordinate quantization. Enabling serde_json's global float-roundtrip
feature was rejected because it could reinterpret legacy analytical fingerprints
and repeat previously successful work. This version-local choice preserves the
existing parser and rejects values that do not converge within eight round trips.

The producer and explicit asset preparation live in `scripts/build/maps.py`.
`prepare-region` selects a fixed public catalog region; `produce` accepts a local
streaming GeoJSON source plus declared coverage and provenance. Neither lookup,
rendering nor local installation contacts a service. Installation validates
manifest/file hashes and lengths before and after staging and builds the index
before atomic rename. The manifest includes feature-class availability rather
than implying address completeness from its rectangular coverage.

The initial prepared region is Mumbai, west/south/east/north
`72.75 / 18.84 / 73.16 / 19.36`, from the provider's published Bombay bounds.
Downloaded compressed source: 36,805,700 bytes, SHA-256
`b48a9eb17819260ce2e9d8d614319c2c0f575aa3eb8f07a7ed6665f4da351efb`.
Pack manifest SHA-256:
`1e1faeb5ed103241efdb88f4e8ce4195ca28717a6e91f13af45129738a5232c0`.
The indexed installation occupies approximately 593 MiB locally. It contains
130,604 street features, 458,203 building features, 4,100 water features, 7,046
park features, 937 neighborhoods, 1,441 campuses, 1,998 address features and
28,405 other named places. Counts describe imported geometry, not accuracy or
feature completeness. The displayed coastal example lacks a filled sea polygon;
the producer does not manufacture water geometry from an open coastline.
[Source extract](https://download.bbbike.org/osm/bbbike/Bombay/Bombay.osm.geojson.xz),
[coverage bounds](https://download.bbbike.org/osm/bbbike/Bombay/Bombay.poly).

Noto Sans Regular is pinned to notofonts/noto-fonts commit
`ffebf8c1ee449e544955a7e813c54f9b73848eac`, file SHA-256
`b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5`.
Its OFL notice SHA-256 is
`0dab92d0544f7b233403f14b84a663bdbfa746982eda629e7f4f9ffe1b036feb`.
The app bundles that notice, the font and style; each installed pack also carries
its source attribution. The regional database is ODbL 1.0 and the renderer credits
OpenStreetMap contributors and BBBike.org. Regional data is prepared separately
from the app; no source extract or user data enters Git.
[Pinned font and license](https://github.com/notofonts/noto-fonts/tree/ffebf8c1ee449e544955a7e813c54f9b73848eac).

The first full-verification real-data release-profile check used native worker SHA-256
`65ca9b2f0ed0f4e7ba364a281d7b32391a949be7c74b33de3b21c89b842e4b08`.
Installation/index plus one public urban viewport test completed in 8.86 seconds;
the queue charged 2,454 ms for both PNG variants including full pack verification
before and after rendering. Both scales were visually inspected: labeled streets,
building footprints, marker and attribution are legible at 360-point width. This
is one engineering sample, not a representative speed or map-accuracy benchmark.
The same full verification under the unoptimized Rust test profile exceeded the
10-second request deadline twice and correctly exhausted its two attempts,
charging 20,003 ms. Limits were not relaxed. The earlier 531 ms result excluded
the later full-pack verification and must not be used as current end-to-end cost.

After the required Swift naming-lint cleanup, the final worker hash is
`5f51f37c92b0b9b862574c3deec3aa1e19e6e3d36def6eb09978fd1b1fb7bcb5`.
Its repeat public-pack check reused the installed index, completed in 3.77 seconds
and charged 2,626 ms for the variant pair with verification. Both PNG content
hashes are identical to the visually inspected preceding build. The old snapshots
and results remain preserved under their original renderer/input identities.

Preserved ignored artifacts:

- `.local/map-spike/`: original fictional feasibility source, images and metrics.
- `.local/map-assets/`: verified compressed Mumbai source, font, source manifest
  and preparation counts; the redundant generated pack copy was removed.
- `.local/map-acceptance/`: original native snapshots and the debug verification
  failure ledger. The original accepted snapshots remain unchanged.
- `.local/map-release-acceptance/map-engineering-result-5f51f37c92b0.json`:
  latest successful result, with `quality_gate: not_evaluated` and saved paths.
- `.local/map-package-fde23f8ed4ec/Engine/`: relocated worker/resources verified by
  the packaging manifest and native identity command.

Build integration packages `AtlasMap`, `AtlasMapRuntime`, `MapResources` and
`maps-build.json` beside the Rust engine, checks exact membership/hashes and
includes the OFL notice in the third-party inventory. `DossierMapView` chooses a
saved 1×/2× artifact, verifies path/hash/dimensions, and uses a 256 MiB decoded LRU
cache; active views retain their image when cache entries are removed. CLI
`prepare-publication-maps PUBLICATION` drains bounded checkpoints via an immutable
publication hook; `map-work-status PUBLICATION` only reads the saved ledger.

Fictional tests cover safe installation, tampering, conservative accuracy and
same-name ambiguity, unknown accuracy, antimeridian/uncertainty framing, checkpoint
limits, crash charges, explicit pause, successful reuse, publication bindings,
in-use pack removal and retained artifacts. Python checks cover local source
production, provenance, English names, bounded parsing and packaging. The Swift
contract check covers saved image decoding, hashes, path safety and scale fallback.

## Geographic integration and recovery

G2 integration now lives in `src/prediction/geographic.rs`. Analytical augmentation
is read-only: it emits source-bound geographic recurrence rows for stable physical
site subjects before role/domain inference. Site identity is independent of names,
provider features and package versions. Source-overlap lineage preserves existing
identities across anchor changes and gives split successors distinct IDs.
Documentary addresses remain separate unresolved site hypotheses; neither a person
nor an organization is equated with a building. Undated GPS observations still
receive spatial cards without inventing attendance dates. Raw coordinate provenance,
source agreement, capture spread and unknown measured accuracy remain separate.

Explicit preparation verifies relevant packs, resolves at most 128 new sites over
30 seconds, saves immutable mapping revisions and plans maps. Unfinished lookups
remain counted as deferred and resume on the next preparation. Already prepared
unchanged mappings skip lookup. A publication target fingerprint is checked again
before cards are adopted; pack/renderer changes create new planning IDs, so an old
missing-pack snapshot remains immutable. Geographic mappings and queue state do not
rewrite analytical source facts or historical person–site periods.

Independent review prompted three fixes: damaged completed PNGs now become eligible
for an explicit fresh allowance, replacement pixels go to a new artifact path and
old bytes/receipts remain untouched; new regional data/renderer pins produce new
planning identities; SQLite spatial/name queries can be interrupted at deadlines
and leases use nonblocking locks. Status/draining is scoped to the requested
publication's jobs while the time allowance remains run-wide, so obsolete failed
renderer jobs cannot block a new publication's maps from completing.
Saved-image load failures expose the recovery action even when the immutable card
was originally ready. View load identity includes workspace, card state, path and
hash, so a changed publication cannot retain stale pixels from a prior card state.
`place-resolution-v2` adds a lookup-completion receipt. Truncated candidate sets
never select a winner, and failed verification/query attempts remain retryable when
the same pinned pack is restored. Older v1 records decode with an incomplete receipt
and are reassessed once. This changes derived mapping revisions, not source facts,
site identities or existing publications; geometric eligibility thresholds remain
unchanged.
Further independent review tightened site-name attribution: a venue printed on a
document cannot name its GPS capture location merely because both use the same
source. A name must explicitly bind to the physical site's subject. Source/site
inverted lookups replace repeated full overlap and evidence scans while retaining
the existing source-overlap identity rules.

`place-resolution-v3` counts identical fragments from overlapping packs of the
same regional source once. New lookups retain distinct geometries as competing
candidates. A changed or missing pack falls back to the source-derived label
when it cannot support the old provider name. Existing publications keep their
saved labels and images. Travel sightings and complex footprints can frame a
view without drawing a polygon between unrelated points. The map target limit
leaves the dossier and its geographic evidence readable.

Publication loading verifies core JSON/Markdown bytes and all frozen map receipt
metadata, but delegates PNG file/hash/containment checks to the map view and worker.
Missing or corrupt pixels therefore leave textual evidence, historical source access
and replacement preparation usable; old receipts and damaged files remain unchanged.
Regression checks exercise the actual map preparation CLI after a damaged PNG.

The public source producer is now `atlas-map-producer-v2`: supplied provider feature
IDs are retained, and literal `addr:housenumber`/`addr:street`/`addr:city` components
become searchable address labels when a source has no name. This changes future
pack manifests; the measured Mumbai v1 pack and its snapshots are preserved.

## Regional preparation and outstanding evaluation

After inventory and before scouting, new regional plans automatically prepare
fixed public Web Mercator cells selected locally by source count and cell ID.
The Rust PMTiles/MVT adapter uses system curl to fetch bounded ranges from a
version-pinned public Protomaps object. The distributor can observe the
downloaded regional ranges. Lookup and rendering then run offline. The
[regional recipe](regional-map-preparation.md) records the public source pin,
tile limits, range verification, Bengaluru measurements and replay receipts.

A run has ceilings of eight cells, 512 MiB transferred, 2 GiB selected data,
1 GiB staging and 600 charged seconds, with a 1 GiB disk reserve. Cached verified
results and interrupted reservations survive restart. Packaging verifies the
compiled regional catalog and bundled font/style hashes. Run selections freeze
the ordered manifest and index receipts independently of the global pack cache.
An explicit expansion can create a new map publication using the existing render
allowance and the same core inference state. Local preflight has a separate
30-second deadline, including legacy selection relocation.

The 35 m building and 100 m street uncertainty thresholds are engineering
defaults. Annotated ambiguous and nearby places, representative city/travel
coverage, rendered quality and total memory/latency on the target device are
open evaluation work. Mumbai's initial BBBike source can be reinstalled from
verified local bytes if upstream rotates. Geofabrik's public PBF and GeoPackage
feeds were viable research inputs and have no native adapter in this implementation.
[Geofabrik source catalog](https://download.geofabrik.de/technical.html)
