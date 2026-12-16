"""Verify locked Swift checkouts, allowing only the pinned Gemma source patch."""
import hashlib
import json
from pathlib import Path
import re
import subprocess

GEMMA_PACKAGE = 'mlx-swift-lm'
GEMMA_SOURCE = 'Libraries/MLXVLM/Models/Gemma4.swift'


def git(directory, *args):
    # Status normally refreshes the index. Verification must also work on a
    # read-only dependency cache and must not change its provenance metadata.
    result = subprocess.run(['git', '--no-optional-locks', '-C', str(directory),
                             '-c', 'core.fsmonitor=false', *args], capture_output=True)
    if result.returncode:
        detail = result.stderr.decode(errors='replace').strip()
        raise ValueError(f'Cannot verify dependency checkout {directory}: {detail}')
    return result.stdout


def verify_checkout(directory, revision, patch=None):
    if not (directory / '.git').exists():
        raise ValueError(f'Missing Git dependency checkout: {directory}; run bootstrap')
    top = Path(git(directory, 'rev-parse', '--show-toplevel').decode().strip())
    if top.resolve() != directory.resolve():
        raise ValueError(f'Dependency is not its own Git checkout: {directory}')
    actual = git(directory, 'rev-parse', '--verify', 'HEAD^{commit}').decode().strip()
    if actual != revision:
        raise ValueError(f'Dependency revision mismatch: {directory.name}: expected {revision}, got {actual}')

    entries = git(directory, 'ls-files', '--stage', '-v', '-z').split(b'\0')
    submodules = []
    for entry in filter(None, entries):
        flag, mode, object_id, staged_path = entry.split(b' ', 3)
        stage, path = staged_path.split(b'\t', 1)
        path = path.decode()
        if flag != b'H' or stage != b'0':
            raise ValueError(f'Unverifiable dependency index flags or conflict: {directory.name}/{path}')
        if mode == b'160000':
            submodules.append((path, object_id.decode()))

    # Compare both index and worktree. Staged changes are never the allowed
    # patch, even when the working copy has subsequently been restored.
    changes = git(directory, 'status', '--porcelain=v1', '-z', '--untracked-files=no',
                  '--ignore-submodules=none').split(b'\0')
    for change in filter(None, changes):
        if patch and change == (' M ' + GEMMA_SOURCE).encode():
            continue
        raise ValueError(f'Modified dependency checkout: {directory.name}: {change.decode(errors="replace")}')

    # Do not honor .gitignore or global excludes: an ignored new Swift/C++ file
    # can still be compiled. Only known generated tool directories are exempt.
    others = git(directory, 'ls-files', '--others', '-z', '--exclude=.build/',
                 '--exclude=.swiftpm/', '--exclude=.DS_Store').split(b'\0')
    if any(others):
        path = next(filter(None, others)).decode(errors='replace')
        raise ValueError(f'Untracked dependency file: {directory.name}/{path}')

    if patch:
        original = git(directory, 'show', 'HEAD:' + GEMMA_SOURCE)
        if hashlib.sha256(original).hexdigest() != patch['original_source_sha256']:
            raise ValueError('Locked Gemma source differs from the pinned patch base')
        source = directory / GEMMA_SOURCE
        if source.is_symlink() or not source.is_file() or source.stat().st_mode & 0o111:
            raise ValueError('Gemma patch must remain a regular, nonexecutable source file')
        if hashlib.sha256(source.read_bytes()).hexdigest() not in patch['allowed_hashes']:
            raise ValueError('Gemma source differs from the pinned patch')
    for path, expected in submodules:
        verify_checkout(directory / path, expected)


def checkout_directories(checkouts):
    """Resolve package identities to actual directory spelling on any filesystem."""
    if not checkouts.is_dir():
        raise ValueError('Missing Swift dependency checkouts; run sh scripts/bootstrap.sh')
    # SwiftPM preserves repository spelling (e.g. EventSource) while lockfile
    # identities are lowercase. Match without relying on a case-insensitive disk.
    directories = {}
    for directory in checkouts.iterdir():
        name = directory.name.casefold()
        if name in directories:
            raise ValueError('Ambiguous Swift dependency checkout: ' + name)
        directories[name] = directory
    return directories


def verify(root, *, checkouts=None, allow_unpatched=False):
    """Return checked revisions; permit original Gemma bytes only before patching."""
    checkouts = checkouts or root / 'worker/.build/checkouts'
    pins = json.loads((root / 'worker/Package.resolved').read_text())['pins']
    patch = json.loads((root / 'patches/gemma4-final-prompt-logits.json').read_text())
    patch['allowed_hashes'] = {patch['patched_source_sha256']}
    if allow_unpatched:
        patch['allowed_hashes'].add(patch['original_source_sha256'])
        # dependencies.py restores and re-patches an earlier patch revision.
        patch['allowed_hashes'].update(patch.get('superseded_patched_source_sha256', []))
    directories = checkout_directories(checkouts)
    verified = {}
    for pin in pins:
        name, revision = pin['identity'], pin['state']['revision']
        if (pin['kind'] != 'remoteSourceControl' or Path(name).name != name
                or not re.fullmatch(r'[0-9a-f]{40}', revision) or name in verified):
            raise ValueError('Invalid or unsupported Swift dependency pin: ' + name)
        directory = directories.get(name.casefold())
        if directory is None:
            raise ValueError(f'Missing Swift dependency checkout: {name}; run bootstrap')
        verify_checkout(directory, revision, patch if name == GEMMA_PACKAGE else None)
        verified[name] = revision
    if GEMMA_PACKAGE not in verified:
        raise ValueError('Missing pinned Gemma dependency')
    return verified
