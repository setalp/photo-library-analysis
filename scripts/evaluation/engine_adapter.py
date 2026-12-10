#!/usr/bin/env python3
"""Pinned annotation-blind extraction, saved-reasoning and full-pipeline adapter."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import zipfile


def sha(path):
    h = hashlib.sha256()
    with Path(path).open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def fingerprint(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(',', ':'),
                                     ensure_ascii=False, allow_nan=False).encode()).hexdigest()


def pinned(path, expected):
    value = Path(path).resolve(strict=True)
    if sha(value) != expected:
        raise ValueError('Pinned local file changed: ' + str(value))
    return value


def model_pin(root):
    """The engine's all-nonhidden-file content manifest; no mtime cache."""
    root = Path(root)
    if not (root / 'config.json').is_file():
        raise ValueError('Local model config.json is missing')
    paths = []
    def visit(directory):
        for path in directory.iterdir():
            if path.name.startswith('.'):
                continue
            if path.is_dir():
                if path.is_symlink():
                    raise ValueError('Model directory symlinks are unsupported')
                visit(path)
            elif path.is_file() and path.suffix in ('.json', '.safetensors', '.model', '.txt'):
                paths.append(path.relative_to(root).as_posix())
    visit(root)
    return fingerprint({'scope': 'all non-hidden JSON, safetensors, model and text files; streamed content digests',
                        'files': [{'path': p, 'bytes': (root / p).stat().st_size, 'sha256': sha(root / p)}
                                  for p in sorted(paths)]})


def stop(process):
    if process.poll() is None:
        try:
            os.killpg(process.pid, signal.SIGTERM)
            process.wait(timeout=5)
        except ProcessLookupError:
            pass
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait()


def execute(command, timeout):
    # Engine owns a separate process group. Retire it on harness cancellation
    # too, so a model child cannot outlive its charged benchmark attempt.
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
        process = subprocess.Popen(command, stdout=output, stderr=errors, start_new_session=True)
        def cancelled(signum, _frame):
            stop(process)
            raise SystemExit(128 + signum)
        previous = {s: signal.signal(s, cancelled) for s in (signal.SIGTERM, signal.SIGINT)}
        try:
            process.wait(timeout=timeout)
            if output.tell() > 64 * 1024 * 1024:
                raise ValueError('Engine result exceeds 64 MiB')
            output.seek(0)
            errors.seek(max(0, errors.tell() - 2000))
            if process.returncode:
                raise ValueError('Engine failed: ' + errors.read().decode(errors='replace'))
            # run-pilot may emit progress JSON lines before terminal status.
            lines = output.read().decode().strip().splitlines()
            return json.loads(lines[-1]) if lines else {}
        finally:
            stop(process)
            for signum, handler in previous.items():
                signal.signal(signum, handler)


def selected_archive(request, destination, max_bytes):
    root = Path(request['local_root']).resolve(strict=True)
    sources = {s['sha256']: s for s in request['sources']}
    chosen = request['selected_inputs']
    if not chosen or len(chosen) != len(set(chosen)) or not set(chosen) <= sources.keys():
        raise ValueError('Fixed extraction needs unique selected source hashes')
    total = 0
    with zipfile.ZipFile(destination, 'w', compression=zipfile.ZIP_STORED) as archive:
        for digest in sorted(chosen):
            source = (root / sources[digest]['path']).resolve(strict=True)
            if not source.is_relative_to(root):
                raise ValueError('Source escapes benchmark root')
            pinned(source, digest)
            total += source.stat().st_size
            if total > max_bytes:
                raise ValueError('Fixed extraction archive exceeds declared byte allowance')
            info = zipfile.ZipInfo(digest + source.suffix.lower(), (1980, 1, 1, 0, 0, 0))
            info.external_attr = 0o600 << 16
            with source.open('rb') as incoming, archive.open(info, 'w') as outgoing:
                for block in iter(lambda: incoming.read(1024 * 1024), b''):
                    outgoing.write(block)
    return destination


def run(config, config_sha256, request):
    if config.get('schema_version') != 'atlas-engine-adapter-config-1':
        raise ValueError('Unsupported adapter configuration')
    if config.get('reference', 'current_rules') != 'current_rules':
        raise ValueError('Historical legacy baseline requires its immutable original publication, contemporaneous occurrence export and typed claim/period adapter; this engine does not re-derive historical answers through current rules')
    engine = pinned(config['engine'], config['engine_sha256'])
    library = config['libraries'][request['library_id']]
    track = request['experiment']['track']
    if track not in ('fixed_evidence_reasoning', 'fixed_input_extraction', 'full_pipeline'):
        raise ValueError('Unsupported experiment track')
    started = time.monotonic()
    pipeline = None
    reasoning_executed = False
    resumed = False
    with tempfile.TemporaryDirectory(prefix='atlas-evaluation-') as temporary:
        request_path = Path(temporary) / 'request.json'
        request_path.write_text(json.dumps(request, ensure_ascii=False))
        if track == 'fixed_evidence_reasoning' and not config.get('run_reasoning', False):
            evidence = pinned(library['evidence'], library['evidence_sha256'])
            work = Path(library['work'])
            extra = ['--fixed-evidence', str(evidence), '--fixed-evidence-sha256', library['evidence_sha256']]
            timeout = config.get('projection_timeout_seconds', 120)
        else:
            provider = config['pipeline']
            native = pinned(provider['native_worker'], provider['native_worker_sha256']) if track != 'fixed_evidence_reasoning' else None
            inference = pinned(provider['inference_worker'], provider['inference_worker_sha256'])
            if provider['inference_worker_sha256'] != request['experiment']['worker_sha256']:
                raise ValueError('Experiment inference worker differs from pipeline pin')
            model = Path(provider['model']).resolve(strict=True)
            # Every fresh run freezes the prepared shared map/animal assets.
            assets = Path(provider['analysis_assets']).resolve(strict=True) if track != 'fixed_evidence_reasoning' else None
            if provider['model_sha256'] != request['experiment']['model_sha256'] or model_pin(model) != provider['model_sha256']:
                raise ValueError('Experiment model differs from pipeline pin')
            timeout = provider['total_timeout_seconds']
            visual_seconds = provider['visual_max_seconds']
            if not 0 < timeout <= 43200 or not 0 < visual_seconds <= timeout:
                raise ValueError('Declare bounded positive total and visual allowances')
            limits = request['experiment'].get('budget_limits')
            actual_limits = {'total_timeout_seconds': timeout, 'visual_max_seconds': visual_seconds,
                             'fixed_input_max_bytes': provider.get('fixed_input_max_bytes', 1024 ** 3)}
            if not limits or any(actual_limits.get(k) != v for k, v in limits.items()) or not {'total_timeout_seconds', 'visual_max_seconds'} <= limits.keys():
                raise ValueError('Pipeline allowances differ from the frozen experiment budget_limits')
            root = Path(library['workspace_root']).resolve()
            root.mkdir(parents=True, exist_ok=True)
            frozen = {'request': request, 'configuration_sha256': config_sha256}
            workspace = root / fingerprint(frozen)
            work = workspace / 'work'
            workspace.mkdir(exist_ok=True)
            manifest = workspace / 'request.json'
            resumed = manifest.exists()
            if resumed and json.loads(manifest.read_text()) != frozen:
                raise ValueError('Isolated workspace request changed')
            manifest.write_text(json.dumps(frozen, sort_keys=True, indent=2))
            if track == 'fixed_evidence_reasoning':
                evidence = pinned(library['evidence'], library['evidence_sha256'])
                command = [str(engine), '--work', str(work), 'run-evaluation-reasoning', str(request_path),
                           '--fixed-evidence', str(evidence), '--fixed-evidence-sha256', library['evidence_sha256'],
                           '--inference-worker', str(inference), '--model', str(model),
                           '--ablation', request['experiment']['ablation'].replace('_', '-')]
            elif track == 'fixed_input_extraction':
                archive = workspace / 'selected.zip'
                if not archive.exists():
                    pending = workspace / 'selected.zip.pending'
                    selected_archive(request, pending, provider.get('fixed_input_max_bytes', 1024 ** 3))
                    os.replace(pending, archive)
                    archive.with_suffix('.sha256').write_text(sha(archive))
                pinned(archive, archive.with_suffix('.sha256').read_text())
                archives, percent, phase = [archive], 100, ['--stop-after', 'documents']
            else:
                archives = [pinned(a['path'], a['sha256']) for a in library['archives']]
                if not archives:
                    raise ValueError('Full pipeline requires explicitly configured local archives')
                percent = provider['sample_percent']
                if not 0 < percent <= 100:
                    raise ValueError('Sample percent must be in (0,100]')
                phase = []
            if track != 'fixed_evidence_reasoning':
                command = [str(engine), '--work', str(work), 'run-pilot', '--native-worker', str(native),
                           '--inference-worker', str(inference), '--model', str(model), '--percent', str(percent),
                           '--max-seconds', str(visual_seconds), '--analysis-assets', str(assets),
                           *phase, *map(str, archives)]
            remaining = timeout - (time.monotonic() - started)
            if remaining <= 0:
                raise ValueError('Preparation exhausted declared total allowance')
            if track == 'fixed_evidence_reasoning':
                value = execute(command, remaining)
                reasoning_executed = True
            else:
                execute([str(engine), '--work', str(work), 'prepare-evaluation-run', str(request_path),
                         '--ablation', request['experiment']['ablation'].replace('_', '-')], remaining)
                remaining = timeout - (time.monotonic() - started)
                if remaining <= 0:
                    raise ValueError('Component preparation exhausted total allowance')
                pipeline = execute(command, remaining)
            extra = []
            timeout -= time.monotonic() - started
            if timeout <= 0:
                raise ValueError('Pipeline exhausted total allowance before projection')
        if not reasoning_executed:
            command = [str(engine), '--work', str(work), 'evaluate-dossier', str(request_path), *extra,
                       '--ablation', request['experiment']['ablation'].replace('_', '-')]
            value = execute(command, timeout)
    if value.get('library_id') != request['library_id']:
        raise ValueError('Engine returned a different library')
    if pipeline is not None or reasoning_executed:
        if pipeline is not None:
            value['pipeline_execution'] = pipeline
        value['metrics']['elapsed_seconds'] = time.monotonic() - started
        value['adapter'].update(workspace=str(work), resumed_workspace=resumed,
                                total_timeout_seconds=config['pipeline']['total_timeout_seconds'])
        if pipeline is not None and pipeline.get('plan', {}).get('state') in ('needs_attention', 'interrupted', 'running'):
            value['outcome'] = 'partial'
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--config', required=True)
    parser.add_argument('--config-sha256', required=True)
    args = parser.parse_args()
    try:
        config_path = pinned(args.config, args.config_sha256)
        result = run(json.loads(config_path.read_text()), args.config_sha256, json.load(sys.stdin))
        print(json.dumps(result, ensure_ascii=False, sort_keys=True, allow_nan=False))
        return 0
    except (ValueError, KeyError, OSError, subprocess.TimeoutExpired) as error:
        print('engine adapter: ' + str(error), file=sys.stderr)
        return 1


if __name__ == '__main__':
    raise SystemExit(main())
