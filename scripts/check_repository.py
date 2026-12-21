#!/usr/bin/env python3
"""Reject private runtime artifacts and obvious credentials from the publishable tree."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
APPROVED_DATA = {'data/places.zip'}
PRIVATE_SUFFIXES = {'.sqlite', '.sqlite3', '.db', '.zip', '.dmg', '.heic', '.heif', '.jpg',
                    '.jpeg', '.png', '.tif', '.tiff', '.webp', '.gif', '.bmp',
                    '.mov', '.mp4', '.m4v', '.avi', '.mkv', '.3gp',
                    '.safetensors', '.onnx', '.pem', '.key', '.log'}
PRIVATE_NAMES = {'atlas.json', 'atlas.lock', 'local-pilot.json', 'inventory.md',
                 'inventory.json', 'profile.md', 'preliminary.json', 'candidates.json',
                 'visual-sample.json', 'dossier.md', 'attachment.md',
                 # A run's cloud files: what was sent, the private values kept on
                 # the Mac, the owner's choices and answers, and the paid job list.
                 # Replies (`*.reply.json`) are matched below.
                 'pack.md', 'send.txt', 'statements.txt', 'legend.json', 'people.json',
                 'buildings.json', 'research.json', 'setup.json', 'choices.json', 'dossier.notes.json',
                 'quiz.json', 'cloudjobs.json'}
PRIVATE_DIRS = {'.local', 'target', '.build', '.swiftpm', 'source-cache', '__pycache__', 'runs', 'exports'}
GENERATED_REPORT = re.compile(r'(?:.*\.reply\.json|connected-(?:profile|sources|complete).*|dossier-.*\.json|(?:dossier|attachment|evidence)-.*\.(?:md|manifest\.json)|(?:dossier|attachment|profile)\.manifest\.json|question-audit\.json|.*-validation(?:-.*)?\.json|.*-readiness-.*\.json|pre-run-review-.*|(?:attribution|document-holdout)-audit\.json)$')
TEMPORARY = re.compile(r'(?:\.(?:tmp|temp|bak|swp|swo|orig|rej)|~)$')
CREDENTIAL = re.compile(rb'(?:AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{30,}|gh[pousr]_[A-Za-z0-9_]{20,}|github_pat_[A-Za-z0-9_]{20,}|sk-[A-Za-z0-9_-]{24,}|-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----)')


def problem(path, content, in_workspace=False):
    name = path.name.lower()
    if in_workspace:
        return 'file inside an analysis workspace'
    if any(part in PRIVATE_DIRS for part in path.parts):
        return 'runtime/build directory'
    if name.startswith('.env') and name != '.env.example':
        return 'environment credentials file'
    if name in PRIVATE_NAMES or GENERATED_REPORT.fullmatch(name):
        return 'generated analysis output'
    if TEMPORARY.search(name):
        return 'temporary or editor backup file'
    if re.search(r'\.(?:sqlite\d*|db)(?:-(?:wal|shm|journal))?$', name):
        return 'database or database sidecar'
    if path.suffix.lower() in PRIVATE_SUFFIXES and path.as_posix() not in APPROVED_DATA:
        return 'unapproved media, model, database, or private file'
    if CREDENTIAL.search(content):
        return 'possible credential (value withheld)'
    return None


def check(root, tracked_only=False):
    index = {}
    for entry in subprocess.check_output(['git', 'ls-files', '--stage', '-z'], cwd=root).split(b'\0'):
        if entry:
            metadata, name = entry.split(b'\t', 1)
            mode, object_id, stage = metadata.split()
            index.setdefault(os.fsdecode(name), []).append((mode, object_id, stage))
    paths = set(index)
    if not tracked_only:
        paths.update(os.fsdecode(name) for name in subprocess.check_output(
            ['git', 'ls-files', '--others', '--exclude-standard', '-z'], cwd=root).split(b'\0') if name)
    failures = []
    count = 0
    with subprocess.Popen(['git', 'cat-file', '--batch'], cwd=root,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as objects:
        def blob(object_id):
            objects.stdin.write(object_id + b'\n')
            objects.stdin.flush()
            header = objects.stdout.readline().split()
            if len(header) != 3 or header[1] != b'blob':
                raise ValueError('Cannot read an indexed Git blob')
            content = objects.stdout.read(int(header[2]))
            if objects.stdout.read(1) != b'\n':
                raise ValueError('Incomplete indexed Git blob')
            return content

        for name in sorted(paths):
            relative = Path(name)
            path = root / relative
            entries = index.get(name, [])
            working_file = path.is_file() or path.is_symlink()
            if not entries and not working_file:
                continue
            count += 1
            inside = any((parent / 'atlas.json').as_posix() in index
                         or (root / parent / 'atlas.json').is_file() for parent in relative.parents)
            # Classify private paths before reading large models or media.
            issue = problem(relative, b'', inside)
            issues = [issue] if issue else []
            if not issue:
                for mode, object_id, stage in entries:
                    if stage != b'0':
                        issues.append('unresolved Git index entry')
                    elif mode != b'160000':  # Gitlinks have no file content in this repository.
                        issue = problem(relative, blob(object_id), inside)
                        if issue:
                            issues.append('index: ' + issue)
                if working_file:
                    content = os.fsencode(os.readlink(path)) if path.is_symlink() else path.read_bytes()
                    issue = problem(relative, content, inside)
                    if issue:
                        issues.append('working tree: ' + issue)
            if issues:
                failures.append(f'{name}: ' + '; '.join(dict.fromkeys(issues)))
    return count, failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tracked-only', action='store_true')
    args = parser.parse_args()
    count, failures = check(ROOT, args.tracked_only)
    if failures:
        print('\n'.join(failures), file=sys.stderr)
        raise SystemExit(1)
    print(f'Repository hygiene passed for {count} publishable files.')


if __name__ == '__main__':
    main()
