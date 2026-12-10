import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('repository', Path(__file__).parents[2] / 'scripts/check_repository.py')
repository = importlib.util.module_from_spec(spec)
spec.loader.exec_module(repository)


class RepositoryChecks(unittest.TestCase):
    def test_forced_ignored_runtime_artifacts_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            (root / '.gitignore').write_text('*.sqlite3\n')
            (root / 'run.sqlite3').write_bytes(b'private data')
            subprocess.run(['git', 'add', '-f', 'run.sqlite3'], cwd=root, check=True)
            _, failures = repository.check(root, tracked_only=True)
            self.assertEqual(len(failures), 1)

    def test_workspace_outputs_with_arbitrary_names_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            (root / 'study').mkdir()
            (root / 'study/atlas.json').write_text('{}')
            (root / 'study/custom-report.txt').write_text('private observations')
            _, failures = repository.check(root)
            self.assertTrue(any('custom-report.txt' in row for row in failures))

    def test_only_named_public_dataset_is_allowed(self):
        self.assertIsNone(repository.problem(Path('data/places.zip'), b'data'))
        self.assertIsNotNone(repository.problem(Path('data/takeout.zip'), b'data'))
        self.assertIsNotNone(repository.problem(Path('exports/custom.md'), b'data'))
        self.assertIsNotNone(repository.problem(Path('atlas.sqlite3-wal'), b'data'))
        self.assertIsNotNone(repository.problem(Path('atlas.db-shm'), b'data'))

    def test_credential_value_is_never_reported(self):
        secret = b'ghp_' + b'x' * 36
        issue = repository.problem(Path('config.txt'), secret)
        self.assertIn('credential', issue)
        self.assertNotIn(secret.decode(), issue)

    def test_reports_and_editor_backups_stay_out_of_the_index(self):
        names = ['dossier-' + 'a' * 64 + '.md', 'dossier-' + 'a' * 64 + '.json',
                 'attachment-' + 'b' * 64 + '.manifest.json',
                 'evidence-' + 'c' * 16 + '.md', 'evidence-' + 'd' * 64 + '.manifest.json',
                 'question-audit.json', 'development-validation.json',
                 'prelaunch-fixes-validation-2026-11-24.json',
                 'fresh-run-readiness-2026-11-24.json', 'pre-run-review-2026-11-24.md',
                 'attribution-audit.json', 'notes.md.bak', 'source.rs~', '.editor.swp']
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            (root / '.gitignore').write_text((repository.ROOT / '.gitignore').read_text())
            for name in names:
                (root / name).write_text('synthetic generated output')
            ignored = subprocess.check_output(['git', 'check-ignore', *names], cwd=root, text=True).splitlines()
            self.assertEqual(set(ignored), set(names))
            subprocess.run(['git', 'add', '-f', *names], cwd=root, check=True)
            _, failures = repository.check(root, tracked_only=True)
            self.assertEqual(len(failures), len(names))
        for name in ('tests/fixtures/prelaunch-holdout-v1.json',
                     'contracts/observation.schema.json',
                     'contracts/predictive-dossier-v1.fixture.json'):
            self.assertIsNone(repository.problem(Path(name), b'{}'))

    def test_all_supported_media_are_ignored_and_rejected_if_forced(self):
        extensions = ('jpg', 'jpeg', 'png', 'heic', 'heif', 'tif', 'tiff', 'webp', 'gif', 'bmp',
                      'mov', 'mp4', 'm4v', 'avi', 'mkv', '3gp')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            (root / '.gitignore').write_text((repository.ROOT / '.gitignore').read_text())
            names = ['private.' + extension for extension in extensions]
            for name in names:
                (root / name).write_bytes(b'personal media')
                self.assertIsNotNone(repository.problem(Path(name.upper()), b'personal media'))
            ignored = subprocess.check_output(['git', 'check-ignore', *names], cwd=root, text=True).splitlines()
            self.assertEqual(set(ignored), set(names))
            subprocess.run(['git', 'add', '-f', *names], cwd=root, check=True)
            _, failures = repository.check(root, tracked_only=True)
            self.assertEqual(len(failures), len(names))

    def test_known_private_artifacts_are_rejected_without_reading_their_content(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            (root / 'model.safetensors').write_bytes(b'model')
            with patch.object(Path, 'read_bytes', side_effect=AssertionError('should not read model')):
                _, failures = repository.check(root)
            self.assertEqual(len(failures), 1)

    def test_staged_credential_cannot_be_hidden_by_clean_or_deleted_working_copy(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            path = root / 'config.txt'
            secret = b'ghp_' + b'x' * 36
            path.write_bytes(secret)
            subprocess.run(['git', 'add', 'config.txt'], cwd=root, check=True)
            path.write_text('clean working copy')
            for deleted in (False, True):
                if deleted:
                    path.unlink()
                count, failures = repository.check(root, tracked_only=True)
                self.assertEqual(count, 1)
                self.assertEqual(len(failures), 1)
                self.assertIn('index:', failures[0])
                self.assertNotIn(secret.decode(), failures[0])

    def test_clean_index_does_not_hide_unstaged_credential(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            path = root / 'config.txt'
            path.write_text('clean')
            subprocess.run(['git', 'add', 'config.txt'], cwd=root, check=True)
            path.write_bytes(b'ghp_' + b'x' * 36)
            _, failures = repository.check(root, tracked_only=True)
            self.assertEqual(len(failures), 1)
            self.assertIn('working tree:', failures[0])

    def test_index_workspace_marker_survives_unstaged_deletion(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            (root / 'study').mkdir()
            marker = root / 'study/atlas.json'
            marker.write_text('{}')
            report = root / 'study/custom-report.txt'
            report.write_text('fictional private output')
            subprocess.run(['git', 'add', 'study'], cwd=root, check=True)
            marker.unlink()
            report.unlink()
            _, failures = repository.check(root, tracked_only=True)
            self.assertTrue(any('custom-report.txt: file inside an analysis workspace' in row for row in failures))


if __name__ == '__main__':
    unittest.main()
