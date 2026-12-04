#!/usr/bin/env python3
"""Run production crop verification on fictional Hindi dates, one library per image.

Expected strings score results only; they never enter recognition requests.
These synthetic fixtures do not establish general OCR accuracy.
"""
import argparse
import json
from pathlib import Path
import subprocess
import zipfile

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('fixtures', type=Path)
p.add_argument('output', type=Path)
p.add_argument('--engine', type=Path, default=Path('target/debug/library-atlas'))
p.add_argument('--native', type=Path, default=Path('.local/bin/AtlasNative'))
args = p.parse_args()
args.output.mkdir(parents=True, exist_ok=False)
expected = json.loads((args.fixtures / 'expected.json').read_text())
results = []
for index, fixture in enumerate(expected):
    archive = args.output / f'{index}.zip'
    with zipfile.ZipFile(archive, 'w') as z:
        z.write(args.fixtures / fixture['image'], fixture['image'])
    base = [str(args.engine.resolve()), '--work', str((args.output / str(index)).resolve())]
    def call(*command):
        r = subprocess.run(base + list(command), capture_output=True, text=True, check=True)
        return json.loads(r.stdout)
    call('import', str(archive.resolve()), '--native-worker', str(args.native.resolve()))
    call('candidates', '--percent', '100')
    call('scout', '--native-worker', str(args.native.resolve()))
    call('freeze')
    checked = call('verify-text', '--native-worker', str(args.native.resolve()))
    replay = call('verify-text', '--native-worker', str(args.native.resolve()))
    assert replay == checked, 'Resume changed completed crop work'
    asset = call('inventory')['assets'][0]['id']
    source = call('inspect', asset)
    original = [r['text'] for r in source['original_ocr']['ocr']]
    effective = [r['text'] for r in source['ocr']['ocr']]
    row = dict(fixture, original=original, effective=effective,
               originally_correct=any(fixture['date'] in t for t in original),
               finally_correct=any(fixture['date'] in t for t in effective), verification=checked)
    results.append(row)
    print(json.dumps(row, ensure_ascii=False), flush=True)
audit = dict(scope=__doc__, fixtures=len(results),
             originally_correct=sum(r['originally_correct'] for r in results),
             finally_correct=sum(r['finally_correct'] for r in results), results=results)
(args.output / 'audit.json').write_text(json.dumps(audit, ensure_ascii=False, indent=2) + '\n')
