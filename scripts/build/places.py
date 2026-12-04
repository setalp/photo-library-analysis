#!/usr/bin/env python3
"""Build the offline locality index from downloaded GeoNames source files."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import zipfile

ROOT = Path(__file__).resolve().parents[2]
SOURCES = ('cities500.zip', 'admin1CodesASCII.txt', 'countryInfo.txt')


def build(source, destination):
    source_hashes = {name: hashlib.sha256((source / name).read_bytes()).hexdigest()
                     for name in SOURCES}
    regions = {r[0]: r[1] for row in (source / SOURCES[1]).read_text().splitlines()
               if len(r := row.split('\t')) >= 2}
    countries = {r[0]: r[4] for row in (source / SOURCES[2]).read_text().splitlines()
                 if not row.startswith('#') and len(r := row.split('\t')) >= 5}
    rows = []
    with zipfile.ZipFile(source / SOURCES[0]) as archive:
        for line in io.TextIOWrapper(archive.open('cities500.txt'), encoding='utf-8'):
            row = line.rstrip('\n').split('\t')
            if len(row) < 11:
                raise ValueError('Incomplete GeoNames locality row')
            rows.append('\t'.join([row[0], row[4], row[5], row[1],
                                   regions.get(row[8] + '.' + row[10], ''),
                                   countries.get(row[8], row[8])]))
    if not rows:
        raise ValueError('GeoNames input contains no localities')
    destination.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(destination, 'w', compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        entry = zipfile.ZipInfo('places.tsv', date_time=(2026, 11, 18, 0, 0, 0))
        entry.compress_type = zipfile.ZIP_DEFLATED
        archive.writestr(entry, ('\n'.join(rows) + '\n').encode())
    provenance = {'source': 'https://download.geonames.org/export/dump/',
                  'source_sha256': source_hashes, 'localities': len(rows),
                  'output_sha256': hashlib.sha256(destination.read_bytes()).hexdigest()}
    destination.with_suffix('.sources.json').write_text(json.dumps(provenance, indent=2) + '\n')
    return provenance


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path, help='Directory containing the three original GeoNames filenames')
    parser.add_argument('--output', type=Path, default=ROOT / 'data/places.zip')
    args = parser.parse_args()
    try:
        print(json.dumps(build(args.source, args.output), indent=2))
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        parser.error(str(error))
