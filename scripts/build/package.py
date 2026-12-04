#!/usr/bin/env python3
"""Create a local verified DMG or ZIP; never upload or publish a release."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from artifacts import sha
from verify_app import app_files, verify

ROOT = Path(__file__).resolve().parents[2]


def package(app, output, archive_format):
    app = app.resolve()
    summary = verify(app)
    output.mkdir(parents=True, exist_ok=True)
    stem = f"Library-Atlas-{summary['app_version']}-macOS-arm64"
    destination = output / (stem + '.' + archive_format)
    manifest_path = output / (stem + '.manifest.json')
    checksum_path = output / (stem + '.sha256')
    for path in (destination, manifest_path, checksum_path):
        if path.exists():
            raise ValueError('Refusing to overwrite an existing package: ' + str(path))
    with tempfile.TemporaryDirectory(prefix='package-', dir=output) as temporary:
        stage = Path(temporary)
        contents = stage / 'contents'
        contents.mkdir()
        copied = contents / 'Library Atlas.app'
        subprocess.run(['ditto', str(app), str(copied)], check=True)
        verify(copied)
        manifest = dict(version='atlas-app-distribution-1', **summary, files=app_files(copied))
        staged_manifest = stage / manifest_path.name
        staged_manifest.write_text(json.dumps(manifest, indent=2) + '\n')
        verify(copied, staged_manifest)
        archive = stage / destination.name
        if archive_format == 'dmg':
            (contents / 'Applications').symlink_to('/Applications')
            subprocess.run(['hdiutil', 'create', '-quiet', '-volname', 'Library Atlas',
                            '-srcfolder', str(contents), '-format', 'UDZO', str(archive)], check=True)
            subprocess.run(['hdiutil', 'verify', str(archive)], check=True)
            mounted = stage / 'mounted'
            mounted.mkdir()
            subprocess.run(['hdiutil', 'attach', '-readonly', '-nobrowse', '-quiet',
                            '-mountpoint', str(mounted), str(archive)], check=True)
            try:
                verify(mounted / copied.name, staged_manifest)
            finally:
                subprocess.run(['hdiutil', 'detach', '-quiet', str(mounted)], check=True)
        else:
            subprocess.run(['ditto', '-c', '-k', '--sequesterRsrc', '--keepParent',
                            str(copied), str(archive)], check=True)
            extracted = stage / 'extracted'
            subprocess.run(['ditto', '-x', '-k', str(archive), str(extracted)], check=True)
            verify(extracted / copied.name, staged_manifest)
        manifest['archive'] = {'name': destination.name, 'sha256': sha(archive), 'bytes': archive.stat().st_size}
        staged_manifest.write_text(json.dumps(manifest, indent=2) + '\n')
        checksum = stage / checksum_path.name
        checksum.write_text(f"{manifest['archive']['sha256']}  {destination.name}\n")
        archive.replace(destination)
        staged_manifest.replace(manifest_path)
        checksum.replace(checksum_path)
    print(destination)
    print(checksum_path)
    print(manifest_path)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', type=Path, default=ROOT / '.local/Library Atlas.app')
    parser.add_argument('--output', type=Path, default=ROOT / '.local/dist')
    parser.add_argument('--format', choices=('dmg', 'zip'), default='dmg')
    args = parser.parse_args()
    try:
        package(args.app, args.output, args.format)
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        raise SystemExit('Packaging failed: ' + str(error)) from error
