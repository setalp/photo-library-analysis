#!/usr/bin/env python3
"""Embed Swift backdeployment libraries and verify their local dependency closure."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess


def libraries(directory):
    return {p.name: hashlib.sha256(p.read_bytes()).hexdigest()
            for p in sorted(directory.glob('*.dylib'))}


def load_commands(binary):
    linked = subprocess.check_output(['otool', '-L', str(binary)], text=True)
    dependencies = [line.strip().split(' (compatibility version', 1)[0]
                    for line in linked.splitlines()[1:] if line.strip()]
    commands = subprocess.check_output(['otool', '-l', str(binary)], text=True)
    paths = re.findall(r'cmd LC_RPATH\s+cmdsize \d+\s+path (.*?) \(offset', commands)
    return dependencies, paths


def verify(executable, directory, manifest_path=None):
    manifest = json.loads((manifest_path or directory / 'manifest.json').read_text())
    if manifest != {'version': 'atlas-swift-runtime-1', 'libraries': libraries(directory)}:
        raise ValueError(f'Swift runtime libraries changed: {directory}')
    executable = executable.resolve()
    directory = directory.resolve()
    _, inherited = load_commands(executable)
    pending, seen = [executable], set()
    while pending:
        binary = pending.pop()
        if binary in seen:
            continue
        seen.add(binary)
        dependencies, paths = load_commands(binary)
        def expand(path, loader):
            return Path(path.replace('@loader_path', str(loader))
                        .replace('@executable_path', str(executable.parent)))
        for dependency in dependencies:
            if dependency.startswith(('/usr/lib/', '/System/Library/')):
                continue
            if dependency.startswith('@rpath/'):
                search = [(path, binary.parent) for path in paths]
                search += [(path, executable.parent) for path in inherited]
                candidates = [expand(path, loader) / dependency[len('@rpath/'):]
                              for path, loader in search]
            else:
                candidates = [expand(dependency, binary.parent)]
            target = next((p.resolve() for p in candidates
                           if p.is_file() and p.resolve().parent == directory), None)
            if target is None:
                raise ValueError(f'Unbundled runtime dependency in {binary.name}: {dependency}')
            pending.append(target)


def embed(executable, directory, manifest_path=None):
    directory.mkdir(parents=True, exist_ok=False)
    subprocess.run(['xcrun', 'swift-stdlib-tool', '--copy', '--platform', 'macosx',
                    '--scan-executable', str(executable), '--destination', str(directory),
                    '--sign', '-'], check=True)
    for backup in directory.glob('*.dylib.original'):
        backup.unlink()
    manifest_path = manifest_path or directory / 'manifest.json'
    manifest_path.parent.mkdir(parents=True, exist_ok=True)
    manifest_path.write_text(json.dumps(
        {'version': 'atlas-swift-runtime-1', 'libraries': libraries(directory)}, indent=2) + '\n')
    verify(executable, directory, manifest_path)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('embed', 'verify'))
    parser.add_argument('executable', type=Path)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--manifest', type=Path, help='Manifest location outside a code-only bundle directory')
    args = parser.parse_args()
    try:
        (embed if args.operation == 'embed' else verify)(args.executable, args.directory, args.manifest)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
