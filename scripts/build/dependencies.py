#!/usr/bin/env python3
"""Build the inference package and pinned native framework; resolve with --download."""
import argparse
import json
from pathlib import Path
import subprocess
import checkout_provenance

from artifacts import dependency_products, hashes, read_manifest, sha, toolchain_identity, write_manifest

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = ROOT / 'worker'
CHECKOUTS = PACKAGE / '.build'
SOURCE = CHECKOUTS / 'checkouts/mlx-swift-lm/Libraries/MLXVLM/Models/Gemma4.swift'
PIN = ROOT / 'patches/gemma4-final-prompt-logits.json'
PATCH = ROOT / 'patches/gemma4-final-prompt-logits.patch'
STAMP = ROOT / '.local/prefill-dependency.json'


def cache_matches(saved, inputs, toolchain, root=ROOT):
    if saved.get('inputs') != inputs or saved.get('toolchain') != toolchain:
        return False
    try:
        return saved.get('products') == hashes(root, dependency_products())
    except (OSError, ValueError):
        return False


def build_inputs(root=ROOT):
    names = ['worker/Package.swift', 'worker/Package.resolved',
             'worker/Sources/AtlasInference',
             'patches/gemma4-final-prompt-logits.json', 'patches/gemma4-final-prompt-logits.patch',
             'scripts/build/dependencies.py', 'scripts/build/artifacts.py',
             'scripts/build/checkout_provenance.py']
    checkouts = checkout_provenance.verify(root)
    inputs = hashes(root, names)
    inputs['checkouts'] = checkouts
    inputs['source_sha256'] = sha(root / SOURCE.relative_to(ROOT))
    return inputs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--download', action='store_true')
    args = parser.parse_args()
    pinned = json.loads((PACKAGE / 'Package.resolved').read_text())['pins']
    base = ['xcodebuild', '-scheme', 'LibraryAtlasWorkers', '-configuration', 'Release',
            '-destination', 'platform=macOS,arch=arm64',
            '-derivedDataPath', str(ROOT / '.local/xcode'),
            '-clonedSourcePackagesDirPath', str(CHECKOUTS),
            '-onlyUsePackageVersionsFromResolvedFile', '-skipMacroValidation']
    if args.download:
        subprocess.run(base + ['-resolvePackageDependencies'], cwd=PACKAGE, check=True)
        if json.loads((PACKAGE / 'Package.resolved').read_text())['pins'] != pinned:
            raise SystemExit('Dependency resolution changed pinned versions; inspect Package.resolved.')
    if not SOURCE.is_file():
        raise SystemExit('Missing Swift dependencies. Run sh scripts/bootstrap.sh first.')
    checkout_provenance.verify(ROOT, allow_unpatched=True)
    pin = json.loads(PIN.read_text())
    if sha(SOURCE) in pin.get('superseded_patched_source_sha256', []):
        # An earlier revision of the same patch: restore the locked bytes first.
        subprocess.run(['git', '-C', str(SOURCE.parents[3]), 'checkout', '--',
                        str(SOURCE.relative_to(SOURCE.parents[3]))], check=True)
    if sha(SOURCE) == pin['original_source_sha256']:
        subprocess.run(['patch', '-p1', '--forward', '-i', str(PATCH)],
                       cwd=SOURCE.parents[3], check=True)
    if sha(SOURCE) != pin['patched_source_sha256']:
        raise SystemExit('Gemma source differs from the pinned patch; inspect the dependency checkout.')
    inputs = build_inputs()
    toolchain = toolchain_identity()
    try:
        saved = read_manifest(STAMP)
    except ValueError:
        saved = {}
    if not cache_matches(saved, inputs, toolchain):
        # Source-only edits can use Xcode's incremental graph. Changed output
        # bytes or toolchains require a clean build, so corruption cannot become
        # the next verified baseline merely because it has a newer timestamp.
        clean = not cache_matches(saved, saved.get('inputs'), toolchain)
        subprocess.run(base + ['-skipPackageUpdates', '-jobs', '2']
                       + (['clean'] if clean else []) + ['build'], cwd=PACKAGE, check=True)
        if build_inputs() != inputs:
            raise ValueError('Inference package inputs changed while compiling; rebuild')
        write_manifest(STAMP, {'inputs': inputs, 'toolchain': toolchain,
                              'products': hashes(ROOT, dependency_products()),
                              'source_sha256': sha(SOURCE),
                              'patch_sha256': sha(PATCH)})
    print('Pinned inference executable, resources, and native framework verified.')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
