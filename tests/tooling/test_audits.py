import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class AuditScriptTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.experiment = self.root / 'experiment'
        self.workspace(self.experiment)
        self.engine = self.root / 'validator'
        self.engine.write_text('#!' + sys.executable + '\nimport json\nprint(json.dumps({"observation": '
                               '{"medium": "photograph", "layout": "single_scene", "visible": [], "documentary": []}, "facts": []}))\n')
        self.engine.chmod(0o755)

    def run_attribution(self, *args, directory=None):
        return subprocess.run([sys.executable, str(ROOT / 'tests/native/check_attribution.py'),
                               str(directory or self.experiment), '--engine', str(self.engine), *args],
                              cwd=self.root, capture_output=True, text=True)

    def workspace(self, path):
        path.mkdir()
        (path / 'atlas.json').write_text('{}')
        with sqlite3.connect(path / 'atlas.sqlite3') as db:
            db.executescript('CREATE TABLE state(key TEXT,value TEXT); CREATE TABLE snapshots(id TEXT,body TEXT); '
                             'CREATE TABLE visual_jobs(asset TEXT,context TEXT,raw TEXT,error TEXT,phase TEXT,body TEXT,status TEXT); '
                             'CREATE TABLE observations(asset TEXT,body TEXT,stage TEXT,status TEXT);')
            db.execute('INSERT INTO state VALUES (?,?)', ('inventory', 'snapshot'))
            db.execute('INSERT INTO snapshots VALUES (?,?)', ('snapshot', '{"assets":[]}'))
            db.execute('INSERT INTO state VALUES (?,?)', ('fresh_pipeline', '{"state":"complete","outcomes":{}}'))

    def observations(self, work=None, member='building.jpg'):
        with sqlite3.connect((work or self.experiment) / 'atlas.sqlite3') as db:
            inventory = {'assets': [{'id': 'asset', 'copies': [{'member': member}]}]}
            db.execute('UPDATE snapshots SET body=? WHERE id=?', (json.dumps(inventory), 'snapshot'))
            db.execute('INSERT INTO visual_jobs(asset,context,raw,phase,status) VALUES (?,?,?,?,?)',
                       ('asset', '{}', '{"body":{"fixture":true}}', 'observe', 'done'))

    def test_empty_or_undeclared_selection_cannot_pass(self):
        result = self.run_attribution()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('Declare fixtures', result.stderr)
        for selection in ('', ','):
            result = self.run_attribution('--names', selection)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('nonempty', result.stderr)
        (self.experiment / 'experiment.json').write_text('{"images": []}')
        result = self.run_attribution()
        self.assertNotEqual(result.returncode, 0)

    def test_missing_observations_are_durable_failed_checks(self):
        (self.experiment / 'experiment.json').write_text('{"images": ["building.jpg", "page.png"]}')
        result = self.run_attribution()
        self.assertEqual(result.returncode, 1, result.stderr)
        audit = json.loads((self.experiment / 'attribution-audit.json').read_text())
        self.assertEqual(audit['images'], 0)
        self.assertEqual({row['image'] for row in audit['failed']}, {'building.jpg', 'page.png'})
        self.observations()
        result = self.run_attribution()
        self.assertEqual(result.returncode, 1, result.stderr)
        audit = json.loads(result.stdout)
        self.assertEqual([row['image'] for row in audit['failed']], ['page.png'])

    def test_intentional_subset_and_explicit_manifest_keep_working(self):
        self.observations()
        (self.experiment / 'experiment.json').write_text('{"images": ["building.jpg", "page.png"]}')
        result = self.run_attribution('--names', 'building.jpg')
        self.assertEqual(result.returncode, 0, result.stderr)
        audit = json.loads(result.stdout)
        self.assertEqual(audit['selected_images'], ['building.jpg'])
        manifest = self.root / 'selected.json'
        manifest.write_text('{"fixtures": [{"name": "building.jpg", "sha256": "fixture"}]}')
        result = self.run_attribution('--manifest', str(manifest))
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_soak_run_uses_parent_manifest_and_prefix_normalization(self):
        (self.experiment / 'experiment.json').write_text('{"images": ["building.jpg"]}')
        work = self.experiment / 'run'
        self.workspace(work)
        self.observations(work, member='00-building.jpg')
        result = self.run_attribution('--repeat-prefix', directory=work)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)['selected_images'], ['building.jpg'])

    def test_holdout_default_resolves_moved_file_from_another_directory(self):
        work = self.root / 'holdout'
        self.workspace(work)
        result = subprocess.run([sys.executable, str(ROOT / 'tests/native/check_document_holdout.py'), str(work),
                                 '--engine', str(self.engine)],
                                cwd=self.root, capture_output=True, text=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertGreater(json.loads(result.stdout)['total_checks'], 0)

    def test_attribution_requires_a_saved_workspace(self):
        (self.experiment / 'atlas.sqlite3').unlink()
        result = self.run_attribution('--names', 'building.jpg')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('saved analysis workspace', result.stderr)

    def test_holdout_rejects_empty_invalid_and_duplicate_cases(self):
        case = {'image': 'negative.png', 'expected': [], 'expected_no_facts': True,
                'forbid_fact_kinds': []}
        cases = [[], [case, case], [{'image': 'missing-expectations.png'}],
                 [dict(case, expected_no_facts=False)],
                 [dict(case, expected=[{'kind': 'event', 'value': ' ', 'subject': ''}],
                       expected_no_facts=False)]]
        expectations = self.root / 'expectations.json'
        for rows in cases:
            with self.subTest(cases=rows):
                expectations.write_text(json.dumps({'scope': 'Synthetic', 'cases': rows}))
                result = subprocess.run([sys.executable, str(ROOT / 'tests/native/check_document_holdout.py'),
                                         str(self.experiment), '--expectations', str(expectations), '--engine', str(self.engine)],
                                        cwd=self.root, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('error:', result.stderr)

    def test_holdout_negative_control_still_requires_native_evidence(self):
        self.observations(member='negative.png')
        expectations = self.root / 'expectations.json'
        expectations.write_text(json.dumps({'scope': 'Synthetic', 'cases': [
            {'image': 'negative.png', 'expected': [], 'expected_no_facts': True,
             'forbid_fact_kinds': []}]}))
        command = [sys.executable, str(ROOT / 'tests/native/check_document_holdout.py'),
                   str(self.experiment), '--expectations', str(expectations), '--engine', str(self.engine)]
        absent = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(absent.returncode, 1, absent.stderr)
        with sqlite3.connect(self.experiment / 'atlas.sqlite3') as db:
            db.execute('INSERT INTO observations VALUES (?,?,?,?)',
                       ('asset', '{"ocr":[{"text":"Fictional receipt"}]}', 'ocr', 'done'))
        present = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(present.returncode, 0, present.stderr)
        self.assertGreater(json.loads(present.stdout)['total_checks'], 0)


if __name__ == '__main__':
    unittest.main()
