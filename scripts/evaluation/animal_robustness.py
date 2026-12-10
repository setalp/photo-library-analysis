#!/usr/bin/env python3
"""Reproduce the bounded public animal transform/control experiment without Python ML dependencies."""
import argparse, hashlib, json, math, os, select, subprocess, time
from pathlib import Path
parser = argparse.ArgumentParser(description='Single public-image transformation probe, never an identity-accuracy benchmark')
parser.add_argument('--image', type=Path, required=True)
parser.add_argument('--manifest', type=Path, required=True)
parser.add_argument('--worker', type=Path, required=True)
parser.add_argument('--output', type=Path, required=True)
args = parser.parse_args()
(image, manifest, worker, out) = (p.resolve() for p in (args.image, args.manifest, args.worker, args.output))
if out.exists() and any(out.iterdir()):
    raise ValueError('Use an empty output directory')
out.mkdir(parents=True, exist_ok=True)
sha = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
if sha(image) != '596aa1e7cb875eb79f437e310381d26b338a81c2da23439704a73c4651e8c4bb':
    raise ValueError('This probe is restricted to the pinned CC0 Chelsea image')
if sha(manifest) != 'a3b81b1d88202585e27ded9ea51c87ee5a3e0199d29c2583bcb44cc6cde779c6':
    raise ValueError('Use the pinned MegaDescriptor-T-224 body generation')
subprocess.run(['xcrun', 'swiftc', '-module-cache-path', str(out / 'module-cache'), str(Path(__file__).with_suffix('.swift')), '-o', str(out / 'fixtures')], check=True, timeout=90)
subprocess.run([str(out / 'fixtures'), str(image), str(out)], check=True, timeout=20)
started = time.monotonic()
deadline = started + 90
p = subprocess.Popen([str(worker)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=(out / 'worker.stderr').open('wb'))
buffer = b''

def receive():
    global buffer
    while b'\n' not in buffer:
        left = deadline - time.monotonic()
        if left <= 0 or not select.select([p.stdout], [], [], left)[0]:
            raise TimeoutError('90s total deadline')
        data = os.read(p.stdout.fileno(), 65536)
        if not data:
            raise RuntimeError('Worker closed')
        buffer += data
        if len(buffer) > 8 * 1024 * 1024:
            raise RuntimeError('Response cap')
    (line, buffer) = buffer.split(b'\n', 1)
    return json.loads(line)
report = {'scope': 'single_CC0_image_transformations_and_synthetic_controls', 'identity_accuracy_evaluated': False, 'generation': sha(manifest), 'worker_sha256': sha(worker), 'source_sha256': sha(image), 'samples': []}
try:
    report['ready'] = receive()
    vectors = {}
    for image in sorted(out.glob('*.png')) + sorted(out.glob('*.jpg')):
        request = {'operation': 'animal-embed', 'path': str(image), 'source_hash': sha(image), 'orientation_policy': 'exif-once', 'animal_manifest': str(manifest), 'animal_generation': sha(manifest), 'regions': [{'id': image.stem, 'box': [0, 0, 1, 1]}]}
        t = time.monotonic()
        p.stdin.write(json.dumps(request).encode() + b'\n')
        p.stdin.flush()
        response = receive()
        assert response.get('status') == 'complete', response
        vector = response['embeddings'][0]['vector']
        assert len(vector) == 768 and all((math.isfinite(v) for v in vector))
        vectors[image.stem] = vector
        report['samples'].append({'name': image.stem, 'sha256': sha(image), 'wall_seconds': time.monotonic() - t})
    cosine = lambda a, b: sum((x * y for (x, y) in zip(a, b))) / math.sqrt(sum((x * x for x in a)) * sum((x * x for x in b)))
    report['cosine_to_base'] = {k: cosine(vectors['cat_base'], v) for (k, v) in vectors.items()}
    report['pairs'] = [{'left': a, 'right': b, 'cosine': cosine(vectors[a], vectors[b])} for a in vectors for b in vectors if a < b]
    report['elapsed_seconds'] = time.monotonic() - started
    (out / 'vectors.json').write_text(json.dumps(vectors))
    (out / 'report.json').write_text(json.dumps(report, indent=2))
    print(json.dumps({'elapsed_seconds': report['elapsed_seconds'], 'cosines': report['cosine_to_base']}, indent=2))
finally:
    p.terminate()
    try:
        p.wait(timeout=5)
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()
