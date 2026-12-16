import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).parents[2] / 'scripts/build'))
import checkout_provenance


class CheckoutProvenanceTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name) / 'project'
        self.checkouts = self.root / 'worker/.build/checkouts'
        self.checkouts.mkdir(parents=True)
        self.original = b'let logits = hidden\n'
        self.patched = b'let logits = hidden.last\n'
        self.gemma = self.make_repo('mlx-swift-lm', {
            checkout_provenance.GEMMA_SOURCE: self.original,
            'Libraries/Other.swift': b'let other = true\n',
        })
        self.support = self.make_repo('Support', {
            '.gitignore': b'Ignored.swift\n.build/\n.swiftpm/\n',
            'Sources/Support.swift': b'let support = true\n',
        })
        self.pins = [self.pin('mlx-swift-lm', self.gemma), self.pin('support', self.support)]
        self.write_pins()
        patch = self.root / 'patches/gemma4-final-prompt-logits.json'
        patch.parent.mkdir()
        patch.write_text(json.dumps({
            'original_source_sha256': hashlib.sha256(self.original).hexdigest(),
            'patched_source_sha256': hashlib.sha256(self.patched).hexdigest(),
        }))
        (self.gemma / checkout_provenance.GEMMA_SOURCE).write_bytes(self.patched)

    def git(self, directory, *args):
        return subprocess.check_output([
            'git', '-C', str(directory), '-c', 'user.name=Fixture',
            '-c', 'user.email=fixture@example.test', '-c', 'commit.gpgsign=false',
            '-c', 'protocol.file.allow=always', *args], stderr=subprocess.PIPE).decode().strip()

    def make_repo(self, name, files):
        directory = self.checkouts / name
        directory.mkdir()
        self.git(directory, 'init', '-q')
        for name, data in files.items():
            path = directory / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        self.git(directory, 'add', '.')
        self.git(directory, 'commit', '-qm', 'Pinned fixture')
        return directory

    def pin(self, name, directory):
        return {'identity': name, 'kind': 'remoteSourceControl',
                'state': {'revision': self.git(directory, 'rev-parse', 'HEAD')}}

    def write_pins(self):
        (self.root / 'worker/Package.resolved').write_text(json.dumps({'pins': self.pins}))

    def add_submodule(self):
        origin = self.make_repo('submodule-origin', {'Nested.swift': b'let nested = true\n',
                                                   '.gitignore': b'Ignored.swift\n'})
        self.git(self.support, 'submodule', 'add', '-q', str(origin), 'Vendor/Library')
        self.git(self.support, 'commit', '-qam', 'Pin nested source')
        self.pins[1] = self.pin('support', self.support)
        self.write_pins()
        return self.support / 'Vendor/Library'

    def test_exact_patch_and_locked_revisions_pass(self):
        self.assertEqual(checkout_provenance.verify(self.root),
                         {pin['identity']: pin['state']['revision'] for pin in self.pins})

    def test_unpatched_source_only_passes_before_bootstrap_patch(self):
        (self.gemma / checkout_provenance.GEMMA_SOURCE).write_bytes(self.original)
        with self.assertRaisesRegex(ValueError, 'Gemma source differs'):
            checkout_provenance.verify(self.root)
        checkout_provenance.verify(self.root, allow_unpatched=True)

    def test_superseded_patch_revision_passes_only_before_repatching(self):
        older = self.patched + b'let older = true\n'
        (self.gemma / checkout_provenance.GEMMA_SOURCE).write_bytes(older)
        manifest = self.root / 'patches/gemma4-final-prompt-logits.json'
        pin = json.loads(manifest.read_text())
        pin['superseded_patched_source_sha256'] = [hashlib.sha256(older).hexdigest()]
        manifest.write_text(json.dumps(pin))
        with self.assertRaisesRegex(ValueError, 'Gemma source differs'):
            checkout_provenance.verify(self.root)
        checkout_provenance.verify(self.root, allow_unpatched=True)

    def test_other_patch_and_wrong_patch_base_fail(self):
        source = self.gemma / checkout_provenance.GEMMA_SOURCE
        source.write_bytes(self.patched + b'let extra = true\n')
        with self.assertRaisesRegex(ValueError, 'Gemma source differs'):
            checkout_provenance.verify(self.root, allow_unpatched=True)
        source.write_bytes(self.patched)
        manifest = self.root / 'patches/gemma4-final-prompt-logits.json'
        pin = json.loads(manifest.read_text())
        pin['original_source_sha256'] = '0' * 64
        manifest.write_text(json.dumps(pin))
        with self.assertRaisesRegex(ValueError, 'patch base'):
            checkout_provenance.verify(self.root)

    def test_staged_patch_is_not_an_allowed_worktree_patch(self):
        self.git(self.gemma, 'add', checkout_provenance.GEMMA_SOURCE)
        with self.assertRaisesRegex(ValueError, 'Modified dependency'):
            checkout_provenance.verify(self.root)

    def test_tracked_edits_and_staged_only_edits_fail(self):
        source = self.support / 'Sources/Support.swift'
        original = source.read_bytes()
        source.write_bytes(b'changed\n')
        with self.assertRaisesRegex(ValueError, 'Modified dependency'):
            checkout_provenance.verify(self.root)
        self.git(self.support, 'add', 'Sources/Support.swift')
        source.write_bytes(original)
        with self.assertRaisesRegex(ValueError, 'Modified dependency'):
            checkout_provenance.verify(self.root)

    def test_wrong_checkout_revision_fails_even_with_clean_worktree(self):
        self.git(self.support, 'commit', '--allow-empty', '-qm', 'Unpinned commit')
        with self.assertRaisesRegex(ValueError, 'revision mismatch'):
            checkout_provenance.verify(self.root)

    def test_missing_checkout_fails(self):
        shutil.rmtree(self.support)
        with self.assertRaisesRegex(ValueError, 'Missing Swift dependency'):
            checkout_provenance.verify(self.root)

    def test_untracked_and_ignored_source_additions_fail(self):
        for name in ('New.swift', 'Ignored.swift'):
            with self.subTest(name=name):
                source = self.support / name
                source.write_text('let injected = true\n')
                with self.assertRaisesRegex(ValueError, 'Untracked dependency file'):
                    checkout_provenance.verify(self.root)
                source.unlink()

    def test_generated_tool_state_does_not_make_checkout_dirty(self):
        for name in ('.build/debug/generated.swift', '.swiftpm/configuration/state.json', '.DS_Store'):
            path = self.support / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('generated tool state')
        checkout_provenance.verify(self.root)

    def test_assume_unchanged_and_skip_worktree_flags_are_rejected(self):
        for flag in ('assume-unchanged', 'skip-worktree'):
            with self.subTest(flag=flag):
                self.git(self.support, 'update-index', '--' + flag, 'Sources/Support.swift')
                with self.assertRaisesRegex(ValueError, 'index flags'):
                    checkout_provenance.verify(self.root)
                self.git(self.support, 'update-index', '--no-' + flag, 'Sources/Support.swift')

    def test_submodule_source_edits_and_wrong_revisions_fail(self):
        nested = self.add_submodule()
        checkout_provenance.verify(self.root)
        source = nested / 'Nested.swift'
        source.write_text('modified nested source\n')
        with self.assertRaisesRegex(ValueError, 'Modified dependency'):
            checkout_provenance.verify(self.root)
        self.git(nested, 'add', 'Nested.swift')
        with self.assertRaisesRegex(ValueError, 'Modified dependency'):
            checkout_provenance.verify(self.root)
        self.git(nested, 'commit', '-qm', 'Unpinned nested change')
        with self.assertRaisesRegex(ValueError, 'Modified dependency|revision mismatch'):
            checkout_provenance.verify(self.root)

    def test_submodule_ignored_files_and_hidden_index_flags_fail(self):
        nested = self.add_submodule()
        injected = nested / 'Ignored.swift'
        injected.write_text('new nested source\n')
        with self.assertRaisesRegex(ValueError, 'Untracked dependency file'):
            checkout_provenance.verify(self.root)
        injected.unlink()
        self.git(nested, 'update-index', '--assume-unchanged', 'Nested.swift')
        with self.assertRaisesRegex(ValueError, 'index flags'):
            checkout_provenance.verify(self.root)

    def test_missing_submodule_fails(self):
        nested = self.add_submodule()
        shutil.rmtree(nested)
        with self.assertRaisesRegex(ValueError, 'Modified dependency|Missing Git dependency'):
            checkout_provenance.verify(self.root)


if __name__ == '__main__':
    unittest.main()
