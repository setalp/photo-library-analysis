from contextlib import redirect_stdout
import hashlib
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parents[2] / 'scripts/build'))
import faces


class FaceModelChecks(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name) / 'faces'
        self.models = [('fixture', 'folder', 'model', hashlib.sha256(b'weights').hexdigest())]
        for name, value in (('DEST', self.directory), ('MODELS', self.models)):
            context = patch.object(faces, name, value)
            context.start()
            self.addCleanup(context.stop)
        context = patch.object(faces, 'fetch', side_effect=AssertionError('check must not fetch'))
        context.start()
        self.addCleanup(context.stop)

    def write_models(self):
        self.directory.mkdir()
        (self.directory / 'fixture.onnx').write_bytes(b'weights')
        (self.directory / 'fixture-LICENSE').write_text('Fixture license')

    def check(self):
        with redirect_stdout(io.StringIO()):
            faces.main(['--check'])

    def test_valid_check_leaves_files_unchanged(self):
        self.write_models()
        before = {p.name: (p.read_bytes(), p.stat().st_mtime_ns) for p in self.directory.iterdir()}
        self.check()
        after = {p.name: (p.read_bytes(), p.stat().st_mtime_ns) for p in self.directory.iterdir()}
        self.assertEqual(before, after)

    def test_missing_check_does_not_create_model_directory(self):
        with self.assertRaises(SystemExit):
            self.check()
        self.assertFalse(self.directory.exists())

    def test_corrupt_check_does_not_replace_weights(self):
        self.write_models()
        weights = self.directory / 'fixture.onnx'
        weights.write_bytes(b'corrupt')
        with self.assertRaisesRegex(SystemExit, 'Unexpected model checksum'):
            self.check()
        self.assertEqual(weights.read_bytes(), b'corrupt')

    def test_missing_or_empty_license_fails(self):
        self.write_models()
        license_file = self.directory / 'fixture-LICENSE'
        license_file.unlink()
        with self.assertRaises(SystemExit):
            self.check()
        license_file.write_text(' \n')
        with self.assertRaisesRegex(SystemExit, 'Missing model license'):
            self.check()
