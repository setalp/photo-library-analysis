#!/usr/bin/env python3
"""Package and verify the compiled regional recipe; never download map data."""
import argparse
import json
from pathlib import Path
import subprocess
from urllib.parse import parse_qs, urlparse

from artifacts import sha

NAME = 'regional-assets.json'


def compiled(engine):
    result = subprocess.run([str(engine), 'regional-assets-catalog'], check=True,
                            capture_output=True, timeout=15)
    if len(result.stdout) > 65536:
        raise ValueError('Regional preparation catalog exceeds its size bound')
    value = json.loads(result.stdout)
    if value.get('schema_version') != 'regional-preparation-catalog-1':
        raise ValueError('Unsupported regional preparation catalog')
    source = value['source']
    url = urlparse(source['url'])
    if (url.scheme != 'https' or url.hostname != 's3.us-west-2.amazonaws.com'
            or url.username or url.password
            or url.path != '/us-west-2.opendata.source.coop/protomaps/openstreetmap/v4.pmtiles'
            or parse_qs(url.query) != {'versionId': [source['version_id']]}
            or not source['etag'] or source['bytes'] <= 0):
        raise ValueError('Regional source is not the fixed public versioned object')
    if value['grid']['zoom'] != 11 or value['grid']['size'] != 2048 or value['grid']['detail_zoom'] != 15:
        raise ValueError('Unsupported public regional grid policy')
    if value['runtime'] != {
            'network': 'fixed public source ranges during preparation only',
            'external_tool': '/usr/bin/curl', 'analysis_network': False,
            'python_required': False, 'go_required': False}:
        raise ValueError('Regional preparation requires an unsupported runtime')
    if set(value['resources']) != {'NotoSans-Regular.ttf', 'LICENSE.txt', 'style.json'}:
        raise ValueError('Regional preparation resource membership changed')
    return value


def verify_resources(engine, value):
    for name, expected in value['resources'].items():
        path = Path(engine).parent / 'MapResources' / name
        if path.is_symlink() or not path.is_file() or sha(path) != expected:
            raise ValueError('Pinned regional preparation resource changed: ' + name)


def bundle(engine):
    engine = Path(engine)
    value = compiled(engine)
    verify_resources(engine, value)
    (engine.parent / NAME).write_text(json.dumps(value, indent=2, sort_keys=True) + '\n')
    return value


def verify(engine):
    engine = Path(engine)
    path = engine.parent / NAME
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 65536:
        raise ValueError('Missing or invalid regional preparation catalog')
    value = compiled(engine)
    if json.loads(path.read_bytes()) != value:
        raise ValueError('Packaged regional recipe differs from the compiled engine')
    verify_resources(engine, value)
    return {'policy': value['policy'], 'source_version': value['source']['version_id'],
            'grid_zoom': value['grid']['zoom'], 'analysis_network': False,
            'catalog_sha256': sha(path)}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=('bundle', 'verify'))
    parser.add_argument('--engine', required=True, type=Path)
    args = parser.parse_args()
    print(json.dumps(bundle(args.engine) if args.action == 'bundle' else verify(args.engine)))
