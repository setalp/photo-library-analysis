#!/usr/bin/env python3
"""Prepare a persistent demo from self-contained fictional fixtures."""
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
work = ROOT / '.local/desktop-demo'
engine = ROOT / 'target/release/library-atlas'
native = ROOT / '.local/bin/AtlasNative'
def call(*args):
    result = subprocess.run([str(engine),'--work',str(work),*map(str,args)],capture_output=True,text=True,check=True)
    return json.loads(result.stdout)
archives = [ROOT/'.local/fixture/takeout-001.zip',ROOT/'.local/fixture/takeout-002.zip']
if not all(path.is_file() for path in archives):
    subprocess.run([sys.executable, str(ROOT/'tests/native/make_fixture.py'), str(ROOT/'.local/fixture')], check=True)
result = call('import','--native-worker',native,*archives)
call('candidates','--percent','100')
discovery = call('scout','--native-worker',native)
if discovery['failed']:
    raise SystemExit(json.dumps(discovery))
call('profile')
print(json.dumps({'workspace':str(work),'coverage':result['coverage'],'people':len(call('people'))}))
