import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts/build'))

import default_assets


class DefaultAssetsTest(unittest.TestCase):
    def test_seed_reuses_valid_seeds_and_rebuilds_rejected_ones(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            seeds, animal, pack = root / 'seeds', root / 'animal', root / 'pack'
            for directory in (seeds, animal, pack):
                directory.mkdir()
                (directory / 'manifest.json').write_text('{}')
            with patch.multiple(default_assets, SEEDS=seeds, ANIMAL=animal, PACK=pack), \
                    patch.object(default_assets.analysis_assets, 'validate_engine') as validate, \
                    patch.object(default_assets.analysis_assets, 'prepare') as prepare:
                self.assertTrue(default_assets.seed(root / 'engine')['reused'])
                prepare.assert_not_called()
                validate.side_effect = ValueError('engine changed')
                self.assertFalse(default_assets.seed(root / 'engine')['reused'])
                prepare.assert_called_once_with(animal / 'manifest.json', [pack], seeds, root / 'engine')
                self.assertFalse(seeds.exists())

    def test_seed_needs_the_bootstrap_animal_model(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            with patch.multiple(default_assets, SEEDS=root / 'seeds', ANIMAL=root / 'animal'):
                with self.assertRaisesRegex(ValueError, 'bootstrap'):
                    default_assets.seed(root / 'engine')

    def test_conversion_falls_back_to_a_pinned_uv_environment(self):
        with patch.object(default_assets, 'toolchain_present', return_value=False), \
                patch.object(default_assets.shutil, 'which', return_value='/fictional/uv'), \
                patch.object(default_assets.subprocess, 'run') as run:
            default_assets.convert()
        command = run.call_args.args[0]
        self.assertEqual(command[:2], ['/fictional/uv', 'run'])
        for name, version in default_assets.animal_identity.TOOLCHAIN.items():
            self.assertIn('%s==%s' % (name, version), command)


if __name__ == '__main__':
    unittest.main()
