#!/usr/bin/env python3
"""Verify a packaged app without its source checkout, build cache, or model weights."""
import argparse
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess

from artifacts import ADAPTERS, read_manifest, sha, verify_packaged_adapter
import swift_runtime
import maps
import analysis_assets
import regional_assets

MACHO_MAGIC = {bytes.fromhex(value) for value in
               ('cffaedfe', 'feedfacf', 'cefaedfe', 'feedface', 'cafebabe', 'bebafeca', 'cafebabf', 'bfbafeca')}


def app_files(app):
    files = {}
    for path in sorted(app.rglob('*')):
        relative = path.relative_to(app).as_posix()
        if path.is_symlink():
            if not path.resolve().is_relative_to(app.resolve()):
                raise ValueError('App contains an external symlink: ' + relative)
            files[relative] = {'symlink': os.readlink(path)}
        elif path.is_file():
            files[relative] = {'sha256': sha(path), 'executable': bool(path.stat().st_mode & 0o111)}
    return files


def version_tuple(value):
    return tuple(int(part) for part in value.split('.'))


def verify_macho(path, allow_universal=False):
    architectures = subprocess.check_output(['lipo', '-archs', str(path)], text=True).split()
    if 'arm64' not in architectures or (not allow_universal and architectures != ['arm64']):
        raise ValueError(f'Expected ARM64-only code: {path}: {architectures}')
    commands = subprocess.check_output(['otool', '-arch', 'arm64', '-l', str(path)], text=True)
    # Apple's compatibility libraries can contain both macOS and Catalyst load
    # commands in one ARM64 slice. Only the macOS deployment target applies here.
    versions = re.findall(r'cmd LC_BUILD_VERSION\s+cmdsize \d+\s+platform (\S+)\s+minos (\d+(?:\.\d+)*)', commands)
    minimums = [minimum for platform, minimum in versions if platform.lower() in ('1', 'macos')]
    if 'LC_BUILD_VERSION' in commands:
        if not minimums:
            raise ValueError('Code is not built for macOS: ' + str(path))
    else:
        minimums = re.findall(r'cmd LC_VERSION_MIN_MACOSX\s+cmdsize \d+\s+version (\d+(?:\.\d+)*)', commands)
    if not minimums or any(version_tuple(minimum) > (15, 0, 0) for minimum in minimums):
        raise ValueError('Code requires newer than macOS 15 or has no deployment target: ' + str(path))
    linked = subprocess.check_output(['otool', '-arch', 'arm64', '-L', str(path)], text=True)
    dependencies = [line.strip().split(' (compatibility version', 1)[0]
                    for line in linked.splitlines()[1:] if line.strip()]
    paths = re.findall(r'cmd LC_RPATH\s+cmdsize \d+\s+path (.*?) \(offset', commands)
    for dependency in dependencies:
        if dependency.startswith('/') and not dependency.startswith(('/usr/lib/', '/System/Library/')):
            raise ValueError(f'Nonportable library dependency in {path.name}: {dependency}')
    for search in paths:
        if not search.startswith(('@loader_path', '@executable_path', '/usr/lib/', '/System/Library/')):
            raise ValueError(f'Nonportable runtime search path in {path.name}: {search}')
    subprocess.run(['codesign', '--verify', '--strict', str(path)], check=True, capture_output=True)


def verify(app, manifest_path=None):
    app = app.resolve()
    info = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
    if info.get('LSMinimumSystemVersion') != '15.0':
        raise ValueError('The app must declare macOS 15.0 as its minimum OS')
    if not re.fullmatch(r'\d+(?:\.\d+){0,2}', info.get('CFBundleShortVersionString', '')):
        raise ValueError('Invalid app version for distribution')
    executable_name = info.get('CFBundleExecutable', '')
    if not executable_name or Path(executable_name).name != executable_name:
        raise ValueError('Invalid app executable name')
    main = app / 'Contents/MacOS' / executable_name
    resources = app / 'Contents/Resources'
    engine = resources / 'Engine'
    if (engine / 'development-model-path.txt').exists():
        raise ValueError('App contains a developer-specific model path')
    model = read_manifest(engine / 'development-model.json')
    if not model.get('revision') or not model.get('files'):
        raise ValueError('Missing pinned model download manifest')
    files = app_files(app)
    if any(name.endswith(('.safetensors', '.dylib.original')) for name in files):
        raise ValueError('App contains model weights or obsolete signing backups')
    for required in ('README.md', 'ThirdPartyLicenses/index.json'):
        if not (resources / required).is_file():
            raise ValueError('Missing distribution notice: ' + required)
    for kind in ADAPTERS:
        verify_packaged_adapter(engine, kind)
    maps.verify(engine)
    regional_setup = regional_assets.verify(engine / 'library-atlas')
    rust = engine / 'library-atlas'
    build = read_manifest(engine / 'engine-build.json')
    if build.get('engine_sha256') != sha(rust):
        raise ValueError('Packaged Rust engine does not match its saved hash')
    actual = json.loads(subprocess.check_output([str(rust), '--build-info'], timeout=10))
    if actual != {key: value for key, value in build.items() if key != 'engine_sha256'}:
        raise ValueError('Packaged Rust source manifest differs from the executable')
    asset_setup = analysis_assets.verify_distribution(resources, rust)
    swift_runtime.verify(main, app / 'Contents/Frameworks', resources / 'swift-runtime.json')
    # The Rust binary must also have a closed, system-only dependency graph.
    swift_runtime.verify(rust, app / 'Contents/Frameworks', resources / 'swift-runtime.json')
    runtime_directories = {app / 'Contents/Frameworks'}
    runtime_directories.add(engine / 'AtlasMapRuntime')
    runtime_directories.update(engine / (worker + 'Runtime') for worker, _, _ in ADAPTERS.values())
    machos = []
    for relative, record in files.items():
        if 'symlink' in record:
            continue
        path = app / relative
        with path.open('rb') as source:
            magic = source.read(4)
        if magic in MACHO_MAGIC:
            runtime_library = (path.parent in runtime_directories and path.name.startswith('libswift')
                               and path.suffix == '.dylib')
            verify_macho(path, allow_universal=runtime_library)
            machos.append(relative)
    for required in (main, rust, engine / 'AtlasNative', engine / 'AtlasInference', engine / 'AtlasMap'):
        if required.relative_to(app).as_posix() not in machos:
            raise ValueError('Missing executable Mach-O: ' + str(required))
    subprocess.run(['codesign', '--verify', '--deep', '--strict', str(app)], check=True, capture_output=True)
    if manifest_path is not None:
        manifest = read_manifest(manifest_path)
        if manifest.get('version') != 'atlas-app-distribution-1' or manifest.get('files') != files:
            raise ValueError('App files differ from the final distribution manifest')
    return {'app_version': info['CFBundleShortVersionString'], 'architecture': 'arm64',
            'minimum_macos': '15.0', 'minimum_memory_gb': 16,
            'signing': 'ad-hoc; not notarized', 'machos': machos,
            'engine_source_digest': build['source_digest'], 'model_revision': model['revision'],
            'analysis_assets': asset_setup, 'regional_preparation': regional_setup}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('app', type=Path)
    parser.add_argument('--manifest', type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(verify(args.app, args.manifest), indent=2))
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        raise SystemExit('App verification failed: ' + str(error)) from error
