#!/usr/bin/env python3
"""Exercise a copied release app with fictional photos and the pinned local model.

This developer acceptance check runs real native/Metal inference. It does not
replace first-launch and download testing on a clean 16 GB M1 Mac.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import platform
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def file_sha256(path):
    digest = hashlib.sha256()
    with path.open('rb') as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b''):
            digest.update(chunk)
    return digest.hexdigest()


def verify_model(model, manifest):
    for name, expected in manifest['files'].items():
        path = model / name
        require(path.is_file(), f'Missing pinned model file: {name}')
        require(path.stat().st_size == expected['bytes'], f'Pinned model size mismatch: {name}')
        require(file_sha256(path) == expected['sha256'], f'Pinned model checksum mismatch: {name}')


def peak_mlx_bytes(db):
    peaks = []

    def record(response):
        value = response.get('peak_mlx_bytes') if isinstance(response, dict) else None
        if type(value) in (int, float) and math.isfinite(value) and value > 0:
            peaks.append(value)

    # Include earlier failed attempts; a later retry may use less memory.
    for (raw,) in db.execute('SELECT raw FROM inference_attempts'):
        record(json.loads(raw))
    # Image batches store shared metrics in the ledger, outside their per-image raw responses.
    for (detail,) in db.execute("SELECT detail FROM runtime_ledger WHERE phase='visual-observation'"):
        try:
            batch = json.loads(detail)
        except (TypeError, ValueError):
            continue  # Interrupted requests can retain only their plain batch ID.
        if isinstance(batch, dict):
            record(batch.get('metrics'))
    preflight = db.execute("SELECT value FROM state WHERE key='fresh_preflight'").fetchone()
    require(preflight is not None, 'No saved runtime preflight was produced.')
    image_check = json.loads(preflight[0]).get('image_runtime_check', {})
    require(image_check.get('state') == 'passed', 'The packaged image runtime preflight did not pass.')
    record(image_check)
    require(bool(peaks), 'No valid MLX peak-memory measurements were saved.')
    return max(peaks)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', type=Path, required=True)
    parser.add_argument('--model', type=Path, required=True)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--timeout', type=int, default=1800,
                        help='Maximum seconds for each pipeline invocation')
    args = parser.parse_args()
    require(platform.system() == 'Darwin' and platform.machine() == 'arm64',
            'Run this check on an Apple Silicon Mac with Metal available.')
    require(args.timeout > 0, 'The timeout must be positive.')
    app, model = args.app.resolve(), args.model.resolve()
    started = time.monotonic()
    with tempfile.TemporaryDirectory(prefix='atlas-release-check-') as temporary:
        root = Path(temporary)
        installed = root / 'Applications/Library Atlas.app'
        shutil.copytree(app, installed, symlinks=True)
        subprocess.run([sys.executable, str(ROOT / 'scripts/build/verify_app.py'), str(installed)],
                       check=True, stdout=sys.stderr)
        resources = installed / 'Contents/Resources/Engine'
        require(not (resources / 'development-model-path.txt').exists(),
                'The app still contains a developer-specific model path.')
        manifest = json.loads((resources / 'development-model.json').read_text())
        print('Verifying the pinned local model files…', file=sys.stderr, flush=True)
        verify_model(model, manifest)
        from check_batching import check as check_batching
        print('Checking single/batch token parity and cache mechanics…', file=sys.stderr, flush=True)
        batching = check_batching(resources / 'AtlasInference', model, args.timeout)
        fixture = root / 'fixture'
        subprocess.run([sys.executable, str(ROOT / 'tests/native/make_fixture.py'), str(fixture)],
                       check=True, stdout=sys.stderr)
        workspace = root / 'run'

        def call(*command):
            result = subprocess.run(
                [str(resources / 'library-atlas'), '--work', str(workspace), *map(str, command)],
                cwd=root, capture_output=True, text=True, timeout=args.timeout)
            if result.returncode:
                raise RuntimeError(f'{command[0]} failed: {result.stderr[-8000:]}')
            return json.loads(result.stdout)

        options = ['run-pilot', '--native-worker', resources / 'AtlasNative',
                   '--inference-worker', resources / 'AtlasInference', '--model', model,
                   '--percent', '100']
        print('Checking native preparation and the face-review checkpoint…', file=sys.stderr, flush=True)
        review = call(*options, fixture / 'takeout-001.zip', fixture / 'takeout-002.zip')
        require(review['plan']['state'] == 'awaiting_face_review',
                'The pipeline did not stop for face review.')
        require(call('inventory')['coverage']['unique_stills'] == 3,
                'The fictional archive did not import all three unique photos.')
        evidence = call('evidence')
        require(any('CourtBook' in row['text'] for body in evidence.values() for row in body['ocr']),
                'The packaged OCR worker did not read the fictional booking.')
        print('Checking image inference and a saved stop/resume boundary…', file=sys.stderr, flush=True)
        stopped = call(*options, '--finish-face-review', '--stop-after', 'observe')
        require('observe' in stopped['plan']['completed'], 'Image observation did not complete.')
        require(stopped['plan']['state'] == 'interrupted' and stopped['plan']['stage'] == 'main_documents',
                'The pipeline did not save the requested checkpoint immediately after observation.')
        require(stopped['plan']['outcomes']['observe']['successful'] == 3,
                'The pipeline did not successfully observe all three fictional photos.')
        print('Completing document analysis and publication…', file=sys.stderr, flush=True)
        finished = call(*options)
        require(finished['plan']['state'] == 'complete',
                f"The release rehearsal finished with gaps or errors: {finished['plan']['state']}")
        report = call('published-profile')
        require(bool(report['publication_id']) and bool(report['reader']), 'No published report was produced.')
        repeated = call(*options)
        require(repeated['plan']['state'] == 'complete', 'Completed run did not remain complete.')
        require(call('published-profile')['publication_id'] == report['publication_id'],
                'Reopening the completed run changed its publication.')
        with sqlite3.connect(workspace / 'atlas.sqlite3') as db:
            peak = peak_mlx_bytes(db)
        result = {
            'passed': True,
            'scope': 'Fictional three-photo pipeline using the copied packaged workers; not a memory soak or clean-install certification.',
            'macos': platform.mac_ver()[0],
            'chip': subprocess.check_output(['sysctl', '-n', 'machdep.cpu.brand_string'], text=True).strip(),
            'physical_memory_bytes': int(subprocess.check_output(['sysctl', '-n', 'hw.memsize'], text=True)),
            'model_revision': manifest['revision'],
            'worker_sha256': {name: file_sha256(resources / name)
                              for name in ('library-atlas', 'AtlasNative', 'AtlasInference')},
            'elapsed_seconds': round(time.monotonic() - started, 1),
            'peak_mlx_bytes': peak,
            'unique_photos': 3,
            'batching': batching,
            'controller_state': finished['plan']['state'],
            'publication_id': report['publication_id'],
        }
    output = json.dumps(result, indent=2) + '\n'
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(output)
    print(output, end='')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
