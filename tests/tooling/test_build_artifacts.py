from pathlib import Path
from contextlib import redirect_stdout
import io
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parents[2] / 'scripts/build'))
import artifacts as artifacts
import dependencies as dependencies
import inference as inference


class BuildArtifactsTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.output = self.root / '.local/bin'
        self.output.mkdir(parents=True)
        sources = (*artifacts.INFERENCE_SOURCES, *artifacts.NATIVE_SOURCES)
        for name in sources:
            self.put('native/' + name)
        package_sources = self.root / 'worker/Sources/AtlasInference'
        package_sources.mkdir(parents=True)
        for name in artifacts.INFERENCE_SOURCES:
            (package_sources / name).symlink_to('../../../native/' + name)
        for name in ('artifacts.py', 'inference.py', 'dependencies.py', 'swift_runtime.py',
                     'checkout_provenance.py',
                     'native.sh', 'ocr.py', 'faces.py'):
            self.put('scripts/build/' + name)
        for name in ('worker/Package.swift', 'patches/gemma4-final-prompt-logits.json',
                     'patches/gemma4-final-prompt-logits.patch',
                     '.local/ocr-backend/current/prefix/lib/libtesseract.a',
                     '.local/ocr-backend/current/prefix/lib/libleptonica.a',
                     '.local/ocr-backend/current/prefix/include/tesseract/api.h',
                     '.local/ocr-backend/current/ocr-build.json',
                     '.local/ocr-backend/current/OCRModels/eng.traineddata',
                     '.local/models/faces/yunet.onnx'):
            self.put(name)
        self.put('worker/Package.resolved', '{"pins": []}')
        self.put('.local/prefill-dependency.json', '{"toolchain": {"swift": "test"}}')
        self.put(dependencies.SOURCE.relative_to(dependencies.ROOT), 'pinned patched dependency')
        for name in artifacts.dependency_products():
            if name.suffix in ('.bundle', '.framework', '.swiftmodule'):
                self.put(name / 'resource')
            else:
                self.put(name)
        self.runtime_verify = patch.object(artifacts.swift_runtime, 'verify').start()
        self.addCleanup(patch.stopall)
        patch.object(artifacts.checkout_provenance, 'verify', return_value={'mlx-swift-lm': 'pin'}).start()
        patch.object(inference.swift_runtime, 'embed', side_effect=self.embed_runtime).start()

    def embed_runtime(self, binary, directory):
        directory.mkdir()
        (directory / 'manifest.json').write_text('{}')
        (directory / 'libswiftCompatibilitySpan.dylib').write_text('runtime fixture')

    def put(self, name, value='original'):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(value)
        return path

    def build_inference(self):
        with patch.object(inference.subprocess, 'run', side_effect=self.prepare_dependency), redirect_stdout(io.StringIO()):
            inference.build(self.root)

    def prepare_dependency(self, command, **kwargs):
        artifacts.write_manifest(self.root / '.local/prefill-dependency.json', {
            'inputs': dependencies.build_inputs(self.root), 'toolchain': {'swift': 'test'},
            'products': artifacts.hashes(self.root, artifacts.dependency_products()),
        })

    def build_native(self):
        for name in ('AtlasNative', 'FaceModels/yunet.onnx', 'OCRModels/eng.traineddata',
                     'AtlasNativeRuntime/manifest.json'):
            self.put(Path('.local/bin') / name)
        artifacts.record_adapter(self.root, self.output, 'native',
                                 artifacts.adapter_inputs(self.root, 'native'), {'swift': 'test'})

    def test_dependency_cache_requires_complete_unchanged_products_and_toolchain(self):
        saved = {'inputs': {'package': 'pin'}, 'toolchain': {'xcode': 'one'},
                 'products': artifacts.hashes(self.root, artifacts.dependency_products())}
        matches = lambda: dependencies.cache_matches(saved, saved['inputs'], saved['toolchain'], self.root)
        self.assertTrue(matches())
        for name in ('AtlasInference',
                     'opencv2.framework/resource', 'mlx-swift_Cmlx.bundle/resource'):
            with self.subTest(product=name):
                path = self.root / artifacts.PRODUCTS / name
                original = path.read_bytes()
                path.unlink()
                self.assertFalse(matches())
                path.write_bytes(b'corrupt')
                self.assertFalse(matches())
                path.write_bytes(original)
        self.assertFalse(dependencies.cache_matches(saved, saved['inputs'], {'xcode': 'two'}, self.root))
        self.assertFalse(dependencies.cache_matches({}, saved['inputs'], saved['toolchain'], self.root))

    def test_dependency_inputs_follow_canonical_inference_sources(self):
        inputs = dependencies.build_inputs(self.root)
        saved = {'inputs': inputs, 'toolchain': {'xcode': 'one'},
                 'products': artifacts.hashes(self.root, artifacts.dependency_products())}
        self.put('native/AtlasBatch.swift', 'edited canonical source')
        updated = dependencies.build_inputs(self.root)
        self.assertNotEqual(inputs, updated)
        self.assertFalse(dependencies.cache_matches(saved, updated, saved['toolchain'], self.root))

    def test_dirty_dependencies_block_cached_builds_and_desktop_only_packaging(self):
        self.build_inference()
        self.build_native()
        with patch.object(artifacts.checkout_provenance, 'verify',
                          side_effect=ValueError('Modified dependency checkout')):
            with self.assertRaisesRegex(ValueError, 'Modified dependency'):
                dependencies.build_inputs(self.root)
            for kind in artifacts.ADAPTERS:
                with self.subTest(kind=kind), self.assertRaisesRegex(ValueError, 'Modified dependency'):
                    artifacts.verify_adapter(self.root, self.output, kind)
            with self.assertRaisesRegex(ValueError, 'Modified dependency'):
                artifacts.copy_adapters(self.root, self.root / 'DirtyEngine')

    def test_rebuild_replaces_resources_and_removes_obsolete_files(self):
        self.build_inference()
        bundle = artifacts.BUNDLES[0]
        self.put(Path('.local/bin') / bundle / 'obsolete', 'old dependency resource')
        self.put(artifacts.PRODUCTS / bundle / 'resource', 'updated dependency resource')
        self.build_inference()
        self.assertEqual((self.output / bundle / 'resource').read_text(), 'updated dependency resource')
        self.assertFalse((self.output / bundle / 'obsolete').exists())
        manifest = artifacts.verify_adapter(self.root, self.output, 'inference')
        self.assertIn(bundle, manifest['artifacts'])
        self.assertEqual(set(manifest['source_hashes']), set(artifacts.INFERENCE_SOURCES))

    def test_failed_compile_or_resource_copy_preserves_previous_installation(self):
        self.build_inference()
        original = artifacts.hashes(self.output, ('AtlasInference', *artifacts.BUNDLES, 'inference-dependencies.json'))
        def fail_compile(command, **kwargs):
            raise subprocess.CalledProcessError(1, command)
        with patch.object(inference.subprocess, 'run', side_effect=fail_compile):
            with self.assertRaises(subprocess.CalledProcessError):
                inference.build(self.root)
        with patch.object(inference.subprocess, 'run'), \
                patch.object(inference.shutil, 'copytree', side_effect=OSError('copy failed')):
            with self.assertRaises(OSError):
                inference.build(self.root)
        self.assertEqual(original, artifacts.hashes(self.output, original))

    def test_changed_staging_input_does_not_publish_new_inference(self):
        self.build_inference()
        original = artifacts.hashes(self.output, ('AtlasInference', *artifacts.BUNDLES, 'inference-dependencies.json'))
        def change_source(binary, directory):
            self.embed_runtime(binary, directory)
            self.put('native/AtlasBatch.swift', 'changed while staging')
        with patch.object(inference.subprocess, 'run'), \
                patch.object(inference.swift_runtime, 'embed', side_effect=change_source):
            with self.assertRaisesRegex(ValueError, 'inputs changed'):
                inference.build(self.root)
        self.assertEqual(original, artifacts.hashes(self.output, original))

    def test_source_changed_after_package_build_cannot_be_staged_as_current(self):
        self.build_inference()
        original = artifacts.hashes(self.output, ('AtlasInference', 'inference-dependencies.json'))
        self.put('native/AtlasInference.swift', 'edited after package build')
        with patch.object(inference.subprocess, 'run'):
            with self.assertRaisesRegex(ValueError, 'changed after compilation'):
                inference.build(self.root)
        self.assertEqual(original, artifacts.hashes(self.output, original))

    def test_corrupt_resource_copy_does_not_publish_new_inference(self):
        self.build_inference()
        original = artifacts.hashes(self.output, ('AtlasInference', *artifacts.BUNDLES, 'inference-dependencies.json'))
        copy = shutil.copytree
        def corrupt_copy(source, target, *args, **kwargs):
            result = copy(source, target, *args, **kwargs)
            (Path(target) / 'resource').write_text('corrupt copy')
            return result
        with patch.object(inference.subprocess, 'run'), \
                patch.object(inference.shutil, 'copytree', side_effect=corrupt_copy):
            with self.assertRaisesRegex(ValueError, 'Copied inference resources differ'):
                inference.build(self.root)
        self.assertEqual(original, artifacts.hashes(self.output, original))

    def test_corrupt_executable_copy_does_not_publish_new_inference(self):
        self.build_inference()
        original = artifacts.hashes(self.output, ('AtlasInference', *artifacts.BUNDLES, 'inference-dependencies.json'))
        copy = shutil.copy2
        def corrupt_copy(source, target, *args, **kwargs):
            result = copy(source, target, *args, **kwargs)
            if Path(target).name == 'AtlasInference':
                Path(target).write_text('corrupted package executable')
            return result
        with patch.object(inference.subprocess, 'run'), \
                patch.object(inference.shutil, 'copy2', side_effect=corrupt_copy):
            with self.assertRaisesRegex(ValueError, 'Copied inference executable differs'):
                inference.build(self.root)
        self.assertEqual(original, artifacts.hashes(self.output, original))

    def test_native_verification_rejects_changed_source_header_library_and_models(self):
        self.build_native()
        artifacts.verify_adapter(self.root, self.output, 'native')
        for name in ('native/AtlasNative.swift', 'native/AtlasOCR.h', 'native/AtlasFace.mm',
                     '.local/ocr-backend/current/prefix/lib/libtesseract.a',
                     '.local/bin/AtlasNative', '.local/bin/FaceModels/yunet.onnx',
                     '.local/bin/OCRModels/eng.traineddata'):
            with self.subTest(input=name):
                path = self.root / name
                original = path.read_bytes()
                path.write_bytes(b'changed')
                with self.assertRaisesRegex(ValueError, 'run a full build'):
                    artifacts.verify_adapter(self.root, self.output, 'native')
                path.write_bytes(original)

    def test_old_native_build_without_manifest_requires_full_build(self):
        self.put('.local/bin/AtlasNative')
        with self.assertRaisesRegex(ValueError, 'run a full build'):
            artifacts.verify_adapter(self.root, self.output, 'native')

    def test_partial_install_failure_restores_previous_artifacts(self):
        self.build_inference()
        names = ('AtlasInference', *artifacts.BUNDLES, 'inference-dependencies.json')
        original = artifacts.hashes(self.output, names)
        stage = self.root / 'stage'
        shutil.copytree(self.output, stage)
        (stage / 'AtlasInference').write_text('new binary')
        replace = Path.replace
        def fail_resource_move(path, target):
            if path == stage / artifacts.BUNDLES[0]:
                raise OSError('interrupted installation')
            return replace(path, target)
        with patch.object(Path, 'replace', fail_resource_move):
            with self.assertRaises(OSError):
                artifacts.install_adapter(stage, self.output, 'inference')
        self.assertEqual(original, artifacts.hashes(self.output, names))

    def test_runtime_changes_invalidate_packaged_worker(self):
        self.build_inference()
        runtime = self.output / 'AtlasInferenceRuntime/libswiftCompatibilitySpan.dylib'
        runtime.write_text('changed runtime')
        with self.assertRaisesRegex(ValueError, 'run a full build'):
            artifacts.verify_adapter(self.root, self.output, 'inference')

    def test_packaging_checks_copied_artifacts(self):
        self.build_inference()
        self.build_native()
        destination = self.root / 'Engine'
        artifacts.copy_adapters(self.root, destination)
        for kind in artifacts.ADAPTERS:
            artifacts.verify_adapter(self.root, destination, kind)
        copy = shutil.copy2
        def corrupt_copy(source, target, **kwargs):
            result = copy(source, target, **kwargs)
            if Path(target).name == 'AtlasNative':
                Path(target).write_text('broken copy')
            return result
        with patch.object(artifacts.shutil, 'copy2', side_effect=corrupt_copy):
            with self.assertRaisesRegex(ValueError, 'run a full build'):
                artifacts.copy_adapters(self.root, self.root / 'BrokenEngine')


if __name__ == '__main__':
    unittest.main()
