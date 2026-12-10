#!/usr/bin/env python3
"""Copy dependency license and notice files into the downloadable application."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import checkout_provenance
import maps

ROOT = Path(__file__).resolve().parents[2]


def notices(source):
    for path in sorted(source.rglob('*')):
        relative = path.relative_to(source)
        if any(part.startswith('.') for part in relative.parts):
            continue
        name = path.name.upper()
        if path.is_file() and (name.startswith(('LICENSE', 'LICENCE', 'COPYING', 'NOTICE', 'COPYRIGHT'))
                               or 'LICENSES' in relative.parts):
            yield path


def copy_notices(source, destination):
    copied = []
    for path in notices(source):
        relative = path.relative_to(source)
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(path, target)
        copied.append(relative.as_posix())
    return copied


def collect(destination):
    destination.mkdir(parents=True, exist_ok=False)
    packages = []
    directories = checkout_provenance.checkout_directories(ROOT / 'worker/.build/checkouts')
    for pin in json.loads((ROOT / 'worker/Package.resolved').read_text())['pins']:
        name = pin['identity']
        source = directories.get(name.casefold())
        if source is None:
            raise ValueError(f'Missing Swift dependency checkout: {name}; run bootstrap')
        files = copy_notices(source, destination / 'Swift' / name)
        if not files:
            raise ValueError('No license/notice files found for Swift dependency: ' + name)
        packages.append(dict(ecosystem='Swift', name=name, repository=pin['location'],
                             revision=pin['state']['revision'], notices=files))
    metadata = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--offline', '--locked', '--format-version', '1',
         '--filter-platform', 'aarch64-apple-darwin'], cwd=ROOT))
    for package in metadata['packages']:
        if package['source'] is None:
            continue
        name = package['name'] + '-' + package['version']
        source = Path(package['manifest_path']).parent
        files = copy_notices(source, destination / 'Rust' / name)
        license_file = package.get('license_file')
        if license_file and license_file not in files:
            path = source / license_file
            target = destination / 'Rust' / name / path.name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, target)
            files.append(target.name)
        if not files:
            raise ValueError('No license/notice files found for Rust dependency: ' + name)
        packages.append(dict(ecosystem='Rust', name=name, repository=package.get('repository'),
                             license=package.get('license'), notices=files))
    font_source = ROOT / '.local/bin/MapResources'
    maps.font_check(font_source)
    font_destination = destination / 'Maps'
    font_destination.mkdir()
    shutil.copy2(font_source / 'LICENSE.txt', font_destination / 'NotoSans-LICENSE.txt')
    packages.append(dict(ecosystem='Maps', name='Noto Sans',
                         repository='https://github.com/notofonts/noto-fonts',
                         revision=maps.FONT_REVISION, license='OFL-1.1',
                         notices=['Maps/NotoSans-LICENSE.txt']))
    (destination / 'index.json').write_text(json.dumps(packages, indent=2) + '\n')


if __name__ == '__main__':
    try:
        collect(Path(sys.argv[1]))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
