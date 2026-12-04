#!/usr/bin/env python3
"""Stage the inference executable and resources from the verified package build."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import swift_runtime
import dependencies

from artifacts import (
    BUNDLES, INFERENCE_SOURCES, PRODUCTS,
    adapter_inputs, install_adapter, read_manifest, record_adapter,
)

ROOT = Path(__file__).resolve().parents[2]


def build(root=ROOT):
    subprocess.run([sys.executable, str(root / 'scripts/build/dependencies.py')], check=True)
    products = root / PRODUCTS
    output = root / '.local/bin'
    output.mkdir(parents=True, exist_ok=True)
    inputs = adapter_inputs(root, 'inference')
    dependency = read_manifest(root / '.local/prefill-dependency.json')
    if not dependencies.cache_matches(
            dependency, dependencies.build_inputs(root), dependency.get('toolchain'), root):
        raise ValueError('Inference package sources or products changed after compilation; rebuild')
    source_hashes = {name: inputs['native/' + name] for name in INFERENCE_SOURCES}
    with tempfile.TemporaryDirectory(prefix='inference-stage-', dir=output.parent) as directory:
        stage = Path(directory)
        shutil.copy2(products / 'AtlasInference', stage / 'AtlasInference')
        for name in BUNDLES:
            shutil.copytree(products / name, stage / name)
        swift_runtime.embed(stage / 'AtlasInference', stage / 'AtlasInferenceRuntime')
        record_adapter(root, stage, 'inference', inputs, dependency['toolchain'], {
            'source': 'Swift package AtlasInference executable',
            'prefill_dependency': dependency,
            'source_hashes': source_hashes,
            'resolved_packages': json.loads((root / 'worker/Package.resolved').read_text()),
        })
        install_adapter(stage, output, 'inference')
    print(output / 'AtlasInference')


if __name__ == '__main__':
    try:
        build()
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
