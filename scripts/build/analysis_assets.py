#!/usr/bin/env python3
"""Prepare/copy verified local setup seeds; this tool never downloads assets.

Normal distributions require seeds. ATLAS_DIAGNOSTIC_BUILD=1 explicitly permits
a source-development app without them; it cannot silently report setup ready.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from artifacts import sha

SCHEMA = 'analysis-asset-seeds-1'
DISTRIBUTION_SCHEMA = 'analysis-assets-distribution-1'
CATALOG = 'catalog.json'
MAX_ANIMAL_BYTES = 512 * 1024 * 1024
MAX_MAP_BYTES = 4 * 1024 * 1024 * 1024


def safe(root, relative):
    if not isinstance(relative, str) or not relative:
        raise ValueError('Missing relative asset path')
    path = Path(relative)
    if path.is_absolute() or any(p in ('', '.', '..') for p in relative.split('/')) or '\\' in relative:
        raise ValueError('Unsafe relative asset path: ' + relative)
    current = root
    for part in path.parts:
        current = current / part
        if current.is_symlink():
            raise ValueError('Asset symlinks are unsupported: ' + relative)
    if not current.resolve().is_relative_to(root.resolve()):
        raise ValueError('Asset path escapes its bundle')
    return current


def read(path, maximum=256 * 1024):
    if not path.is_file() or path.is_symlink() or path.stat().st_size > maximum:
        raise ValueError('Missing, linked, or oversized asset manifest: ' + str(path))
    with path.open('rb') as source:
        body = source.read(maximum + 1)
    if len(body) > maximum:
        raise ValueError('Asset manifest changed beyond its limit')
    value = json.loads(body)
    if not isinstance(value, dict):
        raise ValueError('Asset manifest must be an object')
    return value


def digest(value):
    if not isinstance(value, str) or not re.fullmatch('[0-9a-f]{64}', value):
        raise ValueError('Invalid asset SHA-256 pin')
    return value


def manifest_files(directory, manifest, limit):
    entries = manifest.get('files')
    if not isinstance(entries, list) or not 1 <= len(entries) <= 64:
        raise ValueError('Asset manifest requires 1–64 files')
    names, folded, total = set(), set(), 0
    for entry in entries:
        name = entry['path']
        path = safe(directory, name)
        size = entry['bytes']
        if not isinstance(size, int) or isinstance(size, bool) or size < 0:
            raise ValueError('Invalid asset size')
        if name.casefold() in folded:
            raise ValueError('Duplicate/case-conflicting asset file')
        folded.add(name.casefold())
        names.add(name)
        total += size
        if total > limit or not path.is_file() or path.stat().st_size != size:
            raise ValueError('Asset size or storage bound mismatch: ' + name)
        if sha(path) != digest(entry['sha256']):
            raise ValueError('Asset file hash mismatch: ' + name)
    return names


def notice(animal, packs):
    model_id = animal['model_id']
    repository = 'https://huggingface.co/' + model_id
    lines = [
        'Library Atlas — local noncommercial review assets', '',
        'These prepared assets are included for this local review build. Their inclusion',
        'is not a grant of commercial distribution rights or an accuracy certification.', '',
        'Animal model: ' + model_id,
        'Upstream repository: ' + repository,
        'Upstream revision: ' + animal['revision'],
        'Source weights SHA-256: ' + animal['source_weight_sha256'],
        'License: ' + animal['license'],
    ]
    if animal['license'].casefold() == 'cc-by-nc-4.0':
        lines += ['License terms: https://creativecommons.org/licenses/by-nc/4.0/',
                  'Noncommercial restriction applies; do not publish this as an unrestricted commercial bundle.']
    if model_id == 'BVRA/MegaDescriptor-T-224':
        lines += ['Attribution: Vojtech Cermak, Lukas Picek, Lukas Adam, Kostas Papafitsoros.',
                  'WildlifeDatasets: An Open-Source Toolkit for Animal Re-Identification, WACV 2024.',
                  'Architecture: Swin-T (MegaDescriptor-T-224).']
    lines += ['Changes: converted to a Core ML embedding package with body-crop input.',
              'Preprocessing: ' + animal['preprocessing'],
              'Identity and household predictions are provisional; held-out accuracy is not established.', '']
    for relative, pack in packs:
        lines += ['Map region: ' + pack['pack_id'], 'Map revision: ' + pack['revision'],
                  'Coverage: ' + json.dumps(pack['coverage'], sort_keys=True)]
        for source in pack['sources']:
            lines += [source['attribution'], 'Source: ' + source['url'],
                      'Release: ' + source['release'], 'License: ' + source['license']]
            if 'ODbL-1.0' in source['license']:
                lines.append('License terms: https://opendatacommons.org/licenses/odbl/1-0/')
        lines += ['Included map/font notices: ' + ', '.join(relative + '/' + f['path']
                   for f in pack['files'] if f.get('role') == 'license'), '']
    return '\n'.join(lines) + '\n'


def verify(directory):
    directory = Path(directory)
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError('Seed directory must be an ordinary directory')
    catalog = read(directory / CATALOG)
    if set(catalog) != {'schema_version', 'animal_manifest', 'animal_manifest_sha256', 'map_packs'} or catalog['schema_version'] != SCHEMA:
        raise ValueError('Unsupported analysis asset seed catalog')
    animal_path = safe(directory, catalog['animal_manifest'])
    if sha(animal_path) != digest(catalog['animal_manifest_sha256']):
        raise ValueError('Animal manifest hash mismatch')
    animal = read(animal_path, 128 * 1024)
    if animal.get('version') != 'animal-embedding-coreml-1' or animal.get('crop') != 'body':
        raise ValueError('Seed model must implement the body embedding contract')
    if not isinstance(animal.get('license'), str) or not animal['license'] or not re.fullmatch('[0-9a-f]{40}', animal.get('revision', '')):
        raise ValueError('Seed animal model lacks license/revision provenance')
    if not re.fullmatch('[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+', animal.get('model_id', '')):
        raise ValueError('Seed animal model requires a pinned upstream repository identity')
    digest(animal.get('source_weight_sha256'))
    animal_files = manifest_files(animal_path.parent, animal, MAX_ANIMAL_BYTES)
    package = safe(animal_path.parent, animal['package'])
    if not package.is_dir() or any(not safe(animal_path.parent, n).is_relative_to(package) for n in animal_files):
        raise ValueError('Animal files must be within their declared package')
    if {p.relative_to(animal_path.parent).as_posix() for p in package.rglob('*') if p.is_file()} != animal_files:
        raise ValueError('Animal package contains unpinned files')
    expected = {CATALOG, 'NOTICE.txt', catalog['animal_manifest']}
    expected.update((animal_path.parent.relative_to(directory) / p).as_posix() for p in animal_files)
    entries = catalog['map_packs']
    if not isinstance(entries, list) or not 1 <= len(entries) <= 64:
        raise ValueError('Seed catalog needs at least one regional map pack')
    packs = []
    seen = set()
    for entry in entries:
        if not isinstance(entry, dict) or set(entry) != {'path', 'manifest_sha256'} or not isinstance(entry['path'], str) or entry['path'].casefold() in seen:
            raise ValueError('Invalid or duplicate map seed')
        seen.add(entry['path'].casefold())
        root = safe(directory, entry['path'])
        manifest = safe(root, 'manifest.json')
        if sha(manifest) != digest(entry['manifest_sha256']):
            raise ValueError('Map manifest hash mismatch')
        pack = read(manifest)
        if pack.get('schema_version') != 'atlas-map-pack-v1' or not pack.get('sources'):
            raise ValueError('Unsupported map seed or missing provenance')
        roles = {f.get('role') for f in pack['files']}
        if not {'features', 'font', 'style', 'license'} <= roles:
            raise ValueError('Map seed lacks map/font resources or notices')
        files = manifest_files(root, pack, MAX_MAP_BYTES)
        expected.add(entry['path'] + '/manifest.json')
        expected.update(entry['path'] + '/' + p for p in files)
        packs.append((entry['path'], pack))
    actual = set()
    for path in directory.rglob('*'):
        if path.is_symlink():
            raise ValueError('Seed bundle contains a symlink')
        if path.is_file():
            actual.add(path.relative_to(directory).as_posix())
        elif not path.is_dir():
            raise ValueError('Seed bundle contains a special file')
    if actual != expected:
        raise ValueError('Seed bundle contains missing or unlisted files')
    if (directory / 'NOTICE.txt').read_text() != notice(animal, packs):
        raise ValueError('Seed attribution notice does not match its assets')
    return catalog


def validate_engine(directory, engine):
    catalog = verify(directory)
    with tempfile.TemporaryDirectory(prefix='atlas-seed-validation-') as temp:
        args = [str(Path(engine).resolve()), 'install-analysis-assets', '--root', temp,
                '--animal-manifest', str(safe(directory, catalog['animal_manifest']))]
        for pack in catalog['map_packs']:
            args += ['--map-pack', str(safe(directory, pack['path']))]
        try:
            result = subprocess.run(args, check=True, capture_output=True, text=True, timeout=240)
        except subprocess.CalledProcessError as error:
            raise ValueError('Engine rejected seed setup: ' + (error.stderr or str(error))[-2000:]) from error
        status = json.loads(result.stdout)
        if status.get('schema_version') != 'analysis-assets-1' or status.get('ready') is not True:
            raise ValueError('Bundled seed assets did not produce ready engine setup')
    return status


def copy_declared(manifest, destination):
    value = read(manifest)
    destination.mkdir(parents=True)
    shutil.copy2(manifest, destination / 'manifest.json')
    limit = MAX_ANIMAL_BYTES if value.get('version') == 'animal-embedding-coreml-1' else MAX_MAP_BYTES
    for name in sorted(manifest_files(manifest.parent, value, limit)):
        target = safe(destination, name)
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(safe(manifest.parent, name), target)
    return value


def prepare(animal_manifest, map_packs, output, engine):
    output = Path(output)
    if output.exists():
        raise ValueError('Seed output already exists; choose a fresh directory')
    if not map_packs:
        raise ValueError('A normal seed bundle requires regional map data')
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='analysis-seed-stage-', dir=output.parent) as temp:
        stage = Path(temp) / 'seeds'
        stage.mkdir()
        animal = copy_declared(Path(animal_manifest), stage / 'Animal')
        catalog = {'schema_version': SCHEMA, 'animal_manifest': 'Animal/manifest.json',
                   'animal_manifest_sha256': sha(stage / 'Animal/manifest.json'), 'map_packs': []}
        packs = []
        for source in map_packs:
            source = Path(source)
            manifest = read(source / 'manifest.json')
            identifier = manifest.get('pack_id', '')
            if not re.fullmatch('[A-Za-z0-9_-]+', identifier):
                raise ValueError('Invalid map seed identity')
            relative = 'Maps/' + identifier
            pack = copy_declared(source / 'manifest.json', stage / relative)
            catalog['map_packs'].append({'path': relative, 'manifest_sha256': sha(stage / relative / 'manifest.json')})
            packs.append((relative, pack))
        (stage / CATALOG).write_text(json.dumps(catalog, indent=2) + '\n')
        (stage / 'NOTICE.txt').write_text(notice(animal, packs))
        validate_engine(stage, engine)
        stage.replace(output)
    return verify(output)


def copy(source, destination, engine):
    source, destination = Path(source), Path(destination)
    catalog = verify(source)
    if destination.exists():
        raise ValueError('Analysis asset bundle destination already exists')
    shutil.copytree(source, destination)
    if verify(destination) != catalog:
        raise ValueError('Seed catalog changed during copy')
    status = validate_engine(destination, engine)
    return {'schema_version': DISTRIBUTION_SCHEMA, 'state': 'bundled',
            'catalog_sha256': sha(destination / CATALOG),
            'scope': 'local-noncommercial-review',
            'engine_validation': {'engine_sha256': sha(Path(engine)), 'ready': status['ready']}}


def bundle(resources, engine, source=None, diagnostic=False):
    resources = Path(resources)
    if source is None:
        if not diagnostic:
            raise ValueError('Normal builds need prepared analysis assets (build_app.sh prepares the defaults, or set ATLAS_PREPARED_ASSETS). Use ATLAS_DIAGNOSTIC_BUILD=1 only for a diagnostic app without automatic asset setup.')
        status = {'schema_version': DISTRIBUTION_SCHEMA, 'state': 'unavailable',
                  'reason': 'Diagnostic build lacks bundled analysis assets; new analysis setup cannot finish.'}
    else:
        status = copy(source, resources / 'AnalysisAssets', engine)
        licenses = resources / 'ThirdPartyLicenses'
        target = licenses / 'AnalysisAssets'
        target.mkdir()
        shutil.copy2(resources / 'AnalysisAssets/NOTICE.txt', target / 'NOTICE.txt')
        index = read_array(licenses / 'index.json')
        index.append({'ecosystem': 'Analysis assets', 'name': 'Prepared local analysis seeds',
                      'scope': status['scope'], 'notices': ['AnalysisAssets/NOTICE.txt']})
        (licenses / 'index.json').write_text(json.dumps(index, indent=2) + '\n')
    (resources / 'analysis-assets-distribution.json').write_text(json.dumps(status, indent=2) + '\n')
    return status


def read_array(path):
    value = json.loads(path.read_text())
    if not isinstance(value, list):
        raise ValueError('Distribution license index must be an array')
    return value


def verify_distribution(resources, engine):
    resources = Path(resources)
    path = resources / 'analysis-assets-distribution.json'
    if not path.exists():
        # Portable validation still supports older apps; absence is never ready.
        if (resources / 'AnalysisAssets').exists():
            raise ValueError('Bundled analysis assets lack their distribution record')
        return {'state': 'unavailable', 'reason': 'No bundled analysis asset setup in this distribution.'}
    value = read(path)
    if value.get('schema_version') != DISTRIBUTION_SCHEMA:
        raise ValueError('Unsupported analysis asset distribution record')
    if value.get('state') == 'unavailable':
        if (resources / 'AnalysisAssets').exists() or not value.get('reason'):
            raise ValueError('Invalid diagnostic asset distribution')
        return value
    if value.get('state') != 'bundled' or value.get('scope') != 'local-noncommercial-review':
        raise ValueError('Invalid analysis asset distribution scope')
    directory = resources / 'AnalysisAssets'
    verify(directory)
    if value.get('catalog_sha256') != sha(directory / CATALOG) or value.get('engine_validation') != {'engine_sha256': sha(Path(engine)), 'ready': True}:
        raise ValueError('Seed catalog/engine differs from its validated distribution')
    if (resources / 'ThirdPartyLicenses/AnalysisAssets/NOTICE.txt').read_bytes() != (directory / 'NOTICE.txt').read_bytes():
        raise ValueError('Missing or changed bundled asset notice')
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest='action', required=True)
    p = actions.add_parser('prepare')
    p.add_argument('--animal-manifest', type=Path, required=True)
    p.add_argument('--map-pack', type=Path, action='append', required=True)
    p.add_argument('--output', type=Path, required=True)
    p.add_argument('--engine', type=Path, required=True)
    p = actions.add_parser('bundle')
    p.add_argument('--resources', type=Path, required=True)
    p.add_argument('--engine', type=Path, required=True)
    p.add_argument('--source', type=Path, default=os.environ.get('ATLAS_PREPARED_ASSETS'))
    p.add_argument('--diagnostic', action='store_true', default=os.environ.get('ATLAS_DIAGNOSTIC_BUILD') == '1')
    p = actions.add_parser('verify')
    p.add_argument('directory', type=Path)
    args = parser.parse_args()
    if args.action == 'prepare':
        value = prepare(args.animal_manifest, args.map_pack, args.output, args.engine)
    elif args.action == 'bundle':
        value = bundle(args.resources, args.engine, args.source, args.diagnostic)
    else:
        value = verify(args.directory)
    print(json.dumps(value, indent=2))


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        raise SystemExit('Analysis asset packaging failed: ' + str(error)) from error
