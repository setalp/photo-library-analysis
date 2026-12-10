#!/usr/bin/env python3
"""Native zero-detection/orientation contracts; synthetic rasters are not pet accuracy."""
import argparse
import hashlib
import json
import select
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--worker', type=Path, required=True)
parser.add_argument('--expect-missing-face-models', action='store_true')
args = parser.parse_args()
with tempfile.TemporaryDirectory(prefix='atlas-animal-contract-') as folder:
    subprocess.run(['xcrun', 'swift', '-module-cache-path', str(ROOT / '.local/module-cache'),
                    str(ROOT / 'tests/native/AnimalFixtures.swift'), folder], check=True)
    worker = subprocess.Popen([str(args.worker.resolve())], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, text=True)
    def response():
        if not select.select([worker.stdout], [], [], 95)[0]:
            raise TimeoutError('Native animal contract deadline exceeded')
        return json.loads(worker.stdout.readline())
    try:
        ready = response()
        assert ready['ready'] == 'atlas-native-v4', ready
        assert 'animal-detections-1' in ready['capabilities'], ready
        outcomes = []
        for orientation in range(1, 9):
            source = Path(folder) / f'orientation-{orientation}.jpg'
            digest = hashlib.sha256(source.read_bytes()).hexdigest()
            request = {'operation': 'scout-multistage', 'protocol': 'atlas-native-multistage-1',
                       'path': str(source), 'source_hash': digest, 'orientation_policy': 'exif-once',
                       'stages': ['animals']}
            worker.stdin.write(json.dumps(request) + '\n')
            worker.stdin.flush()
            result = response()
            assert result.get('source_hash') == digest, result
            assert result['coordinate_space'] == 'normalized-oriented-top-left'
            assert (result['width'], result['height']) == ((200, 320) if orientation >= 5 else (320, 200)), result
            animals = result['stages']['animals']
            assert animals['status'] == 'complete', animals
            assert animals['schema_version'] == 'animal-detections-1'
            assert animals['payload']['animals'] == [], animals
            outcomes.append({'orientation': orientation, 'status': 'complete', 'count': 0})
        request['stages'] = ['faces', 'animals']
        worker.stdin.write(json.dumps(request) + '\n')
        worker.stdin.flush()
        independent = response()['stages']
        assert independent['animals']['status'] == 'complete', independent
        if args.expect_missing_face_models:
            assert independent['faces']['status'] == 'failed', independent
        request['source_hash'] = '0' * 64
        worker.stdin.write(json.dumps(request) + '\n')
        worker.stdin.flush()
        assert 'Source hash mismatch' in response()['error']
        print(json.dumps({'passed': True, 'scope': 'synthetic native contracts only',
                          'orientations': outcomes, 'independent_face_status': independent['faces']['status']}))
    finally:
        worker.stdin.close()
        try:
            worker.wait(timeout=5)
        except subprocess.TimeoutExpired:
            worker.kill()
            worker.wait()
