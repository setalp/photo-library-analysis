import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts/build'))
import regional_assets
from artifacts import sha


class RegionalPackagingTests(unittest.TestCase):
    def fixture(self, root):
        engine = root / 'library-atlas'
        engine.write_bytes(b'fictional engine')
        resources = root / 'MapResources'
        resources.mkdir()
        files = {}
        for name in ('NotoSans-Regular.ttf', 'LICENSE.txt', 'style.json'):
            path = resources / name
            path.write_text('Fictional ' + name)
            files[name] = sha(path)
        catalog = {'schema_version': 'regional-preparation-catalog-1', 'policy': 'fixture',
                   'source': {'url': 'https://s3.us-west-2.amazonaws.com/us-west-2.opendata.source.coop/protomaps/openstreetmap/v4.pmtiles?versionId=fixture',
                              'version_id': 'fixture', 'etag': '"fixture"', 'bytes': 1234},
                   'grid': {'zoom': 11, 'size': 2048, 'detail_zoom': 15}, 'resources': files,
                   'runtime': {'network': 'fixed public source ranges during preparation only',
                               'external_tool': '/usr/bin/curl', 'analysis_network': False,
                               'python_required': False, 'go_required': False}}
        return engine, catalog

    def response(self, catalog):
        return subprocess.CompletedProcess([], 0, json.dumps(catalog).encode(), b'')

    def test_bundle_verifies_compiled_recipe_resources_and_never_creates_a_run(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            engine, catalog = self.fixture(root)
            with patch.object(regional_assets.subprocess, 'run', return_value=self.response(catalog)) as run:
                regional_assets.bundle(engine)
                receipt = regional_assets.verify(engine)
            self.assertEqual(receipt['grid_zoom'], 11)
            self.assertFalse(receipt['analysis_network'])
            self.assertTrue(all(call.args[0] == [str(engine), 'regional-assets-catalog']
                                for call in run.call_args_list))
            self.assertFalse((root / 'atlas.sqlite3').exists())
            (root / 'MapResources/style.json').write_text('changed')
            with patch.object(regional_assets.subprocess, 'run', return_value=self.response(catalog)), \
                    self.assertRaisesRegex(ValueError, 'resource changed'):
                regional_assets.verify(engine)

    def test_changed_catalog_and_unsafe_source_or_runtime_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            engine, catalog = self.fixture(Path(directory))
            with patch.object(regional_assets.subprocess, 'run', return_value=self.response(catalog)):
                regional_assets.bundle(engine)
            changed = copy.deepcopy(catalog)
            changed['policy'] = 'other'
            with patch.object(regional_assets.subprocess, 'run', return_value=self.response(changed)), \
                    self.assertRaisesRegex(ValueError, 'differs'):
                regional_assets.verify(engine)
            for field in ('source', 'runtime'):
                changed = copy.deepcopy(catalog)
                if field == 'source':
                    changed['source']['url'] = 'https://example.test/?lat=1&lon=2'
                else:
                    changed['runtime']['python_required'] = True
                with patch.object(regional_assets.subprocess, 'run', return_value=self.response(changed)), \
                        self.assertRaises(ValueError):
                    regional_assets.compiled(engine)


if __name__ == '__main__':
    unittest.main()
