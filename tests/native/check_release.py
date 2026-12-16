#!/usr/bin/env python3
"""Exercise a copied release app with fictional photos and the pinned local model.

This developer acceptance check runs real native/Metal inference. It does not
replace first-launch and download testing on a clean 16 GB M1 Mac.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import platform
import sqlite3
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
# Whether the packaged face detector finds a face in the drawn fixture
# (tests/native/make_fixture.py). Its figures have no facial features, so it
# finds none, and the run continues without an owner. Set this to True if the
# fixture gains a detectable face: the check then requires people to mark, so a
# detector that stops finding faces cannot pass as a faceless library.
FIXTURE_HAS_FACES = False


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def file_sha256(path):
    digest = hashlib.sha256()
    with path.open('rb') as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b''):
            digest.update(chunk)
    return digest.hexdigest()


def verify_model(model, manifest):
    for name, expected in manifest['files'].items():
        path = model / name
        require(path.is_file(), f'Missing pinned model file: {name}')
        require(path.stat().st_size == expected['bytes'], f'Pinned model size mismatch: {name}')
        require(file_sha256(path) == expected['sha256'], f'Pinned model checksum mismatch: {name}')


def peak_mlx_bytes(db):
    peaks = []

    def record(response):
        value = response.get('peak_mlx_bytes') if isinstance(response, dict) else None
        if type(value) in (int, float) and math.isfinite(value) and value > 0:
            peaks.append(value)

    # Include earlier failed attempts; a later retry may use less memory.
    for (raw,) in db.execute('SELECT raw FROM inference_attempts'):
        record(json.loads(raw))
    # Image batches store shared metrics in the ledger, outside their per-image raw responses.
    for (detail,) in db.execute("SELECT detail FROM runtime_ledger WHERE phase='visual-observation'"):
        try:
            batch = json.loads(detail)
        except (TypeError, ValueError):
            continue  # Interrupted requests can retain only their plain batch ID.
        if isinstance(batch, dict):
            record(batch.get('metrics'))
    for (body,) in db.execute("SELECT body FROM derived_plans WHERE kind='dossier-job-v1'"):
        for attempt in json.loads(body).get('attempts', []):
            raw = attempt.get('raw_response')
            record(raw)
            if isinstance(raw, dict):
                record(raw.get('metrics'))
    preflight = db.execute("SELECT value FROM state WHERE key='fresh_preflight'").fetchone()
    require(preflight is not None, 'No saved runtime preflight was produced.')
    image_check = json.loads(preflight[0]).get('image_runtime_check', {})
    require(image_check.get('state') == 'passed', 'The packaged image runtime preflight did not pass.')
    record(image_check)
    require(bool(peaks), 'No valid MLX peak-memory measurements were saved.')
    return max(peaks)


def feedback_work_snapshot(db):
    """Small saved-work counters: synthetic startup inference has no source jobs."""
    return {
        'source_inference_attempts': db.execute('SELECT count(*) FROM inference_attempts').fetchone()[0],
        'source_inference_jobs': db.execute('SELECT count(*) FROM visual_jobs').fetchone()[0],
        'dossier_plans': db.execute(
            "SELECT count(*) FROM derived_plans WHERE kind LIKE 'dossier-%'").fetchone()[0],
        'analysis_state': db.execute(
            "SELECT key,value FROM state WHERE key IN "
            "('visual_sample','image_preview_selection','dossier_latest','connected_latest') ORDER BY key").fetchall(),
        'native_observations': db.execute(
            'SELECT count(*),coalesce(sum(attempts),0) FROM observations').fetchone(),
        'runtime_rows': db.execute('SELECT count(*) FROM runtime_ledger').fetchone()[0],
        'regional_preparation': regional_work_snapshot(db),
    }


def regional_work_snapshot(db):
    return db.execute(
        "SELECT key,value FROM state WHERE key IN "
        "('analysis_assets_regional_base_v1','regional_asset_preparation_v1',"
        "'regional_asset_preparation_v1_planning','dossier_map_selection_v1',"
        "'dossier_map_packs') ORDER BY key").fetchall()


def check_regional_checkpoint(review, inventory, saved):
    require(all(asset.get('gps') is None for asset in inventory['assets']),
            'Regional launch acceptance requires the authored zero-GPS fixture.')
    outcome = review['plan']['outcomes'].get('regional_assets', {})
    require(outcome.get('state') == 'complete' and outcome.get('ready') is True,
            'The zero-GPS regional preparation checkpoint did not complete.')
    require(outcome.get('regions') == 0 and outcome.get('located_sources') == 0
            and outcome.get('charged_transfer_bytes') == 0,
            'The zero-GPS fixture scheduled regional downloads.')
    state = dict(saved)
    require('analysis_assets_regional_base_v1' in state
            and 'regional_asset_preparation_v1' in state
            and 'dossier_map_selection_v1' in state,
            'Regional preparation did not retain its frozen receipts.')
    plan = json.loads(state['regional_asset_preparation_v1'])
    require(plan['tasks'] == [] and plan['charged_network_bytes'] == 0
            and plan['selection'] == plan['base'],
            'Zero-GPS preparation changed its base or reserved regional work.')


def check_feedback_checkpoint(review, animal_review, work):
    plan = review['plan']
    require(plan['version'] == 'atlas-feedback-dossier-4', 'Combined feedback policy was not selected.')
    require(plan['state'] == 'awaiting_face_review' and plan['stage'] == 'face_review',
            'The combined people/pets checkpoint is missing.')
    require(review['identity_review_ready'], 'People feedback did not become ready.')
    completed = ['import', 'regional_assets',
                 'candidates', 'scout_bootstrap', 'expand_probes', 'scout_final']
    require(plan['completed'] == completed,
            'Full analysis advanced before combined feedback.')
    require(plan['outcomes']['initial_animal_grouping']['ready'] is True
            and animal_review['ready'] is True, 'Animal feedback did not become ready.')
    require(plan['outcomes'].get('face_review', {}).get('confirmed_ms') is None,
            'The checkpoint invented user confirmation.')
    require(work['source_inference_attempts'] == 0 and work['source_inference_jobs'] == 0,
            'Source-image or text inference ran before Continue.')
    require(work['dossier_plans'] == 0 and not work['analysis_state'],
            'A main sample, image preview or publication was created before Continue.')


def check_feedback_reopened(before, after, work_before, work_after, animals_before, animals_after):
    require(after['plan'] == before['plan'],
            'Reopening advanced or changed the unconfirmed feedback checkpoint.')
    require(work_after == work_before,
            'Reopening the feedback checkpoint repeated preparation or started analysis.')
    require(animals_after == animals_before,
            'Reopening changed the prepared animal feedback revision.')


def argument_parser():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', type=Path, required=True)
    parser.add_argument('--model', type=Path, required=True)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--analysis-assets', type=Path, required=True,
                        help='Verify and freeze the prepared shared assets on the fresh run only')
    parser.add_argument('--timeout', type=int, default=1800,
                        help='Maximum seconds for each pipeline invocation')
    return parser


def main():
    args = argument_parser().parse_args()
    require(platform.system() == 'Darwin' and platform.machine() == 'arm64',
            'Run this check on an Apple Silicon Mac with Metal available.')
    require(args.timeout > 0, 'The timeout must be positive.')
    app, model = args.app.resolve(), args.model.resolve()
    started = time.monotonic()
    with tempfile.TemporaryDirectory(prefix='atlas-release-check-') as temporary:
        root = Path(temporary)
        installed = root / 'Applications/Library Atlas.app'
        installed.parent.mkdir()
        # Use APFS clones when available to retain working space for inference.
        subprocess.run(['/bin/cp', '-cR', str(app), str(installed)], check=True)
        subprocess.run([sys.executable, str(ROOT / 'scripts/build/verify_app.py'), str(installed)],
                       check=True, stdout=sys.stderr)
        resources = installed / 'Contents/Resources/Engine'
        require(not (resources / 'development-model-path.txt').exists(),
                'The app still contains a developer-specific model path.')
        manifest = json.loads((resources / 'development-model.json').read_text())
        print('Verifying the pinned local model files…', file=sys.stderr, flush=True)
        verify_model(model, manifest)
        from check_batching import check as check_batching
        print('Checking single/batch token parity and cache mechanics…', file=sys.stderr, flush=True)
        batching = check_batching(resources / 'AtlasInference', model, args.timeout)
        fixture = root / 'fixture'
        subprocess.run([sys.executable, str(ROOT / 'tests/native/make_fixture.py'), str(fixture)],
                       check=True, stdout=sys.stderr)
        workspace = root / 'run'

        def call(*command):
            result = subprocess.run(
                [str(resources / 'library-atlas'), '--work', str(workspace), *map(str, command)],
                cwd=root, capture_output=True, text=True, timeout=args.timeout)
            if result.returncode:
                raise RuntimeError(f'{command[0]} failed: {result.stderr[-8000:]}')
            return json.loads(result.stdout)

        options = ['run-pilot', '--native-worker', resources / 'AtlasNative',
                   '--inference-worker', resources / 'AtlasInference', '--model', model,
                   '--percent', '100']
        asset_root = args.analysis_assets.resolve()
        asset_status = call('analysis-assets-status', '--root', asset_root)
        require(asset_status['ready'], 'Shared analysis setup is incomplete.')
        fresh_assets = ['--analysis-assets', asset_root]
        print('Checking native preparation and the frozen sample checkpoint…', file=sys.stderr, flush=True)
        review = call(*options, *fresh_assets,
                      fixture / 'takeout-001.zip', fixture / 'takeout-002.zip')
        with sqlite3.connect(workspace / 'atlas.sqlite3') as db:
            asset_selection = db.execute(
                "SELECT value FROM state WHERE key='analysis_assets_selection_v1'").fetchone()
            regional_selection = regional_work_snapshot(db)
        check_regional_checkpoint(review, call('inventory'), regional_selection)
        require(asset_selection is not None, 'Fresh run did not freeze its asset selection.')
        selection = json.loads(asset_selection[0])
        require(selection['ready'] and selection['animal'] and selection['map_manifests'],
                'Fresh run omitted a required prepared provider.')
        with sqlite3.connect(workspace / 'atlas.sqlite3') as db:
            feedback_before = feedback_work_snapshot(db)
        animal_review = call('animal-review')
        check_feedback_checkpoint(review, animal_review, feedback_before)
        # Ordinary reopening has no approval flag. It must retain the saved
        # checkpoint and must not spend another native allowance.
        reopened_checkpoint = call(*options)
        with sqlite3.connect(workspace / 'atlas.sqlite3') as db:
            feedback_after = feedback_work_snapshot(db)
        check_feedback_reopened(review, reopened_checkpoint, feedback_before, feedback_after,
                                animal_review, call('animal-review'))
        feedback_checkpoint = {
            'policy': review['plan']['version'],
            'completed': review['plan']['completed'],
            'animal_review_ready': animal_review['ready'],
            'animal_groups': len(animal_review['groups']),
            'reopen_preserved_checkpoint': True,
            **feedback_before,
        }
        require(call('inventory')['coverage']['unique_stills'] == 3,
                'The fictional archive did not import all three unique photos.')
        evidence = call('evidence')
        require(any('CourtBook' in row['text'] for body in evidence.values() for row in body['ocr']),
                'The packaged OCR worker did not read the fictional booking.')
        print('Checking image inference and a saved stop/resume boundary…', file=sys.stderr, flush=True)
        # Continue needs exactly one person marked "This is me", unless a
        # completed face scan found no face at all; the report then has no
        # owner. Which case applies is fixed by the fixture, not by the scan.
        people = call('people')
        require(bool(people) == FIXTURE_HAS_FACES,
                'The face scan found people in a fixture without faces.' if people else
                'The face scan found no one in a fixture with faces.')
        if people:
            owner_id = people[0]['id']
            call('feedback', 'owner', '--json', json.dumps({'person': owner_id}))
        else:
            owner_id = None
            require(call('pilot-status').get('no_faces_found') is True,
                    'No person to mark "This is me", yet the face scan did not find zero faces.')
        stopped = call(*options, '--finish-identity-review', '--stop-after', 'observe')
        require('observe' in stopped['plan']['completed'], 'Image observation did not complete.')
        require(stopped['plan']['state'] == 'interrupted' and stopped['plan']['stage'] == 'main_documents',
                'The pipeline did not save the requested checkpoint immediately after observation.')
        require(stopped['plan']['outcomes']['observe']['successful'] == 3,
                'The pipeline did not successfully observe all three fictional photos.')
        print('Completing document analysis and publication…', file=sys.stderr, flush=True)
        finished = call(*options)
        require(finished['plan']['stage'] == 'finished', 'The controller did not reach its terminal checkpoint.')
        require(finished['plan']['state'] in ('complete', 'complete_with_errors', 'budget_exhausted'),
                f"The release rehearsal is unfinished: {finished['plan']['state']}")
        report = call('published-dossier')
        publication_id = report['manifest']['publication_id']
        require(bool(publication_id) and bool(report['reader']), 'No published report was produced.')
        # The person marked "This is me" before Continue must become the dossier
        # owner. No other person may be chosen in their place.
        dossier = report['dossier']
        owner = dossier['scope']['owner']
        if owner_id is None:
            require(owner is None and 'has no owner' in report['reader'],
                    'A run whose scan found no face must publish a report with no owner.')
        else:
            require(dossier['scope']['status'] == 'ready'
                    and owner is not None and owner['id'] == owner_id,
                    'The dossier owner is not the person marked "This is me".')
        with sqlite3.connect(workspace / 'atlas.sqlite3') as db:
            attempts_before = db.execute('SELECT count(*) FROM inference_attempts').fetchone()[0]
            dossier_before = db.execute("SELECT body FROM derived_plans WHERE kind='dossier-ledger-v1'").fetchall()
        repeated = call(*options)
        require(repeated['plan']['state'] == finished['plan']['state'], 'Completed run changed terminal state.')
        reopened = call('published-dossier')
        reopened_id = reopened['manifest']['publication_id']
        require(reopened_id == publication_id,
                'Reopening the completed run changed its publication.')
        with sqlite3.connect(workspace / 'atlas.sqlite3') as db:
            require(db.execute("SELECT value FROM state WHERE key='analysis_assets_selection_v1'").fetchone()
                    == asset_selection, 'Resume changed the frozen analysis asset selection.')
            require(regional_work_snapshot(db) == regional_selection,
                    'Completion or reopening changed the frozen regional preparation receipts.')
            require(db.execute('SELECT count(*) FROM inference_attempts').fetchone()[0] == attempts_before,
                    'Reopening repeated successful inference work.')
            require(db.execute("SELECT body FROM derived_plans WHERE kind='dossier-ledger-v1'").fetchall() == dossier_before,
                    'Reopening changed the cumulative dossier allowance.')
            peak = peak_mlx_bytes(db)
            # The temporary run is removed on exit. Keep its fictional-source
            # contracts, attempts and validation failures independently auditable.
            dossier_jobs = [json.loads(body) for (body,) in db.execute(
                "SELECT body FROM derived_plans WHERE kind='dossier-job-v1' ORDER BY id")]
        result = {
            'passed': finished['plan']['state'] == 'complete',
            'engineering_checks_passed': True,
            'quality_gate': 'not_established_by_fictional_fixtures',
            'analysis_complete_without_gaps': finished['plan']['state'] == 'complete',
            'pipeline_policy': finished['plan']['version'],
            'scope': 'Fictional three-photo pipeline using the copied packaged workers; not a memory soak or clean-install certification.',
            'macos': platform.mac_ver()[0],
            'chip': subprocess.check_output(['sysctl', '-n', 'machdep.cpu.brand_string'], text=True).strip(),
            'physical_memory_bytes': int(subprocess.check_output(['sysctl', '-n', 'hw.memsize'], text=True)),
            'model_revision': manifest['revision'],
            'worker_sha256': {name: file_sha256(resources / name)
                              for name in ('library-atlas', 'AtlasNative', 'AtlasInference')},
            'elapsed_seconds': round(time.monotonic() - started, 1),
            'peak_mlx_bytes': peak,
            'unique_photos': 3,
            'batching': batching,
            'controller_state': finished['plan']['state'],
            'dossier_scope': report['dossier']['scope'],
            'owner_from_review': True,
            'shared_analysis_assets': asset_status,
            'feedback_checkpoint': feedback_checkpoint,
            'regional_preparation_checkpoint': {
                'zero_gps_fixture': True, 'charged_transfer_bytes': 0,
                'reopen_preserved_receipts': True},
            'stage_outcomes': finished['plan']['outcomes'],
            'dossier_jobs': dossier_jobs,
            'publication_id': publication_id,
        }
    output = json.dumps(result, indent=2) + '\n'
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(output)
    print(output, end='')
    return 0 if result['passed'] else 2


if __name__ == '__main__':
    try:
        raise SystemExit(main())
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
