#!/usr/bin/env python3
"""Exercise the new CLI/native protocol on self-contained fictional fixtures."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import sys

ROOT = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--engine', type=Path, default=ROOT / 'target/debug/library-atlas')
parser.add_argument('--native-worker', type=Path, default=ROOT / '.local/bin/AtlasNative')
args = parser.parse_args()
ENGINE = args.engine.resolve()
NATIVE = args.native_worker.resolve()
(ROOT / '.local').mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(prefix='atlas-smoke-', dir=ROOT / '.local') as directory:
    fixture = Path(directory) / 'fixture'
    subprocess.run([sys.executable, str(ROOT/'tests/native/make_fixture.py'), str(fixture)], check=True)
    work = Path(directory) / 'run'
    def command(*args):
        process = subprocess.run([str(ENGINE), '--work', str(work), *map(str,args)], capture_output=True, text=True)
        if process.returncode:
            raise RuntimeError(process.stderr)
        return json.loads(process.stdout)
    imported = command('import','--native-worker',NATIVE,fixture/'takeout-001.zip',fixture/'takeout-002.zip')
    assert imported['coverage']['unique_stills'] == 3
    assert imported['coverage']['matched_sidecars'] == 3
    resumed = command('import','--native-worker',NATIVE)
    assert imported['snapshot'] == resumed['snapshot']
    plan = command('candidates','--percent','100')
    assert plan['target'] == 3
    result = command('scout','--native-worker',NATIVE)
    assert result['failed'] == 0, result
    repeated = command('scout','--native-worker',NATIVE)
    assert repeated['reused'] == 6
    ocr = command('evidence')
    texts = [row['text'] for body in ocr.values() for row in body['ocr']]
    assert any('CourtBook' in text for text in texts), texts
    assert any('25 April' in text for text in texts), texts
    status = command('status')
    assert status['inventory']['coverage']['unique_stills'] == 3
    selected = command('freeze')
    assert len(selected['selected']) == 3
    assert selected == command('freeze')
    import zipfile
    image = Path(directory) / 'day1.png'
    with zipfile.ZipFile(fixture/'takeout-001.zip') as archive:
        image.write_bytes(archive.read('Takeout/Google Photos/Photos from 2025/day1.png'))
    worker = subprocess.Popen([str(NATIVE)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    assert json.loads(worker.stdout.readline())['ready'] == 'atlas-native-v4'
    worker.stdin.write(json.dumps({'operation':'scout','path':str(image),'faces':True,'ocr':False})+'\n')
    worker.stdin.flush()
    faces = json.loads(worker.stdout.readline())
    worker.stdin.close(); worker.wait(timeout=10)
    assert isinstance(faces.get('faces'), list), faces.get('error', 'Invalid face response')
    assert all(len(face['embedding']) == 128 for face in faces['faces'])
    print(json.dumps({'passed':True,'stills':3,'matched_sidecars':3,'cached_scout_requests':6,'recognized_text_regions':len(texts),'detected_faces':len(faces['faces']),'sample_frozen':True}))
