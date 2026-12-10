import contextlib
import copy
import importlib.util
import io
import json
from pathlib import Path
import sqlite3
import unittest


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('atlas_release_checkpoint', ROOT / 'tests/native/check_release.py')
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)


class ReleaseCheckpointTests(unittest.TestCase):
    def fixture(self):
        db = sqlite3.connect(':memory:')
        self.addCleanup(db.close)
        db.executescript((ROOT / 'src/store/schema.sql').read_text())
        db.execute("INSERT INTO observations VALUES('native','source','animals','fixture','done','{}',NULL,1)")
        db.execute("INSERT INTO runtime_ledger(phase,started_ms,elapsed_ms,status,detail) "
                   "VALUES('visual-native-source',1,12,'complete','fictional preview')")
        db.execute("INSERT INTO derived_plans VALUES('ocr','text-verification','fixture','{}')")
        review = {
            'identity_review_ready': True,
            'plan': {
                'version': 'atlas-feedback-dossier-4', 'state': 'awaiting_face_review', 'stage': 'face_review',
                'completed': ['import', 'regional_assets', 'candidates', 'scout_bootstrap',
                              'expand_probes', 'scout_final'],
                'outcomes': {'initial_animal_grouping': {'ready': True}},
            },
        }
        animals = {'ready': True, 'revision': 'fictional-revision', 'groups': []}
        return db, review, animals

    def test_release_check_requires_prepared_assets(self):
        parser = release.argument_parser()
        base = ['--app', '/fictional/app', '--model', '/fictional/model']
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            parser.parse_args(base)
        for removed in ['--identity-feedback', '--legacy-review', '--regional-assets']:
            with self.subTest(flag=removed), contextlib.redirect_stderr(io.StringIO()), \
                    self.assertRaises(SystemExit):
                parser.parse_args(base + ['--analysis-assets', '/fictional/assets', removed])
        args = parser.parse_args(base + ['--analysis-assets', '/fictional/assets'])
        self.assertEqual(args.analysis_assets.name, 'assets')

    def test_regional_checkpoint_requires_order_no_gps_no_download_and_frozen_base(self):
        db, review, animals = self.fixture()
        review['plan']['outcomes']['regional_assets'] = {
            'state': 'complete', 'ready': True, 'regions': 0,
            'located_sources': 0, 'charged_transfer_bytes': 0,
        }
        selection = {'id': 'fictional-selection', 'receipt': {'generations': []}}
        for key, value in {
            'analysis_assets_regional_base_v1': {'maps': selection},
            'regional_asset_preparation_v1': {
                'tasks': [], 'charged_network_bytes': 0, 'base': selection, 'selection': selection},
            'dossier_map_selection_v1': {'selection': selection},
        }.items():
            db.execute('INSERT INTO state(key,value) VALUES(?,?)', (key, json.dumps(value)))
        work = release.feedback_work_snapshot(db)
        inventory = {'assets': [{'gps': None}]}
        release.check_feedback_checkpoint(review, animals, work)
        release.check_regional_checkpoint(review, inventory, work['regional_preparation'])
        with self.assertRaisesRegex(RuntimeError, 'policy'):
            release.check_feedback_checkpoint(
                dict(review, plan=dict(review['plan'], version='atlas-feedback-dossier-3')), animals, work)
        wrong_order = copy.deepcopy(review)
        wrong_order['plan']['completed'][1:3] = ['candidates', 'regional_assets']
        with self.assertRaisesRegex(RuntimeError, 'advanced'):
            release.check_feedback_checkpoint(wrong_order, animals, work)
        with self.assertRaisesRegex(RuntimeError, 'zero-GPS'):
            release.check_regional_checkpoint(review, {'assets': [{'gps': [42, 8]}]},
                                              work['regional_preparation'])
        wrong_transfer = copy.deepcopy(review)
        wrong_transfer['plan']['outcomes']['regional_assets']['charged_transfer_bytes'] = 1
        with self.assertRaisesRegex(RuntimeError, 'downloads'):
            release.check_regional_checkpoint(wrong_transfer, inventory, work['regional_preparation'])
        changed = dict(work['regional_preparation'])
        plan = json.loads(changed['regional_asset_preparation_v1'])
        plan['tasks'].append({'id': 'unexpected-region'})
        changed['regional_asset_preparation_v1'] = json.dumps(plan)
        with self.assertRaisesRegex(RuntimeError, 'reserved regional work'):
            release.check_regional_checkpoint(review, inventory, list(changed.items()))
        with self.assertRaisesRegex(RuntimeError, 'repeated preparation'):
            release.check_feedback_reopened(review, review, work,
                dict(work, regional_preparation=list(changed.items())), animals, animals)

    def test_checkpoint_accepts_native_preparation_without_names_or_pets(self):
        db, review, animals = self.fixture()
        changes = db.total_changes
        work = release.feedback_work_snapshot(db)
        release.check_feedback_checkpoint(review, animals, work)
        self.assertEqual(work['native_observations'], (1, 1))
        self.assertEqual(work['runtime_rows'], 1)
        self.assertEqual(work['source_inference_jobs'], 0)
        self.assertEqual(db.total_changes, changes)

    def test_checkpoint_rejects_any_early_source_inference_or_publication(self):
        db, review, animals = self.fixture()
        baseline = release.feedback_work_snapshot(db)
        for key, value in [('source_inference_attempts', 1), ('source_inference_jobs', 1),
                           ('dossier_plans', 1), ('analysis_state', [('visual_sample', 'sample')]),
                           ('analysis_state', [('dossier_latest', 'publication')])]:
            with self.subTest(key=key, value=value), self.assertRaises(RuntimeError):
                release.check_feedback_checkpoint(review, animals, dict(baseline, **{key: value}))
        db.execute("INSERT INTO derived_plans VALUES('job','dossier-job-v1','fixture','{}')")
        with self.assertRaisesRegex(RuntimeError, 'before Continue'):
            release.check_feedback_checkpoint(review, animals, release.feedback_work_snapshot(db))

    def test_checkpoint_requires_real_unconfirmed_readiness(self):
        db, review, animals = self.fixture()
        work = release.feedback_work_snapshot(db)
        variants = []
        for key, value in [('version', 'atlas-automatic-dossier-2'), ('state', 'running'),
                           ('stage', 'early_documents')]:
            changed = copy.deepcopy(review)
            changed['plan'][key] = value
            variants.append(changed)
        changed = copy.deepcopy(review)
        changed['plan']['completed'].append('preview')
        variants.append(changed)
        changed = copy.deepcopy(review)
        changed['plan']['outcomes']['face_review'] = {'confirmed_ms': 123}
        variants.append(changed)
        for changed in variants:
            with self.subTest(plan=changed['plan']), self.assertRaises(RuntimeError):
                release.check_feedback_checkpoint(changed, animals, work)
        with self.assertRaisesRegex(RuntimeError, 'Animal feedback'):
            release.check_feedback_checkpoint(review, dict(animals, ready=False), work)

    def test_reopening_must_preserve_checkpoint_native_budget_and_animal_revision(self):
        db, review, animals = self.fixture()
        work = release.feedback_work_snapshot(db)
        release.check_feedback_reopened(review, copy.deepcopy(review), work, dict(work),
                                        animals, dict(animals))
        changed = copy.deepcopy(review)
        changed['plan']['stage'] = 'early_documents'
        with self.assertRaisesRegex(RuntimeError, 'advanced'):
            release.check_feedback_reopened(review, changed, work, work, animals, animals)
        with self.assertRaisesRegex(RuntimeError, 'repeated preparation'):
            release.check_feedback_reopened(review, review, work, dict(work, runtime_rows=2), animals, animals)
        with self.assertRaisesRegex(RuntimeError, 'animal feedback revision'):
            release.check_feedback_reopened(review, review, work, work, animals, dict(animals, revision='changed'))


if __name__ == '__main__':
    unittest.main()
