#!/usr/bin/env python3
"""Prepare the default animal/map seeds every normal app build includes.

`fetch` (bootstrap) downloads the pinned animal weight and converts it to Core
ML. `seed` (build) has the built engine produce one fixed public map grid cell
from the immutable regional source, then turns both into the verified seed
catalog. Finished work is reused: after the first build neither step needs the
network. Runs prepare further map regions themselves, around the library's own
photos; the seed cell only guarantees a working map setup.
"""
import argparse
import importlib.metadata
import json
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts/evaluation'))

import analysis_assets
import animal_identity
import maps

INPUTS = ROOT / '.local/analysis-inputs'
SEEDS = ROOT / '.local/analysis-seeds'
WEIGHT = INPUTS / 'animal/pytorch_model.bin'
ANIMAL = INPUTS / 'animal/body-v1'
GRID = (1438, 913)  # central Mumbai in the public z11 grid
PACK = INPUTS / 'maps' / ('protomaps-grid-v1-11-%d-%d' % GRID)
WEIGHT_URL = 'https://huggingface.co/%s/resolve/%s/pytorch_model.bin' % (
    animal_identity.MODEL, animal_identity.REVISION)
CONVERTER_PYTHON = '3.12'


def toolchain_present():
    try:
        return all(importlib.metadata.version(name) == version
                   for name, version in animal_identity.TOOLCHAIN.items())
    except importlib.metadata.PackageNotFoundError:
        return False


def convert():
    """Run the pinned converter here, or in a throwaway uv environment."""
    script = str(ROOT / 'scripts/evaluation/animal_identity.py')
    arguments = [script, 'convert', '--weight', str(WEIGHT), '--output', str(ANIMAL), '--crop', 'body']
    if toolchain_present():
        command = [sys.executable] + arguments
    else:
        uv = shutil.which('uv')
        if not uv:
            pins = ' '.join('%s==%s' % item for item in animal_identity.TOOLCHAIN.items())
            raise ValueError('Animal model conversion needs uv (https://docs.astral.sh/uv/) '
                             'or a Python with ' + pins +
                             '. Set ATLAS_DIAGNOSTIC_BUILD=1 to build without the animal model.')
        command = [uv, 'run', '--no-project', '--python', CONVERTER_PYTHON]
        for item in animal_identity.TOOLCHAIN.items():
            command += ['--with', '%s==%s' % item]
        # coremltools 8.3 predates NumPy 2 support in its converters.
        command += ['--with', 'numpy<2', 'python'] + arguments
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL)


def fetch():
    if not (ANIMAL / 'manifest.json').is_file():
        maps.download(WEIGHT_URL, WEIGHT, animal_identity.WEIGHT_SHA, animal_identity.WEIGHT_BYTES)
        if ANIMAL.exists():
            shutil.rmtree(ANIMAL)
        convert()
    return {'animal_manifest': str(ANIMAL / 'manifest.json')}


def map_pack(engine):
    if (PACK / 'manifest.json').is_file():
        return
    if PACK.exists():
        shutil.rmtree(PACK)
    PACK.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run([str(Path(engine).resolve()), 'prepare-regional-pack',
                    '--grid-x', str(GRID[0]), '--grid-y', str(GRID[1]),
                    '--resources', str(ROOT / '.local/bin/MapResources'),
                    '--cache', str(INPUTS / 'maps/ranges'), '--output', str(PACK)],
                   check=True, stdout=subprocess.DEVNULL, timeout=600)


def seed(engine):
    """Reuse seeds the current engine still accepts; otherwise rebuild them."""
    if SEEDS.exists():
        try:
            analysis_assets.validate_engine(SEEDS, engine)
            return {'seeds': str(SEEDS), 'reused': True}
        except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
            shutil.rmtree(SEEDS)
    if not (ANIMAL / 'manifest.json').is_file():
        raise ValueError('The default animal model is not prepared; run sh scripts/bootstrap.sh')
    map_pack(engine)
    analysis_assets.prepare(ANIMAL / 'manifest.json', [PACK], SEEDS, engine)
    return {'seeds': str(SEEDS), 'reused': False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest='action', required=True)
    actions.add_parser('fetch')
    actions.add_parser('seed').add_argument('--engine', type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(fetch() if args.action == 'fetch' else seed(args.engine), indent=2))


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        raise SystemExit('Default analysis asset preparation failed: ' + str(error)) from error
