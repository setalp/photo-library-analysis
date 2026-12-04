from contextlib import redirect_stdout
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parents[2] / 'scripts/build'))
import artifacts as artifacts
import ocr as ocr


class OCRPreparationTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.backend = self.root / '.local/ocr-backend'
        for name in ('ocr.py', 'artifacts.py'):
            self.put('scripts/build/' + name)
        pins = {}
        for name in ocr.ARTIFACTS:
            path = self.put('.local/ocr-backend/downloads/' + name)
            pins[name] = ('unused-url', artifacts.sha(path))
        self.addCleanup(patch.stopall)
        patch.object(ocr, 'ARTIFACTS', pins).start()
        patch.object(ocr, 'toolchain_identity', side_effect=lambda: {'clang': 'one'}).start()
        patch.object(ocr.subprocess, 'check_output', return_value='cmake test').start()
        patch.object(ocr.subprocess, 'run', side_effect=AssertionError('Unexpected download or compiler')).start()
        self.compiler = patch.object(ocr, 'compile_generation', side_effect=self.compile).start()

    def put(self, name, content='fixture'):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
        return path

    def compile(self, generation, downloads):
        for name in ('prefix/lib/libleptonica.a', 'prefix/lib/libtesseract.a',
                     'prefix/include/leptonica/allheaders.h', 'prefix/include/tesseract/baseapi.h',
                     'OCRModels/eng.traineddata', 'OCRModels/hin.traineddata', 'OCRModels/tessdata-LICENSE',
                     'OCRModels/tesseract-LICENSE', 'OCRModels/leptonica-LICENSE'):
            self.put(generation.relative_to(self.root) / name, 'compiled product')

    def build(self):
        with redirect_stdout(io.StringIO()):
            return ocr.build(self.root)

    def test_warm_cache_repairs_missing_corrupt_and_empty_products(self):
        current = self.build()
        self.build()
        self.assertEqual(self.compiler.call_count, 1)
        for name, corruption in (('prefix/include/tesseract/baseapi.h', None),
                                 ('prefix/lib/libleptonica.a', b''),
                                 ('OCRModels/tesseract-LICENSE', b'wrong license')):
            with self.subTest(name=name):
                original = current.resolve()
                path = current / name
                if corruption is None:
                    path.unlink()
                else:
                    path.write_bytes(corruption)
                self.build()
                self.assertNotEqual(current.resolve(), original)
                self.assertTrue((current / name).read_bytes())
        self.assertEqual(self.compiler.call_count, 4)

    def test_source_flags_and_toolchain_changes_invalidate_cache(self):
        self.build()
        self.put('scripts/build/ocr.py', 'changed build configuration')
        self.build()
        with patch.object(ocr, 'COMMON_FLAGS', (*ocr.COMMON_FLAGS, '-DCHANGED=ON')):
            self.build()
            with patch.object(ocr, 'toolchain_identity', return_value={'clang': 'two'}):
                self.build()
        self.assertEqual(self.compiler.call_count, 4)

    def test_failed_rebuild_and_abandoned_stage_preserve_selected_generation(self):
        current = self.build()
        original = current.resolve()
        saved = artifacts.hashes(current, ('prefix', 'OCRModels', 'ocr-build.json'))
        self.put('.local/bin/OCRModels/eng.traineddata', 'installed native model')
        (self.backend / 'generations/abandoned').mkdir()
        self.build()
        self.assertEqual(self.compiler.call_count, 1)
        self.put('scripts/build/ocr.py', 'trigger rebuild')
        def fail(generation, downloads):
            self.put(generation.relative_to(self.root) / 'prefix/lib/libleptonica.a', 'partial')
            raise subprocess.CalledProcessError(1, ['cmake'])
        self.compiler.side_effect = fail
        with self.assertRaises(subprocess.CalledProcessError):
            self.build()
        self.assertEqual(current.resolve(), original)
        self.assertEqual(saved, artifacts.hashes(current, saved))
        self.assertEqual((self.root / '.local/bin/OCRModels/eng.traineddata').read_text(), 'installed native model')


if __name__ == '__main__':
    unittest.main()
