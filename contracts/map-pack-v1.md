# Offline map contract v1

The `maps` module owns `atlas-map-pack-v1`, `atlas-map-render-v1`,
`place-resolution-v2` and the `map-work-v1` derived-plan ledger. These contracts
are independent of analysis/model execution policy. A saved report remains
readable without loading a map queue or installing its source pack.

## Local asset preparation

`scripts/build/maps.py catalog` lists public fixed-region sources. Its initial
entry is `mumbai-2026-12-05`, independently SHA-256 pinned to the downloaded
BBBike Mumbai GeoJSON extract. Coverage is the provider's published bounding
rectangle. Presence of a feature class means available geometry, not validated
accuracy or complete coverage. The upstream mutable download may later stop
matching; preparation then fails closed. Previously verified local sources and
packs remain installable. This does not claim an immutable hosted catalog.

```sh
python3 scripts/build/maps.py prepare-fonts
python3 scripts/build/maps.py prepare-region mumbai-2026-12-05 --output .local/maps/mumbai
```

Only the explicit `prepare-*` operations download assets. They send fixed public
asset/region URLs, never photo coordinates, addresses, names or source hashes.
The distributor sees the selected region. Downloads retain partial bytes and
resume; incompatible checksums never become installed assets. Supply `--source`
to reuse matching local source bytes without a regional network transfer.

`maps::install_pack(source_directory, packs_root)` validates all manifest paths,
sizes and hashes, rejects symlinks and reserved paths, copies into staging,
builds the SQLite spatial/name index, and installs the directory atomically.
Repeated installation of identical inputs reuses the immutable pack. Pack
directories are addressed by pack ID and manifest hash, not a mutable latest
name. Schema is defined in `map-pack-v1.schema.json`.

The source file consists of one typed feature per line. Each has `id`, `kind`,
`names`, and GeoJSON `geometry`. Kinds are `street`, `building`, `water`, `park`,
`neighborhood`, `campus`, `place`, and `address`. Geometry accepts Point,
LineString, MultiLineString, Polygon and MultiPolygon, with valid closed rings
and longitude-first finite WGS84 coordinates. Names prefer `name:en`, then
original `name`. English labels satisfy the user's clarified product scope;
multilingual fonts/quality gates are not required. Original source names remain
available for matching. OSM feature IDs absent from an upstream export become
content IDs; these are never persistent Atlas physical-site IDs.

One pack is limited to 4 GiB expanded files, 64 resources, 10 million features,
2 MiB per feature and 100,000 coordinates per feature. A viewport retrieves at
most 20,000 features; exceeding this is a typed failure/partial state rather
than silently dropping geometry. The producer limits source downloads to its
frozen catalog ceiling and input size to 2 GiB. Site identity and person-site
period lineage belong to the dossier layer and survive provider-pack changes.

## Rendering and spatial resolution

`MapRenderer::open(path)` pins the worker SHA-256. `Viewport::fit` consumes a
`SpatialExtent`, retaining capture accuracy, capture spread, inferred extent
and observed geometry separately. It returns no camera for absent geometry;
out-of-range coordinates and unsupported polar projection fail explicitly.
`viewport-policy-v1` uses the specification's point/minimum spans, 20% padding
on each side, aspect fit and shortest antimeridian arc. Display dimensions do
not become coordinate accuracy.

`PlaceQuery` supplies an optional coordinate, accuracy/spread and source name.
`resolve`/`resolve_in` returns candidate feature mappings, distances, containment,
name matches, selected precision, coverage and reason. No API infers a person's
home/work/education role. A building/venue needs matching attributed source name,
containment and known accuracy/spread <=35 m; otherwise retain broader candidates.
Ambiguous same-rank names are not resolved by stable ID. Missing/truncated data
is unavailable/partial evidence. A source-only name can retrieve competing
features without manufacturing a capture coordinate.

The native worker reads a local JSON request file and writes `map-1x.png`,
`map-2x.png`, and `result.json` in a staging directory. Its request pins camera,
marker/footprint, feature rows, local style and font paths, attribution, logical
360×224 dimensions and `render_input_hash`. It registers the supplied font,
renders both variants serially, and reports the same input hash. It has no
network, map-service, geocoding or model API. The engine applies deadlines and
validates returned dimensions and hashes before committing artifacts.

`scripts/build/maps.py build` creates `AtlasMap`, `AtlasMapRuntime`,
`MapResources`, and `maps-build.json`. `verify` checks their saved byte hashes;
`copy --directory ENGINE` copies the verified worker/resources for packaging.
`MapResources` contains the pinned OFL Noto Sans Latin font/license and style.
No model weights or regional source data are bundled into the application.

## Durable queue and publication integration

The only producer of `derived_plans.kind = map-work-v1` is `maps::queue`.
There is one ledger per run, addressed by `map-work-v1-{run_id}`. Its body pins
`map-preparation-v1`, allowance generation, remaining milliseconds, input-keyed
jobs, attempts, reservations, terminal artifacts, and publication-to-target
bindings. Queue revisions never participate in prediction or publication basis
hashes. Only the selected immutable map render inputs/artifact hashes do.

Integration API:

```text
plan_maps(store, publication_id, targets, packs_root, optional_renderer)
prepare_maps(store, publication_id, packs_root, renderer, new_allowance, cancelled)
map_work_status(store, publication_id)
map_cards(store, publication_id)
pause_maps(store) / resume_maps(store)
record_map_publication(store, committed_publication_id)
bind_map_publication(store, planned_id, committed_publication_id)
```

`MapTarget` carries `{id, site_id, extent}`. The target ID belongs to the
prediction/person/role/period card; site ID belongs to physical identity. Several
targets may share a render job. Render keys include camera, marker/footprint,
pack manifest, worker bytes/version and dimensions; labels unrelated to map
pixels, inference ledgers, latest pointers and publication IDs are excluded.

Call planning before staging a publication. `map_cards` provides current queue
readiness for a new immutable snapshot; copy those values and verified PNG bytes
into that publication's manifest/artifact directory. Historical reports read
their saved cards and snapshots, never this changing queue projection. Call
`record_map_publication` only after the parent commits a replacement revision.
Queue target bindings for an existing publication ID cannot change. When packs
become available, plan a replacement ID; never rewrite the old missing-pack card.

`maps::cli::MapCommand` flattens into the engine's root commands. Read-only
`map-work-status PUBLICATION` exposes durable status. Explicit
`prepare-publication-maps PUBLICATION` drains the current allowance through bounded
checkpoints; its `execute_with_checkpoint` hook must commit replacement dossier
snapshots and return their IDs. The queue attaches immutable input bindings to
those IDs so reopening a newer report can resume the same saved work. The alias
`prepare-map-work` and `--publication-id` are also accepted. `--resume` is required
after pause; `--new-allowance` is allowed only after exhaustion. Pack commands are
`import-map-pack SOURCE`, `list-map-packs`, and `remove-map-pack MANIFEST_HASH`;
`--packs` overrides the default user application-support directory.

Each checkpoint dispatches at most 12 jobs, spends at most 30 seconds, and caps
each two-scale request at 10 seconds or remaining allowance. The run allowance
is 300 seconds. Reserve and persist time/attempt before dispatch; settle measured
elapsed afterward. An abandoned running job retains its entire reservation and
attempt on recovery. At most two attempts per key/allowance. Successes reuse
saved immutable artifacts without additional dispatch. Artifact corruption is
an error, never a newly blessed content hash.

Explicit repair of a missing/damaged completed artifact requires a fresh map
allowance. It writes replacement pixels to a new artifact directory, preserving
all old paths and receipts; only a new publication may adopt the replacement.
Status and dispatch concern the selected publication's input keys, while charged
runtime is run-wide. Obsolete failed jobs cannot block a replacement publication.

`prediction::geographic::augment` reconstructs stable physical-site identities and
source coordinate provenance without writes or external lookup. `prepare_plan`
performs bounded local mapping, saves immutable provider mappings and creates the
queue input identity from geometry, data and renderer pins. `ready_cards_checked`
rechecks current target geometry before a publication adopts prepared artifacts.
Lookup preparation has a separate ceiling of 128 new sites and 30 seconds per call;
remaining sites retain deferred status and resume on the next preparation.

Map queue states are pending/running/paused/complete/exhausted. Cancellation
persists paused and requires explicit resume; startup recovers abandoned jobs
without refund. A fresh explicit map-only allowance is allowed after time or
attempt exhaustion. It never resets inference or sampling. Pending work may be
drained into later reports after analysis terminates. Missing geometry/pack or
renderer are saved fallbacks and do not consume worker attempts.

Map snapshots live under the run's `map-artifacts/{input_hash}` until copied to
publication storage. They are durable and never preview-cache eviction entries.
Installed packs require explicit whole-package removal; app setup should show
aggregate size against the 12 GiB soft budget. UI decoded previews use their
separate 256 MiB cache and must retain leases while in use.

## Validation boundary

`tests/map_packs.rs` checks local installation/tampering, path validation,
conservative precision, English-name preference, geometry/antimeridian framing,
bounded queue checkpoints, successful reuse, crash accounting, cancellation,
and immutable target bindings. The opt-in public-pack/native check uses only
explicit public data and writes measurements under an ignored supplied root.
These establish engineering behavior. Annotated place/venue accuracy, pack
coverage beyond the catalog, UI integration and target-hardware acceptance are
separate gates, recorded in `docs/predictive-map-decision.md`.
