#!/usr/bin/env python3
"""Explicit offline-map asset preparation and native worker build.

Only prepare-fonts/prepare-region access the network, using fixed public asset
IDs. produce/install/render never perform remote lookup or accept coordinates as
network parameters. Generated packs, fonts and measurements belong under .local.
"""
import argparse
import hashlib
import json
import lzma
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[2]
FONT_REVISION = 'ffebf8c1ee449e544955a7e813c54f9b73848eac'
FONT_BASE = 'https://raw.githubusercontent.com/notofonts/noto-fonts/' + FONT_REVISION
FONT_FILES = {
    'NotoSans-Regular.ttf': ('hinted/ttf/NotoSans/NotoSans-Regular.ttf',
                            'b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5'),
    'LICENSE.txt': ('LICENSE', '0dab92d0544f7b233403f14b84a663bdbfa746982eda629e7f4f9ffe1b036feb'),
}
REGIONS = {
    'mumbai-2026-12-05': {
        'url': 'https://download.bbbike.org/osm/bbbike/Bombay/Bombay.osm.geojson.xz',
        'sha256': 'b48a9eb17819260ce2e9d8d614319c2c0f575aa3eb8f07a7ed6665f4da351efb',
        'bytes': 36805700,
        'coverage': {'west': 72.75, 'south': 18.84, 'east': 73.16, 'north': 19.36},
        'coverage_source': 'https://download.bbbike.org/osm/bbbike/Bombay/Bombay.poly',
        'license': 'ODbL-1.0', 'attribution': '© OpenStreetMap contributors · BBBike.org',
        'release': 'retrieved-2026-12-05',
    },
}


def sha(path):
    h = hashlib.sha256()
    with Path(path).open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def download(url, output, expected, max_bytes):
    """Resume a bounded fixed-asset transfer; never bless changed upstream bytes."""
    output = Path(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists() and sha(output) == expected:
        return output
    partial = output.with_name(output.name + '.partial')
    if partial.exists() and sha(partial) == expected:
        partial.replace(output)
        return output
    offset = partial.stat().st_size if partial.exists() else 0
    request = urllib.request.Request(url, headers={'Range': 'bytes=%d-' % offset} if offset else {})
    with urllib.request.urlopen(request, timeout=60) as response:
        append = offset and response.status == 206
        total = offset if append else 0
        length = response.headers.get('Content-Length')
        wanted = total + int(length) if length and length.isdigit() else None
        with partial.open('ab' if append else 'wb') as f:
            while True:
                chunk = response.read(128 * 1024)
                if not chunk:
                    break
                total += len(chunk)
                if total > max_bytes:
                    raise ValueError('Download exceeded its declared ceiling')
                f.write(chunk)
    if wanted is not None and total < wanted:
        # The connection closed early: keep the partial so a retry resumes.
        raise ValueError('Download was interrupted; run the command again to resume.')
    if sha(partial) != expected:
        # A wrong file must not be resumed from on the next attempt.
        partial.unlink()
        raise ValueError('Public asset hash mismatch; the pinned release is unavailable. '
                         'Install a previously verified local pack or update the catalog explicitly.')
    partial.replace(output)
    return output


def prepare_fonts(destination):
    for name, (source, digest) in FONT_FILES.items():
        download(FONT_BASE + '/' + source, destination / name, digest, 2 * 1024 * 1024)


def font_check(directory):
    for name, (_, digest) in FONT_FILES.items():
        if not (directory / name).is_file() or sha(directory / name) != digest:
            raise ValueError('Missing or changed pinned map font; run maps.py prepare-fonts')


def build(output, fonts):
    import swift_runtime
    font_check(fonts)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='atlas-map-build-', dir=output.parent) as temp:
        stage = Path(temp)
        subprocess.run(['swiftc', '-O', '-parse-as-library', '-target', 'arm64-apple-macos15.0',
                        '-module-cache-path', str(ROOT / '.local/module-cache'),
                        '-Xlinker', '-rpath', '-Xlinker', '@loader_path/AtlasMapRuntime',
                        str(ROOT / 'native/AtlasMap.swift'), '-o', str(stage / 'AtlasMap')], check=True)
        resources = stage / 'MapResources'
        resources.mkdir()
        for name in FONT_FILES:
            shutil.copy2(fonts / name, resources / name)
        shutil.copy2(ROOT / 'contracts/map-pack-v1.style.json', resources / 'style.json')
        swift_runtime.embed(stage / 'AtlasMap', stage / 'AtlasMapRuntime')
        inputs = {str(p.relative_to(ROOT)): sha(p) for p in
                  (ROOT / 'native/AtlasMap.swift', ROOT / 'contracts/map-pack-v1.style.json', Path(__file__))}
        manifest = {'schema_version': 'atlas-map-build-v1', 'renderer_version': 'atlas-map-coregraphics-v1',
                    'inputs': inputs, 'font_revision': FONT_REVISION,
                    'files': {str(p.relative_to(stage)): sha(p) for p in sorted(stage.rglob('*')) if p.is_file()}}
        (stage / 'maps-build.json').write_text(json.dumps(manifest, indent=2) + '\n')
        for name in ('AtlasMap', 'AtlasMapRuntime', 'MapResources', 'maps-build.json'):
            source, target = stage / name, output.parent / name
            if target.is_dir():
                shutil.rmtree(target)
            elif target.exists():
                target.unlink()
            source.replace(target)
    verify(output.parent)


def verify(directory):
    import swift_runtime
    manifest = json.loads((directory / 'maps-build.json').read_text())
    if manifest.get('schema_version') != 'atlas-map-build-v1':
        raise ValueError('Unsupported map worker build')
    actual_files = {'AtlasMap'}
    for resource in ('MapResources', 'AtlasMapRuntime'):
        actual_files.update(str(p.relative_to(directory)) for p in (directory / resource).rglob('*') if p.is_file())
    if actual_files != set(manifest['files']) or not os.access(directory / 'AtlasMap', os.X_OK):
        raise ValueError('Map worker resource membership or executable flag changed')
    for name, digest in manifest['files'].items():
        if Path(name).is_absolute() or '..' in Path(name).parts:
            raise ValueError('Invalid map worker artifact path')
        path = directory / name
        if not path.is_file() or sha(path) != digest:
            raise ValueError('Map worker/resource hash mismatch: ' + name)
    swift_runtime.verify(directory / 'AtlasMap', directory / 'AtlasMapRuntime')
    return manifest


def copy_worker(source, destination):
    manifest = verify(source)
    for name, digest in manifest['inputs'].items():
        if sha(ROOT / name) != digest:
            raise ValueError('Map build inputs changed; rebuild AtlasMap before packaging')
    destination.mkdir(parents=True, exist_ok=True)
    for name in ('AtlasMap', 'AtlasMapRuntime', 'MapResources', 'maps-build.json'):
        path, target = source / name, destination / name
        if path.is_dir():
            shutil.copytree(path, target)
        else:
            shutil.copy2(path, target)
    if verify(destination) != manifest:
        raise ValueError('Map worker changed during copying')


def source_features(source):
    """Osmium's streaming FeatureCollection, or one GeoJSON feature per line."""
    opener = lzma.open if source.suffix == '.xz' else open
    with opener(source, 'rt', encoding='utf-8') as stream:
        while True:
            line = stream.readline(2 * 1024 * 1024 + 1)
            if not line:
                break
            if len(line) > 2 * 1024 * 1024:
                raise ValueError('Source feature exceeds the 2 MiB preparation limit')
            text = line.strip().rstrip(',')
            if text in ('', ']}', '{"type":"FeatureCollection","features":['):
                continue
            value = json.loads(text)
            if value.get('type') != 'Feature':
                raise ValueError('Expected streaming GeoJSON features')
            yield value


def normalized_feature(raw):
    p = raw.get('properties') or {}
    geometry = raw.get('geometry') or {}
    if geometry.get('type') not in ('Point', 'LineString', 'MultiLineString', 'Polygon', 'MultiPolygon'):
        return None
    if p.get('highway'):
        kind = 'street'
    elif p.get('building') not in (None, 'no'):
        kind = 'building'
    elif p.get('natural') == 'water' or p.get('water') or p.get('waterway'):
        kind = 'water'
    elif p.get('leisure') in ('park', 'garden', 'nature_reserve') or p.get('landuse') in ('forest', 'grass', 'recreation_ground'):
        kind = 'park'
    elif p.get('place') in ('neighbourhood', 'suburb', 'quarter'):
        kind = 'neighborhood'
    elif p.get('amenity') in ('school', 'university', 'college'):
        kind = 'campus'
    elif p.get('addr:housenumber'):
        kind = 'address'
    elif p.get('name') or p.get('name:en'):
        kind = 'place'
    else:
        return None
    names = {key: p[key] for key in ('name', 'name:en') if isinstance(p.get(key), str) and
             p[key].strip() and len(p[key].encode('utf-8')) <= 512 and not any(ord(c) < 32 for c in p[key])}
    if kind == 'address' and not names:
        street = ' '.join(str(p[key]) for key in ('addr:housenumber', 'addr:street') if p.get(key))
        address = ', '.join(part for part in (street, p.get('addr:city')) if isinstance(part, str) and part)
        if address and len(address.encode('utf-8')) <= 512 and not any(ord(c) < 32 for c in address):
            names['name'] = address
    result = {'kind': kind, 'names': names, 'geometry': geometry}
    provider_id = raw.get('id', p.get('@id'))
    if isinstance(provider_id, (str, int)) and str(provider_id) and len(str(provider_id)) <= 200 and not any(ord(c) < 32 for c in str(provider_id)):
        result['id'] = 'osm-export-' + str(provider_id)
    else:
        result['id'] = 'osm-content-' + hashlib.sha256(json.dumps(result, sort_keys=True, separators=(',', ':')).encode()).hexdigest()
    return result


def produce(source, output, pack_id, revision, coverage, provenance, fonts):
    font_check(fonts)
    if output.exists():
        raise ValueError('Pack destination already exists; immutable packs are not overwritten')
    if source.stat().st_size > 2 * 1024**3:
        raise ValueError('Source exceeds 2 GiB preparation ceiling')
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='map-pack-', dir=output.parent) as temp:
        stage = Path(temp)
        counts, seen = {}, set()
        with (stage / 'features.geojsonl').open('w', encoding='utf-8') as writer:
            for raw in source_features(source):
                feature = normalized_feature(raw)
                if not feature or feature['id'] in seen:
                    continue
                seen.add(feature['id'])
                counts[feature['kind']] = counts.get(feature['kind'], 0) + 1
                writer.write(json.dumps(feature, ensure_ascii=False, separators=(',', ':')) + '\n')
                if writer.tell() > 3 * 1024**3:
                    raise ValueError('Produced geometry exceeds expanded ceiling')
        if not counts:
            raise ValueError('Source contained no usable detailed map features')
        for name in FONT_FILES:
            shutil.copy2(fonts / name, stage / name)
        shutil.copy2(ROOT / 'contracts/map-pack-v1.style.json', stage / 'style.json')
        (stage / 'data-attribution.txt').write_text(provenance['attribution'] + '\n' + provenance['license'] + '\n' + provenance['url'] + '\n')
        resources = [('features.geojsonl', 'features'), ('NotoSans-Regular.ttf', 'font'),
                     ('LICENSE.txt', 'license'), ('style.json', 'style'), ('data-attribution.txt', 'license')]
        manifest = {'schema_version': 'atlas-map-pack-v1', 'pack_id': pack_id, 'revision': revision,
                    'producer': 'atlas-map-producer-v2', 'coverage': coverage,
                    'feature_coverage': {kind: 'present_not_accuracy_audited' if counts.get(kind) else 'unavailable'
                                         for kind in ('street', 'building', 'water', 'park', 'neighborhood', 'campus', 'address', 'place')},
                    'sources': [dict(provenance, sha256=sha(source))], 'font_postscript_name': 'NotoSans-Regular',
                    'files': [{'path': name, 'role': role, 'bytes': (stage / name).stat().st_size, 'sha256': sha(stage / name)} for name, role in resources]}
        (stage / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
        (stage / 'preparation-counts.json').write_text(json.dumps({'feature_counts': counts, 'quality_gate': 'not_evaluated'}, indent=2) + '\n')
        stage.replace(output)
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='operation', required=True)
    fonts = ROOT / '.local/map-assets/fonts'
    sub.add_parser('prepare-fonts').add_argument('--directory', type=Path, default=fonts)
    build_parser = sub.add_parser('build')
    build_parser.add_argument('--output', type=Path, default=ROOT / '.local/bin/AtlasMap')
    build_parser.add_argument('--fonts', type=Path, default=fonts)
    sub.add_parser('verify').add_argument('--directory', type=Path, default=ROOT / '.local/bin')
    copy = sub.add_parser('copy')
    copy.add_argument('--source', type=Path, default=ROOT / '.local/bin')
    copy.add_argument('--directory', type=Path, required=True)
    sub.add_parser('catalog')
    local = sub.add_parser('produce', help='Produce an offline pack from an explicitly supplied local regional GeoJSON source')
    local.add_argument('--source', type=Path, required=True)
    local.add_argument('--output', type=Path, required=True)
    local.add_argument('--pack-id', required=True)
    local.add_argument('--revision', required=True)
    local.add_argument('--coverage', nargs=4, type=float, metavar=('WEST', 'SOUTH', 'EAST', 'NORTH'), required=True)
    local.add_argument('--source-url', required=True)
    local.add_argument('--source-license', required=True)
    local.add_argument('--attribution', required=True)
    local.add_argument('--fonts', type=Path, default=fonts)
    prepare = sub.add_parser('prepare-region')
    prepare.add_argument('region', choices=sorted(REGIONS))
    prepare.add_argument('--output', type=Path, required=True)
    prepare.add_argument('--source', type=Path, help='Reuse a verified local source; disables source download')
    prepare.add_argument('--fonts', type=Path, default=fonts)
    args = parser.parse_args()
    if args.operation == 'prepare-fonts':
        prepare_fonts(args.directory)
    elif args.operation == 'build':
        build(args.output, args.fonts)
    elif args.operation == 'verify':
        print(json.dumps(verify(args.directory), indent=2))
    elif args.operation == 'copy':
        copy_worker(args.source, args.directory)
    elif args.operation == 'catalog':
        print(json.dumps({'schema_version': 'atlas-map-catalog-v1', 'regions': REGIONS}, indent=2))
    elif args.operation == 'produce':
        coverage = dict(zip(('west', 'south', 'east', 'north'), args.coverage))
        provenance = dict(url=args.source_url, release=args.revision, license=args.source_license, attribution=args.attribution)
        print(json.dumps(produce(args.source, args.output, args.pack_id, args.revision, coverage, provenance, args.fonts), indent=2))
    else:
        region = REGIONS[args.region]
        source = args.source or ROOT / '.local/map-assets' / (args.region + '.geojson.xz')
        if args.source:
            if sha(source) != region['sha256']:
                raise ValueError('Local source differs from frozen public region')
        else:
            download(region['url'], source, region['sha256'], 64 * 1024 * 1024)
        provenance = {key: region[key] for key in ('url', 'release', 'license', 'attribution')}
        print(json.dumps(produce(source, args.output, args.region, 'v1', region['coverage'], provenance, args.fonts), indent=2))


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit('Map preparation failed: ' + str(error))
