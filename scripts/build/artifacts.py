#!/usr/bin/env python3
"""Shared native build inputs, artifact manifests, and packaging checks."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import swift_runtime
import checkout_provenance

ROOT = Path(__file__).resolve().parents[2]
PRODUCTS = Path('.local/xcode/Build/Products/Release')
BUNDLES = ('mlx-swift_Cmlx.bundle', 'swift-transformers_Hub.bundle', 'swift-crypto_Crypto.bundle')
INFERENCE_SOURCES = ('AtlasInference.swift', 'AtlasBatch.swift')
NATIVE_SOURCES = ('AtlasNative.swift', 'AtlasFace.mm', 'AtlasFace.h',
                  'AtlasOCR.mm', 'AtlasOCR.h', 'AtlasNative-Bridging.h')
ADAPTERS = {
    'inference': ('AtlasInference', 'inference-dependencies.json', (*BUNDLES, 'AtlasInferenceRuntime')),
    'native': ('AtlasNative', 'native-dependencies.json', ('FaceModels', 'OCRModels', 'AtlasNativeRuntime')),
}


def sha(path):
    digest = hashlib.sha256()
    with path.open('rb') as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b''):
            digest.update(chunk)
    return digest.hexdigest()


def hashes(root, names):
    """Include directory membership so removed and obsolete resources are detected."""
    result = {}
    for name in names:
        path = root / name
        if path.is_file():
            result[str(name)] = sha(path)
        elif path.is_dir():
            files = {p.relative_to(path).as_posix(): sha(p)
                     for p in sorted(path.rglob('*')) if p.is_file()}
            if not files:
                raise ValueError(f'Empty build artifact: {path}')
            result[str(name)] = files
        else:
            raise ValueError(f'Missing build artifact: {path}')
    return result


def dependency_products():
    """Verify final package products without depending on its intermediate graph."""
    return [PRODUCTS / name for name in ('AtlasInference', *BUNDLES, 'opencv2.framework')]


def toolchain_identity():
    commands = {
        'xcode': ['xcodebuild', '-version'],
        'swift': ['swiftc', '--version'],
        'clang': ['clang++', '--version'],
        'sdk': ['xcrun', '--sdk', 'macosx', '--show-sdk-path'],
        'sdk_version': ['xcrun', '--sdk', 'macosx', '--show-sdk-version'],
    }
    return {name: subprocess.check_output(command, text=True).strip()
            for name, command in commands.items()}


def read_manifest(path):
    try:
        value = json.loads(path.read_text())
        if not isinstance(value, dict):
            raise ValueError('Expected a JSON object')
        return value
    except (OSError, ValueError) as error:
        raise ValueError(f'Missing or invalid build manifest: {path}; run a full build') from error


def write_manifest(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode='w', dir=path.parent, delete=False) as temporary:
        json.dump(value, temporary, indent=2)
        temporary.write('\n')
    temporary_path = Path(temporary.name)
    temporary_path.chmod(0o644)
    temporary_path.replace(path)


def adapter_inputs(root, kind):
    checkouts = checkout_provenance.verify(root)
    sources = INFERENCE_SOURCES if kind == 'inference' else NATIVE_SOURCES
    names = [Path('native') / name for name in sources]
    names += [Path(name) for name in ('scripts/build/artifacts.py', 'scripts/build/swift_runtime.py',
                                    'scripts/build/checkout_provenance.py',
                                    'worker/Package.swift', 'worker/Package.resolved')]
    if kind == 'inference':
        names += [Path(name) for name in ('scripts/build/inference.py', 'scripts/build/dependencies.py',
                  'worker/Sources/AtlasInference',
                  'patches/gemma4-final-prompt-logits.json', 'patches/gemma4-final-prompt-logits.patch',
                  '.local/prefill-dependency.json')]
        names += dependency_products()
    else:
        names += [Path(name) for name in ('scripts/build/native.sh',
                  'scripts/build/ocr.py', 'scripts/build/faces.py',
                  '.local/ocr-backend/current/ocr-build.json', '.local/ocr-backend/current/prefix/include',
                  '.local/models/faces',
                  '.local/ocr-backend/current/prefix/lib/libtesseract.a',
                  '.local/ocr-backend/current/prefix/lib/libleptonica.a',
                  '.local/ocr-backend/current/OCRModels')]
        names += [PRODUCTS / 'opencv2.framework']
    inputs = hashes(root, names)
    inputs['checkouts'] = checkouts
    return inputs


def record_adapter(root, stage, kind, inputs, toolchain, extra=None):
    if adapter_inputs(root, kind) != inputs:
        raise ValueError(f'{kind.capitalize()} build inputs changed during compilation; rebuild')
    worker, manifest_name, resources = ADAPTERS[kind]
    output_hashes = hashes(stage, (worker, *resources))
    swift_runtime.verify(stage / worker, stage / (worker + 'Runtime'))
    if kind == 'inference':
        if output_hashes[worker] != inputs[str(PRODUCTS / worker)]:
            raise ValueError('Copied inference executable differs from the verified package product')
        if any(output_hashes[name] != inputs[str(PRODUCTS / name)] for name in BUNDLES):
            raise ValueError('Copied inference resources differ from the verified dependency products')
    manifest = dict(extra or {})
    manifest.update(version='atlas-adapter-build-1', kind=kind, inputs=inputs,
                    toolchain=toolchain, artifacts=output_hashes,
                    worker_sha256=sha(stage / worker))
    write_manifest(stage / manifest_name, manifest)
    return manifest


def verify_packaged_adapter(directory, kind):
    """Verify saved output bytes without requiring the original build checkout."""
    worker, manifest_name, resources = ADAPTERS[kind]
    manifest = read_manifest(directory / manifest_name)
    if (manifest.get('version') != 'atlas-adapter-build-1'
            or manifest.get('kind') != kind
            or manifest.get('artifacts') != hashes(directory, (worker, *resources))
            or manifest.get('worker_sha256') != sha(directory / worker)):
        raise ValueError(f'{kind.capitalize()} sources or artifacts changed; run a full build')
    swift_runtime.verify(directory / worker, directory / (worker + 'Runtime'))
    return manifest


def verify_adapter(root, directory, kind):
    manifest = verify_packaged_adapter(directory, kind)
    if manifest.get('inputs') != adapter_inputs(root, kind):
        raise ValueError(f'{kind.capitalize()} sources or artifacts changed; run a full build')
    return manifest


def install_adapter(stage, destination, kind):
    """Publish a completed stage, with rollback on failure and the manifest last."""
    worker, manifest_name, resources = ADAPTERS[kind]
    names = (worker, *resources, manifest_name)
    destination.mkdir(parents=True, exist_ok=True)
    installed = []
    backed_up = []
    with tempfile.TemporaryDirectory(prefix='adapter-backup-', dir=destination.parent) as directory:
        backup = Path(directory)
        try:
            for name in names:
                if (destination / name).exists():
                    (destination / name).replace(backup / name)
                    backed_up.append(name)
                (stage / name).replace(destination / name)
                installed.append(name)
        except BaseException:
            for name in reversed(installed):
                (destination / name).replace(stage / name)
            for name in backed_up:
                (backup / name).replace(destination / name)
            raise


def copy_adapters(root, destination):
    source = root / '.local/bin'
    destination.mkdir(parents=True, exist_ok=True)
    for kind, (worker, manifest_name, resources) in ADAPTERS.items():
        manifest = verify_adapter(root, source, kind)
        shutil.copy2(source / worker, destination / worker)
        for name in resources:
            if (source / name).is_dir():
                shutil.copytree(source / name, destination / name)
            else:
                shutil.copy2(source / name, destination / name)
        write_manifest(destination / manifest_name, manifest)
        # Verify the staged copy too: packaging must not bless a concurrent rebuild.
        verify_adapter(root, destination, kind)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('snapshot-native', 'install-native', 'verify', 'copy'))
    parser.add_argument('--directory', type=Path, default=ROOT / '.local/bin')
    args = parser.parse_args()
    try:
        if args.operation == 'snapshot-native':
            write_manifest(args.directory / 'native-inputs.json',
                           {'inputs': adapter_inputs(ROOT, 'native'), 'toolchain': toolchain_identity()})
        elif args.operation == 'install-native':
            snapshot = read_manifest(args.directory / 'native-inputs.json')
            record_adapter(ROOT, args.directory, 'native', snapshot['inputs'], snapshot['toolchain'])
            install_adapter(args.directory, ROOT / '.local/bin', 'native')
        elif args.operation == 'copy':
            copy_adapters(ROOT, args.directory)
        else:
            for kind in ADAPTERS:
                verify_adapter(ROOT, args.directory, kind)
            print('Native and inference sources, binaries, and resources verified.')
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error


if __name__ == '__main__':
    main()
