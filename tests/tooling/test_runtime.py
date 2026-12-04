import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parents[2] / 'scripts/build'))
import swift_runtime
import verify_engine


class RuntimePackagingTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.binary = self.root / 'Worker'
        self.binary.write_text('worker')
        self.runtime = self.root / 'WorkerRuntime'
        self.runtime.mkdir()
        self.library = self.runtime / 'libswiftCompatibilitySpan.dylib'
        self.library.write_text('compatibility runtime')
        self.manifest()

    def manifest(self):
        (self.runtime / 'manifest.json').write_text(json.dumps(
            {'version': 'atlas-swift-runtime-1', 'libraries': swift_runtime.libraries(self.runtime)}))

    def commands(self, binary):
        if binary == self.binary:
            return ['@rpath/libswiftCompatibilitySpan.dylib'], ['@loader_path/WorkerRuntime', '/usr/lib/swift']
        return ['@rpath/libswiftCompatibilitySpan.dylib', '/usr/lib/libSystem.B.dylib'], []

    def test_runtime_closure_uses_inherited_paths_and_rejects_missing_or_corrupt_libraries(self):
        with patch.object(swift_runtime, 'load_commands', side_effect=self.commands):
            swift_runtime.verify(self.binary, self.runtime)
            self.library.write_text('corrupt')
            with self.assertRaisesRegex(ValueError, 'libraries changed'):
                swift_runtime.verify(self.binary, self.runtime)
            self.library.unlink()
            self.manifest()
            with self.assertRaisesRegex(ValueError, 'Unbundled runtime dependency'):
                swift_runtime.verify(self.binary, self.runtime)

    def test_runtime_closure_rejects_transitive_external_dependencies(self):
        def commands(binary):
            if binary == self.library:
                return ['/private/developer/libExternal.dylib'], []
            return self.commands(binary)
        with patch.object(swift_runtime, 'load_commands', side_effect=commands):
            with self.assertRaisesRegex(ValueError, 'libExternal'):
                swift_runtime.verify(self.binary, self.runtime)

    def test_app_manifest_can_live_outside_the_code_directory(self):
        manifest = self.root / 'Resources/swift-runtime.json'
        manifest.parent.mkdir()
        (self.runtime / 'manifest.json').replace(manifest)
        with patch.object(swift_runtime, 'load_commands', side_effect=self.commands):
            swift_runtime.verify(self.binary, self.runtime, manifest)
        self.assertEqual([p.name for p in self.runtime.iterdir()], [self.library.name])

    def test_embedding_retains_signed_runtime_and_removes_signing_backup(self):
        destination = self.root / 'EmbeddedRuntime'
        def copy(command, **kwargs):
            (destination / self.library.name).write_bytes(b'signed runtime')
            (destination / (self.library.name + '.original')).write_bytes(b'unsigned backup')
        def commands(binary):
            if binary == self.binary:
                return ['@rpath/' + self.library.name], ['@loader_path/EmbeddedRuntime']
            return ['/usr/lib/libSystem.B.dylib'], []
        with patch.object(swift_runtime.subprocess, 'run', side_effect=copy), \
                patch.object(swift_runtime, 'load_commands', side_effect=commands):
            swift_runtime.embed(self.binary, destination)
        self.assertEqual((destination / self.library.name).read_bytes(), b'signed runtime')
        self.assertEqual({p.name for p in destination.iterdir()}, {self.library.name, 'manifest.json'})
        recorded = json.loads((destination / 'manifest.json').read_text())
        self.assertEqual(recorded['libraries'][self.library.name],
                         hashlib.sha256(b'signed runtime').hexdigest())

    def test_engine_manifest_is_bound_to_verified_bytes(self):
        manifest = {'version': 'fixture'}
        with patch.object(verify_engine, 'verify'), \
                patch.object(verify_engine.subprocess, 'check_output', return_value=json.dumps(manifest)):
            result = verify_engine.inspect_engine(self.binary)
            self.assertEqual(result['engine_sha256'], hashlib.sha256(b'worker').hexdigest())
        def replace(*args, **kwargs):
            self.binary.write_text('concurrent replacement')
            return json.dumps(manifest)
        with patch.object(verify_engine, 'verify'), \
                patch.object(verify_engine.subprocess, 'check_output', side_effect=replace):
            with self.assertRaisesRegex(ValueError, 'changed during verification'):
                verify_engine.inspect_engine(self.binary)


if __name__ == '__main__':
    unittest.main()
