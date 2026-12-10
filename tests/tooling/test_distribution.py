import json
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts/build'))
import artifacts
import licenses
import toolchain
import verify_app


class DistributionTests(unittest.TestCase):
    def test_swift_notices_use_actual_checkout_directory_spelling(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            checkout = root / 'worker/.build/checkouts/EventSource'
            checkout.mkdir(parents=True)
            (checkout / 'LICENSE').write_text('Fictional dependency notice\n')
            pin = {'identity': 'eventsource', 'location': 'https://example.test/EventSource.git',
                   'state': {'revision': '0' * 40}}
            (root / 'worker/Package.resolved').write_text(json.dumps({'pins': [pin]}))
            destination = root / 'ThirdPartyLicenses'
            fonts = root / '.local/bin/MapResources'
            fonts.mkdir(parents=True)
            (fonts / 'LICENSE.txt').write_text('Fictional font license\n')
            with patch.object(licenses, 'ROOT', root), \
                    patch.object(licenses.maps, 'font_check'), \
                    patch.object(licenses.subprocess, 'check_output', return_value=b'{"packages":[]}'), \
                    patch.object(licenses, 'copy_notices', wraps=licenses.copy_notices) as copied:
                licenses.collect(destination)
            # Assert spelling even on case-insensitive disks, where the wrong path also opens.
            self.assertEqual(copied.call_args.args[0].name, 'EventSource')
            self.assertEqual((destination / 'Swift/eventsource/LICENSE').read_text(),
                             'Fictional dependency notice\n')
            self.assertEqual(json.loads((destination / 'index.json').read_text())[0], {
                'ecosystem': 'Swift', 'name': 'eventsource', 'repository': pin['location'],
                'revision': pin['state']['revision'], 'notices': ['LICENSE'],
            })
            self.assertEqual((destination / 'Maps/NotoSans-LICENSE.txt').read_text(), 'Fictional font license\n')

    def test_minimum_swift_matches_pinned_dependency(self):
        for version in ('Apple Swift version 6.3.0', 'Apple Swift version 6.4'):
            toolchain.swift_version(version)
        for version in ('Apple Swift version 6.2.3', 'Apple Swift version 5.10', 'unknown compiler'):
            with self.subTest(version=version), self.assertRaisesRegex(ValueError, 'Swift 6.3'):
                toolchain.swift_version(version)

    def test_macho_rejects_wrong_architecture_os_and_external_libraries(self):
        def check(arch='arm64', minimum='15.0', dependencies=(), paths=(), platform=1):
            commands = f'cmd LC_BUILD_VERSION\n cmdsize 32\n platform {platform}\n minos {minimum}\n'
            commands += ''.join(f'cmd LC_RPATH\n cmdsize 32\n path {path} (offset 12)\n' for path in paths)
            linked = '/fixture/worker:\n' + ''.join(f'\t{path} (compatibility version 1.0.0)\n' for path in dependencies)
            with patch.object(verify_app.subprocess, 'check_output', side_effect=[arch, commands, linked]), \
                    patch.object(verify_app.subprocess, 'run'):
                verify_app.verify_macho(Path('/fixture/worker'))
        check()
        check(minimum='11.0')
        for kwargs, message in [({'arch': 'x86_64'}, 'ARM64'),
                                ({'minimum': '15.1'}, 'newer than macOS 15'),
                                ({'platform': 2}, 'not built for macOS'),
                                ({'dependencies': ['/opt/homebrew/lib/libsqlite3.dylib']}, 'Nonportable library'),
                                ({'paths': ['/Users/developer/.local/lib']}, 'Nonportable runtime')]:
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(ValueError, message):
                check(**kwargs)

    def test_only_runtime_libraries_may_include_other_architectures(self):
        path = Path('/fixture/libswiftCompatibilitySpan.dylib')
        # Put Catalyst first to ensure its deployment target is never used.
        commands = ('cmd LC_BUILD_VERSION\n cmdsize 32\n platform 6\n minos 26.0\n'
                    'cmd LC_BUILD_VERSION\n cmdsize 32\n platform 1\n minos 11.0\n')
        linked = str(path) + ':\n\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0)\n'
        with patch.object(verify_app.subprocess, 'check_output', side_effect=['x86_64 arm64 arm64e', commands, linked]) as output, \
                patch.object(verify_app.subprocess, 'run'):
            verify_app.verify_macho(path, allow_universal=True)
            self.assertEqual(output.call_args_list[1].args[0], ['otool', '-arch', 'arm64', '-l', str(path)])
            self.assertEqual(output.call_args_list[2].args[0], ['otool', '-arch', 'arm64', '-L', str(path)])
        for arch, allowed in [('x86_64 arm64', False), ('x86_64 arm64e', True)]:
            with self.subTest(arch=arch, allowed=allowed), \
                    patch.object(verify_app.subprocess, 'check_output', return_value=arch), \
                    self.assertRaisesRegex(ValueError, 'ARM64'):
                verify_app.verify_macho(path, allow_universal=allowed)
        with patch.object(verify_app.subprocess, 'check_output', side_effect=['arm64', commands.replace('minos 11.0', 'minos 26.0')]), \
                self.assertRaisesRegex(ValueError, 'newer than macOS 15'):
            verify_app.verify_macho(path, allow_universal=True)

    def test_distribution_rejects_symlinks_outside_app(self):
        with tempfile.TemporaryDirectory() as temporary:
            app = Path(temporary) / 'Test.app'
            app.mkdir()
            (app / 'outside').symlink_to(app.parent)
            with self.assertRaisesRegex(ValueError, 'external symlink'):
                verify_app.app_files(app)

    def test_portable_validation_preserves_hash_checks_without_build_checkout(self):
        with tempfile.TemporaryDirectory() as temporary:
            app = Path(temporary) / 'Moved.app'
            resources = app / 'Contents/Resources'
            engine = resources / 'Engine'
            def put(path, body):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(body if isinstance(body, bytes) else body.encode())
            magic = bytes.fromhex('cffaedfe') + b'fixture'
            put(app / 'Contents/Info.plist', plistlib.dumps({'CFBundleExecutable': 'LibraryAtlas',
                'CFBundleShortVersionString': '0.1.0', 'LSMinimumSystemVersion': '15.0'}))
            put(app / 'Contents/MacOS/LibraryAtlas', magic)
            put(engine / 'library-atlas', magic)
            put(engine / 'development-model.json', '{"revision":"pin","files":{"config.json":{}}}')
            put(resources / 'README.md', 'project and dependency overview')
            put(resources / 'ThirdPartyLicenses/index.json', '[]')
            build = {'version': 'atlas-engine-build-1', 'source_digest': 'source', 'files': {}}
            put(engine / 'engine-build.json', json.dumps(dict(build, engine_sha256=artifacts.sha(engine / 'library-atlas'))))
            for kind, (worker, manifest_name, resource_names) in artifacts.ADAPTERS.items():
                put(engine / worker, magic)
                for name in resource_names:
                    put(engine / name / 'fixture', 'resource')
                put(engine / manifest_name, json.dumps({'version': 'atlas-adapter-build-1', 'kind': kind,
                    'inputs': {'missing-original-checkout': 'hash'},
                    'artifacts': artifacts.hashes(engine, (worker, *resource_names)),
                    'worker_sha256': artifacts.sha(engine / worker)}))
            put(engine / 'AtlasMap', magic)
            (engine / 'AtlasMap').chmod(0o755)
            put(engine / 'MapResources/font.ttf', 'fictional font')
            put(engine / 'AtlasMapRuntime/manifest.json', '{}')
            map_names = ('AtlasMap', 'MapResources/font.ttf', 'AtlasMapRuntime/manifest.json')
            put(engine / 'maps-build.json', json.dumps({'schema_version': 'atlas-map-build-v1',
                'files': {name: artifacts.sha(engine / name) for name in map_names}}))
            manifest = Path(temporary) / 'distribution.json'
            manifest.write_text(json.dumps({'version': 'atlas-app-distribution-1', 'files': verify_app.app_files(app)}))
            with patch.object(verify_app.swift_runtime, 'verify'), \
                    patch.object(verify_app.regional_assets, 'verify', return_value={'scope': 'separately tested fixture'}), \
                    patch.object(verify_app, 'verify_macho'), \
                    patch.object(verify_app.subprocess, 'check_output', return_value=json.dumps(build)), \
                    patch.object(verify_app.subprocess, 'run'):
                self.assertEqual(verify_app.verify(app, manifest)['architecture'], 'arm64')
                put(resources / 'README.md', 'changed dependency overview')
                with self.assertRaisesRegex(ValueError, 'distribution manifest'):
                    verify_app.verify(app, manifest)
                put(engine / 'AtlasNative', magic + b'changed')
                with self.assertRaisesRegex(ValueError, 'sources or artifacts changed'):
                    verify_app.verify(app)


if __name__ == '__main__':
    unittest.main()
