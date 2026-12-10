#!/usr/bin/env python3
"""Exercise the packaged native animal checkpoint on one supplied engineering image.

Pass a local, authorized animal image; it is never added to Git. This checks
plumbing and durable identity edits, not matching or household accuracy.
"""
import argparse
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import time
import zipfile

from check_release import feedback_work_snapshot, check_feedback_checkpoint, check_feedback_reopened, require


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', type=Path, required=True)
    parser.add_argument('--model', type=Path, required=True)
    parser.add_argument('--analysis-assets', type=Path, required=True)
    parser.add_argument('--image', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    resources = args.app.resolve() / 'Contents/Resources/Engine'
    image = args.image.resolve()
    started = time.monotonic()
    with tempfile.TemporaryDirectory(prefix='atlas-animal-feedback-') as folder:
        folder = Path(folder)
        archive, work = folder / 'engineering.zip', folder / 'run'
        name = 'engineering' + image.suffix.lower()
        with zipfile.ZipFile(archive, 'w') as out:
            out.write(image, 'Takeout/Google Photos/Engineering/' + name)
            out.writestr('Takeout/Google Photos/Engineering/' + name + '.json', json.dumps({
                'title': name, 'photoTakenTime': {'timestamp': '1735689600'},
                'creationTime': {'timestamp': '1735689600'}, 'description': 'Animal plumbing fixture'}))

        def call(*command):
            result = subprocess.run([str(resources / 'library-atlas'), '--work', str(work),
                *map(str, command)], capture_output=True, text=True, timeout=600)
            require(result.returncode == 0, result.stderr[-8000:])
            return json.loads(result.stdout)

        options = ['run-pilot', '--native-worker', resources / 'AtlasNative',
            '--inference-worker', resources / 'AtlasInference', '--model', args.model.resolve(),
            '--percent', '100']
        checkpoint = call(*options, '--analysis-assets', args.analysis_assets.resolve(), archive)
        require(checkpoint['plan']['version'] == 'atlas-feedback-dossier-4', 'Unexpected saved workflow policy.')
        review = call('animal-review')
        with sqlite3.connect(work / 'atlas.sqlite3') as db:
            before = feedback_work_snapshot(db)
            diagnostics = {'passed': False, 'stage': 'checkpoint inspection',
                'animal_review': {k: v for k, v in review.items() if k != 'groups'},
                'groups': len(review['groups']), 'work': before,
                'observations': db.execute('SELECT stage,status,attempts,error FROM observations').fetchall()}
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(diagnostics, indent=2) + '\n')
        check_feedback_checkpoint(checkpoint, review, before)
        require(review['embedded'] > 0 and review['groups'], 'No actual native animal embedding reached feedback.')
        require(any(group['thumbnails'] for group in review['groups']), 'Feedback has no animal thumbnails.')
        first = review['groups'][0]
        call('animal-feedback', '--json', json.dumps({'action': 'edit', 'keep': first['id'],
            'merging': [], 'label': 'Engineering pet label', 'expected_revision': review['revision']}))
        named = call('animal-review')
        require(any(group['label'] == 'Engineering pet label' for group in named['groups']), 'Animal name was lost.')
        reopened = call(*options)
        with sqlite3.connect(work / 'atlas.sqlite3') as db:
            after = feedback_work_snapshot(db)
            elapsed = db.execute("SELECT coalesce(sum(elapsed_ms),0) FROM runtime_ledger WHERE phase='visual-native-source'").fetchone()[0]
        check_feedback_reopened(checkpoint, reopened, before, after, named, call('animal-review'))
        call('animal-feedback', '--json', json.dumps({'action': 'undo', 'expected_revision': named['revision']}))
        undone = call('animal-review')
        require(all(group['label'] != 'Engineering pet label' for group in undone['groups']), 'Animal undo failed.')
        result = {'passed': True, 'scope': 'one authorized animal engineering image; no identity accuracy estimate',
            'image_sha256': hashlib.sha256(image.read_bytes()).hexdigest(),
            'engine_sha256': hashlib.sha256((resources / 'library-atlas').read_bytes()).hexdigest(),
            'policy': checkpoint['plan']['version'], 'embedded': review['embedded'], 'total': review['total'],
            'groups': len(review['groups']), 'thumbnail_groups': sum(bool(g['thumbnails']) for g in review['groups']),
            'native_embedding_elapsed_ms': elapsed, 'elapsed_seconds': round(time.monotonic()-started, 2),
            'name_undo_and_reopen_preserved': True, 'full_source_inference_before_continue': before['source_inference_attempts']}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print(json.dumps(result))


if __name__ == '__main__':
    main()
