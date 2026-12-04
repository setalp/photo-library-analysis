#!/usr/bin/env python3
"""Reject a stale engine before packaging, using its compile-time input manifest."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]


def current_inputs(root):
    paths = ['Cargo.toml', 'Cargo.lock', 'build.rs', 'data/places.zip']
    for directory in ('src', 'contracts'):
        paths += [p.relative_to(root).as_posix() for p in (root / directory).rglob('*')
                  if p.is_file() and not any(part.startswith('.') for part in p.relative_to(root).parts)]
    return {p: hashlib.sha256((root / p).read_bytes()).hexdigest() for p in sorted(paths)}


def verify(manifest, root=ROOT):
    files = current_inputs(root)
    digest = hashlib.sha256()
    for name, value in files.items():
        digest.update(name.encode() + b'\0' + value.encode() + b'\0')
    if (manifest.get('version') != 'atlas-engine-build-1'
            or manifest.get('files') != files
            or manifest.get('source_digest') != digest.hexdigest()):
        raise ValueError('Rust engine is stale. Run cargo build --release --offline --locked before packaging.')


def inspect_engine(engine, root=ROOT):
    before = hashlib.sha256(engine.read_bytes()).hexdigest()
    manifest = json.loads(subprocess.check_output([str(engine.resolve()), '--build-info'], timeout=10))
    verify(manifest, root)
    after = hashlib.sha256(engine.read_bytes()).hexdigest()
    if before != after:
        raise ValueError('Engine changed during verification; rebuild the package.')
    return dict(manifest, engine_sha256=after)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--engine', type=Path, default=ROOT / 'target/release/library-atlas')
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    try:
        manifest = inspect_engine(args.engine)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(f'Cannot package engine: {error}') from error
    if args.output:
        args.output.write_text(json.dumps(manifest, indent=2) + '\n')
    print('Engine build inputs and binary verified.')
