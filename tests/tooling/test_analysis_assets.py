import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts/build'))
import analysis_assets
from artifacts import sha


class SeedAssetTests(unittest.TestCase):
    def fixture(self, root):
        animal = root / 'animal-source'
        package = animal / 'animal.mlpackage'
        package.mkdir(parents=True)
        (package / 'weights.bin').write_bytes(b'fictional weights; not a model')
        model = {'version': 'animal-embedding-coreml-1', 'model_id': 'BVRA/MegaDescriptor-T-224',
                 'revision': 'a' * 40, 'source_weight_sha256': 'b' * 64, 'license': 'CC-BY-NC-4.0',
                 'crop': 'body', 'preprocessing': 'fictional-only', 'dimensions': 2,
                 'package': 'animal.mlpackage', 'files': [
                     {'path': 'animal.mlpackage/weights.bin', 'sha256': sha(package / 'weights.bin'),
                      'bytes': (package / 'weights.bin').stat().st_size}]}
        (animal / 'manifest.json').write_text(json.dumps(model, indent=2))
        (animal / 'private-unrelated-file.txt').write_text('must never be copied')
        region = root / 'map-source'
        region.mkdir()
        files = []
        for name, role in [('features.jsonl', 'features'), ('font.ttf', 'font'),
                           ('style.json', 'style'), ('LICENSE.txt', 'license')]:
            p = region / name
            p.write_text('Fictional ' + role)
            files.append({'path': name, 'role': role, 'sha256': sha(p), 'bytes': p.stat().st_size})
        pack = {'schema_version': 'atlas-map-pack-v1', 'pack_id': 'fictional-region',
                'revision': 'fictional-v1', 'coverage': {'west': 1., 'south': 1., 'east': 2., 'north': 2.},
                'sources': [{'url': 'https://example.test/fictional-map', 'release': 'fixture',
                             'license': 'ODbL-1.0', 'attribution': 'Fictional attribution'}], 'files': files}
        (region / 'manifest.json').write_text(json.dumps(pack))
        (region / 'index.sqlite3').write_text('derived cache must not be bundled')
        engine = root / 'engine'
        engine.write_bytes(b'fictional-engine-not-executable')
        return animal / 'manifest.json', region, engine

    def prepare(self, root):
        animal, region, engine = self.fixture(root)
        output = root / 'seeds'
        response = subprocess.CompletedProcess([], 0, json.dumps({'schema_version': 'analysis-assets-1', 'ready': True}), '')
        with patch.object(analysis_assets.subprocess, 'run', return_value=response) as run:
            catalog = analysis_assets.prepare(animal, [region], output, engine)
        args = run.call_args.args[0]
        self.assertEqual(args[1], 'install-analysis-assets')
        self.assertNotIn('--work', args)
        self.assertFalse(Path(args[args.index('--root') + 1]).exists())
        return output, engine, catalog

    def test_prepared_seed_is_pinned_local_and_contains_only_declared_assets(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            seeds, _, catalog = self.prepare(root)
            self.assertEqual(set(catalog), {'schema_version', 'animal_manifest', 'animal_manifest_sha256', 'map_packs'})
            self.assertEqual(catalog['schema_version'], 'analysis-asset-seeds-1')
            self.assertEqual(catalog['animal_manifest_sha256'], sha(seeds / 'Animal/manifest.json'))
            self.assertFalse((seeds / 'Animal/private-unrelated-file.txt').exists())
            self.assertFalse((seeds / 'Maps/fictional-region/index.sqlite3').exists())
            self.assertEqual((seeds / 'Animal/manifest.json').read_bytes(), (root / 'animal-source/manifest.json').read_bytes())
            notice = (seeds / 'NOTICE.txt').read_text()
            for text in ['noncommercial', 'CC-BY-NC-4.0', 'Swin-T', 'Fictional attribution',
                         'https://creativecommons.org/licenses/by-nc/4.0/', 'LICENSE.txt']:
                self.assertIn(text, notice)

    def test_bundle_ties_engine_validation_and_preserves_notice(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            seeds, engine, _ = self.prepare(root)
            resources = root / 'app/Contents/Resources'
            licenses = resources / 'ThirdPartyLicenses'
            licenses.mkdir(parents=True)
            (licenses / 'index.json').write_text('[]')
            response = subprocess.CompletedProcess([], 0, '{"schema_version":"analysis-assets-1","ready":true}', '')
            with patch.object(analysis_assets.subprocess, 'run', return_value=response):
                status = analysis_assets.bundle(resources, engine, seeds)
            self.assertEqual(status['state'], 'bundled')
            self.assertEqual(status['scope'], 'local-noncommercial-review')
            self.assertEqual(analysis_assets.verify_distribution(resources, engine), status)
            self.assertEqual((licenses / 'AnalysisAssets/NOTICE.txt').read_bytes(), (seeds / 'NOTICE.txt').read_bytes())
            self.assertEqual(json.loads((licenses / 'index.json').read_text())[0]['ecosystem'], 'Analysis assets')
            engine.write_bytes(b'changed engine')
            with self.assertRaisesRegex(ValueError, 'catalog/engine'):
                analysis_assets.verify_distribution(resources, engine)

    def test_corruption_and_extra_files_cannot_be_blessed(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            seeds, _, _ = self.prepare(root)
            weights = seeds / 'Animal/animal.mlpackage/weights.bin'
            original = weights.read_bytes()
            weights.write_bytes(original.replace(b'fictional', b'invented!'))
            with self.assertRaisesRegex(ValueError, 'hash mismatch'):
                analysis_assets.verify(seeds)
            weights.write_bytes(original)
            extra = seeds / 'unlisted.bin'
            extra.write_text('not allowed')
            with self.assertRaisesRegex(ValueError, 'unlisted files'):
                analysis_assets.verify(seeds)
            extra.unlink()
            (seeds / 'NOTICE.txt').write_text('license removed')
            with self.assertRaisesRegex(ValueError, 'attribution'):
                analysis_assets.verify(seeds)

    def test_traversal_symlinks_and_duplicate_regions_are_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            seeds, _, catalog = self.prepare(root)
            catalog['map_packs'][0]['path'] = '../outside'
            (seeds / 'catalog.json').write_text(json.dumps(catalog))
            with self.assertRaisesRegex(ValueError, 'Unsafe relative'):
                analysis_assets.verify(seeds)
            catalog['map_packs'][0]['path'] = 'Maps/fictional-region'
            catalog['map_packs'].append(dict(catalog['map_packs'][0]))
            (seeds / 'catalog.json').write_text(json.dumps(catalog))
            with self.assertRaisesRegex(ValueError, 'duplicate map'):
                analysis_assets.verify(seeds)
            catalog['map_packs'].pop()
            (seeds / 'catalog.json').write_text(json.dumps(catalog))
            path = seeds / 'Animal/animal.mlpackage/weights.bin'
            path.unlink()
            path.symlink_to(root / 'animal-source/animal.mlpackage/weights.bin')
            with self.assertRaisesRegex(ValueError, 'symlink'):
                analysis_assets.verify(seeds)

    def test_normal_build_requires_assets_and_diagnostic_never_reports_ready(self):
        with tempfile.TemporaryDirectory() as temp:
            resources = Path(temp)
            engine = resources / 'engine'
            engine.write_text('fixture')
            with self.assertRaisesRegex(ValueError, 'ATLAS_PREPARED_ASSETS'):
                analysis_assets.bundle(resources, engine)
            status = analysis_assets.bundle(resources, engine, diagnostic=True)
            self.assertEqual(status['state'], 'unavailable')
            self.assertEqual(analysis_assets.verify_distribution(resources, engine), status)
            (resources / 'analysis-assets-distribution.json').unlink()
            self.assertEqual(analysis_assets.verify_distribution(resources, engine)['state'], 'unavailable')

    def test_failed_engine_setup_does_not_publish_prepared_seed(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            animal, region, engine = self.fixture(root)
            output = root / 'seeds'
            response = subprocess.CompletedProcess([], 0, '{"schema_version":"analysis-assets-1","ready":false}', '')
            with patch.object(analysis_assets.subprocess, 'run', return_value=response), \
                    self.assertRaisesRegex(ValueError, 'ready engine setup'):
                analysis_assets.prepare(animal, [region], output, engine)
            self.assertFalse(output.exists())


if __name__ == '__main__':
    unittest.main()
