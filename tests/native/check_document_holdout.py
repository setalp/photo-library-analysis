#!/usr/bin/env python3
"""Score a frozen constructed holdout against durable production extraction.

Run completion/coverage is checked separately; a completed empty extraction does
not count as passing a positive semantic case. Never changes expectations or data.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile
import unicodedata

ROOT = Path(__file__).resolve().parents[2]


def normalized(text):
    return ' '.join(unicodedata.normalize('NFC', text).casefold().split())


def audit(work, expectations, engine=ROOT / 'target/debug/library-atlas'):
    suite = json.loads(expectations.read_text())
    cases = suite.get('cases') if isinstance(suite, dict) else None
    if not isinstance(cases, list) or not cases:
        raise ValueError('The holdout must contain a nonempty list of cases')
    if not isinstance(suite.get('scope'), str) or not suite['scope'].strip():
        raise ValueError('The holdout needs a declared evaluation scope')
    names = set()
    for case in cases:
        if not isinstance(case, dict) or not isinstance(case.get('image'), str) or not case['image'].strip():
            raise ValueError('Each holdout case needs an image name')
        if case['image'] in names:
            raise ValueError('Holdout image names must be distinct')
        names.add(case['image'])
        expected = case.get('expected')
        forbidden = case.get('forbid_fact_kinds')
        if (not isinstance(expected, list)
                or any(not isinstance(row, dict) or any(not isinstance(row.get(key), str)
                       for key in ('kind', 'value', 'subject'))
                       or not row['kind'].strip() or not row['value'].strip() for row in expected)
                or not isinstance(forbidden, list)
                or any(not isinstance(kind, str) or not kind for kind in forbidden)
                or not isinstance(case.get('expected_no_facts'), bool)):
            raise ValueError('Each holdout case needs valid expected facts and negative controls')
        if not expected and not forbidden and not case['expected_no_facts']:
            raise ValueError('Each holdout case needs a positive or negative expectation')
        if expected and case['expected_no_facts']:
            raise ValueError('A holdout case cannot require both facts and no facts')
    # Score one consistent snapshot without changing the workspace or duplicating
    # production's active-plan, OCR fingerprint and extraction validation rules.
    with tempfile.TemporaryDirectory(prefix='atlas-document-audit-') as temporary:
        snapshot = Path(temporary)
        (snapshot / 'atlas.json').write_bytes((work / 'atlas.json').read_bytes())
        with sqlite3.connect((work / 'atlas.sqlite3').resolve().as_uri() + '?mode=ro', uri=True) as source, \
                sqlite3.connect(snapshot / 'atlas.sqlite3') as db:
            source.backup(db)
            inventory = json.loads(db.execute("SELECT body FROM snapshots WHERE id=(SELECT value FROM state WHERE key='inventory')").fetchone()[0])
            names = {re.sub(r'^\d+-', '', Path(a['copies'][0]['member']).name): a['id'] for a in inventory['assets']}
            native = {source: json.loads(body) for source, body in db.execute("SELECT asset,body FROM observations WHERE stage='ocr' AND status='done'")}
            pipeline = json.loads(db.execute("SELECT value FROM state WHERE key='fresh_pipeline'").fetchone()[0])
        result = subprocess.run([str(engine.resolve()), '--work', str(snapshot), 'connected-profile'],
                                capture_output=True, text=True)
        if result.returncode:
            raise ValueError('Could not read current production facts: ' + result.stderr.strip())
        facts = {}
        for fact in json.loads(result.stdout)['facts']:
            facts.setdefault(fact['source'], []).append(fact)
    checks = []
    for case in cases:
        source = names.get(case['image'])
        actual = facts.get(source, [])
        for expected in case['expected']:
            matching = [f for f in actual if f['kind'] == expected['kind']
                        and normalized(expected['value']) in normalized(f['value'])
                        and normalized(expected['subject']) == normalized(f['subject'])]
            passed = bool(matching)
            if expected['kind'] == 'health_result':
                passed = any('13.2' in f['quote'] and '12.0' in f['quote'] and '16.0' in f['quote']
                             and 'g/dl' in normalized(f['quote']) for f in matching)
            checks.append({'image': case['image'], 'check': expected, 'passed': passed})
        if case['expected_no_facts']:
            checks.append({'image': case['image'], 'check': 'no unsupported typed facts', 'passed': not actual})
        checks.append({'image': case['image'], 'check': 'no forbidden field kinds',
                       'passed': not any(f['kind'] in case['forbid_fact_kinds'] for f in actual)})
        checks.append({'image': case['image'], 'check': 'native OCR available',
                       'passed': source in native and bool(native[source]['ocr'])})
        checks.append({'image': case['image'], 'check': 'format example not copied',
                       'passed': 'riley park' not in normalized(json.dumps(actual, ensure_ascii=False))})
    return {'passed': bool(checks) and all(c['passed'] for c in checks), 'checks': checks,
            'passed_checks': sum(c['passed'] for c in checks), 'total_checks': len(checks),
            'controller_state': pipeline['state'],
            'shared_completion_audit': pipeline['outcomes'].get('completion_audit', {}).get('complete'),
            'expectations_sha256': hashlib.sha256(expectations.read_bytes()).hexdigest(),
            'scope': suite['scope']}


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('work', type=Path)
    p.add_argument('--engine', type=Path, default=ROOT / 'target/debug/library-atlas',
                   help='Built production engine used to select and validate current facts')
    p.add_argument('--expectations', type=Path,
                   default=ROOT / 'tests/fixtures/prelaunch-holdout-v1.json')
    p.add_argument('--output', type=Path)
    a = p.parse_args()
    try:
        result = audit(a.work, a.expectations, a.engine)
    except (OSError, ValueError) as error:
        p.error(str(error))
    if a.output:
        a.output.write_text(json.dumps(result, indent=2, ensure_ascii=False) + '\n')
    print(json.dumps(result, indent=2, ensure_ascii=False))
    raise SystemExit(0 if result['passed'] else 1)
