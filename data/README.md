The bundled places.zip contains a reduced GeoNames cities500 locality index with first-level administrative divisions and country names. Generated on 2026-11-18 from the public GeoNames dump. The runtime performs nearest-locality lookup entirely on-device. Results describe proximity to a locality center, with distance, and have a 75 km maximum search distance. They do not establish street addresses or administrative containment.

Data © GeoNames contributors, licensed under Creative Commons Attribution 4.0.

- https://www.geonames.org/
- https://download.geonames.org/export/dump/readme.txt
- https://creativecommons.org/licenses/by/4.0/

Source files are cities500.zip, admin1CodesASCII.txt and countryInfo.txt from https://download.geonames.org/export/dump/. Keep the original filenames in a local directory and regenerate explicitly from the repository root:

```sh
python3 scripts/build/places.py /path/to/geonames --output data/places.zip
```

The generator writes `places.sources.json` beside the ZIP with SHA-256 hashes of all three inputs and the resulting index. Commit that provenance alongside future dataset updates. ZIP metadata is fixed so the same inputs produce the same bytes. The existing 2026-11-18 dataset remains unchanged.

The desktop map bundles `world-land.json`, compact land rings from Natural Earth's 1:110m land layer (public domain). Source: https://github.com/nvkelso/natural-earth-vector/blob/master/geojson/ne_110m_land.geojson . Source SHA-256: `9e0729ee253ca7d7a5c4ae9395fb1902264c5377c52e224d13dd85010e2835d9`. Coordinates are rounded to three decimals for this overview map. Terms: https://www.naturalearthdata.com/about/terms-of-use/ . No tiles or user coordinates are requested from a map service.
