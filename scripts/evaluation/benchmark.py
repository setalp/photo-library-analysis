#!/usr/bin/env python3
"""Validate, run and score private local predictive-dossier experiments.

Adapters receive source inputs/pins, never truth annotations. No downloads occur.
All generated manifests/results belong in ignored local evaluation storage.
"""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

from contracts import (RESULT, canonical, digest, read, require, validate_benchmark,
                       validate_experiment, validate_result, verify_sources)
from scoring import compare, score


def save(path, value):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode='w', encoding='utf-8', dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        json.dump(value, stream, ensure_ascii=False, sort_keys=True, indent=2, allow_nan=False)
        stream.write('\n')
        stream.flush()
        os.fsync(stream.fileno())
    try:
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def terminate(process):
    if process.poll() is not None:
        return
    os.killpg(process.pid, signal.SIGTERM)
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait()


def empty_run(library_id, outcome, attempts, elapsed):
    return {'library_id': library_id, 'outcome': outcome, 'publication_revision': None,
            'attempt_outcomes': attempts, 'entities': [], 'predictions': [], 'audits': [],
            'metrics': {'elapsed_seconds': elapsed, 'cold_seconds': None, 'warm_seconds': None,
                        'startup_seconds': None, 'peak_aggregate_memory_bytes': None, 'swap_growth_bytes': None},
            'cancellation_resume': None}


def run_adapter(benchmark, experiment, root, output, adapter, adapter_args, timeout, retry_failed=False):
    require(0 < timeout <= 43200, 'Adapter deadline must be in (0, 43200] seconds')
    verify_sources(benchmark, root)
    adapter = Path(adapter).resolve(strict=True)
    require(hashlib.sha256(adapter.read_bytes()).hexdigest() == experiment['adapter_sha256'],
            'Adapter bytes do not match frozen experiment')
    require(digest(adapter_args) == experiment.get('adapter_arguments_sha256', digest([])),
            'Adapter arguments/configuration are not frozen in the experiment')
    root = Path(root).resolve(strict=True)
    output = Path(output)
    output.mkdir(parents=True, exist_ok=True)
    manifest_path = output / 'experiment.json'
    if manifest_path.exists():
        require(read(manifest_path) == experiment, 'Output directory belongs to a different experiment')
    else:
        save(manifest_path, experiment)
    records = []
    for library in benchmark['libraries']:
        if library['split'] != experiment['split']:
            continue
        adapter_fields = ('configuration_id', 'component', 'model_id', 'model_sha256', 'quantization',
                          'quantization_sha256', 'worker_version', 'worker_sha256', 'runtime_version',
                          'policy_version', 'budget_version', 'prompt_sha256', 'adapter_version',
                          'track', 'comparison_basis', 'observation_width', 'ablation')
        request = {'schema_version': 'atlas-evaluation-adapter-request-1',
                   'library_id': library['id'], 'local_root': str(root),
                   'sources': [{'sha256': source['sha256'], 'path': source['path']}
                               for source in library['sources']],
                   'selected_inputs': experiment['selected_inputs'][library['id']],
                   'adapter_arguments_sha256': digest(adapter_args),
                   'experiment': {key: experiment[key] for key in adapter_fields}}
        if 'budget_limits' in experiment:
            request['experiment']['budget_limits'] = experiment['budget_limits']
        # No household/truth entities/opportunities/provenance pass to the adapter.
        # The full experiment has pins/selected hashes, never annotation values.
        key = digest(request)
        ledger_path = output / (key + '.json')
        ledger = read(ledger_path) if ledger_path.exists() else {'request_sha256': key, 'attempts': [], 'run': None}
        require(ledger['request_sha256'] == key, 'Saved adapter request changed')
        if ledger['attempts'] and ledger['attempts'][-1]['status'] == 'running':
            ledger['attempts'][-1].update(status='interrupted', charged_seconds=ledger['attempts'][-1]['reserved_seconds'])
            ledger['run'] = empty_run(library['id'], 'failed', ledger['attempts'],
                                      sum(attempt.get('charged_seconds', 0) for attempt in ledger['attempts']))
            save(ledger_path, ledger)
        existing = ledger.get('run')
        if existing and (existing['outcome'] == 'complete' or not retry_failed or len(ledger['attempts']) >= 2):
            records.append(existing)
            continue
        attempt = {'attempt': len(ledger['attempts']) + 1, 'status': 'running', 'reserved_seconds': timeout,
                   'started_at': datetime.now(timezone.utc).isoformat()}
        ledger['attempts'].append(attempt)
        save(ledger_path, ledger)  # Crash-safe reservation before the adapter can start.
        start = time.monotonic()
        process = None
        try:
            with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
                process = subprocess.Popen([str(adapter), *adapter_args], stdin=subprocess.PIPE,
                                           stdout=stdout, stderr=stderr, text=True, start_new_session=True)
                process.communicate(canonical(request), timeout=timeout)
                stderr.seek(max(0, stderr.tell() - 2000))
                require(process.returncode == 0, 'Adapter failed: ' + stderr.read().decode('utf-8', errors='replace'))
                require(stdout.tell() <= 64 * 1024 * 1024, 'Adapter result exceeds 64 MiB')
                stdout.seek(0)
                run = json.load(stdout)
            require(run.get('library_id') == library['id'], 'Adapter returned another library')
            attempt.update(status='complete', charged_seconds=time.monotonic() - start)
            # Keep adapter measurements; additionally retain the harness wall time.
            run.setdefault('harness_elapsed_seconds', attempt['charged_seconds'])
            partial = {'schema_version': RESULT, 'experiment_sha256': digest(experiment), 'libraries': [run]}
            # Validate all other fields through a one-library projected contract.
            projected_benchmark = dict(benchmark, libraries=[library])
            projected_experiment = dict(experiment, selected_inputs={library['id']: experiment['selected_inputs'][library['id']]})
            partial['experiment_sha256'] = digest(projected_experiment)
            validate_result(partial, projected_experiment, projected_benchmark)
            ledger['run'] = run
        except (ValueError, OSError, subprocess.TimeoutExpired) as error:
            if process is not None:
                terminate(process)
            attempt.update(status='failed', charged_seconds=time.monotonic() - start, error=str(error))
            ledger['run'] = empty_run(library['id'], 'failed', ledger['attempts'],
                                      sum(a.get('charged_seconds', a['reserved_seconds']) for a in ledger['attempts']))
        except KeyboardInterrupt:
            if process is not None:
                terminate(process)
            attempt.update(status='cancelled', charged_seconds=time.monotonic() - start)
            ledger['run'] = empty_run(library['id'], 'cancelled', ledger['attempts'], attempt['charged_seconds'])
            save(ledger_path, ledger)
            raise
        save(ledger_path, ledger)
        records.append(ledger['run'])
    result = {'schema_version': RESULT, 'experiment_sha256': digest(experiment), 'libraries': records}
    validate_result(result, experiment, benchmark)
    save(output / 'result.json', result)
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    validate = commands.add_parser('validate', help='Validate annotations, splits and optional local source hashes')
    validate.add_argument('--benchmark', required=True)
    validate.add_argument('--local-root')
    validate.add_argument('--experiment')
    freeze = commands.add_parser('freeze', help='Record a reviewed development freeze before opening acceptance data')
    freeze.add_argument('--benchmark', required=True)
    freeze.add_argument('--development-evidence', required=True)
    freeze.add_argument('--output', required=True)
    run = commands.add_parser('run', help='Run a pinned local adapter without passing ground truth')
    for name in ('benchmark', 'experiment', 'local-root', 'output', 'adapter'):
        run.add_argument('--' + name, required=True)
    run.add_argument('--adapter-arg', action='append', default=[])
    run.add_argument('--timeout', type=int, default=7200)
    run.add_argument('--retry-failed', action='store_true')
    scoring = commands.add_parser('score')
    for name in ('benchmark', 'experiment', 'result'):
        scoring.add_argument('--' + name, required=True)
    scoring.add_argument('--output')
    comparison = commands.add_parser('compare')
    for name in ('benchmark', 'baseline-experiment', 'candidate-experiment', 'baseline-result', 'candidate-result'):
        comparison.add_argument('--' + name, required=True)
    comparison.add_argument('--gate', choices=('model', 'system'), required=True)
    comparison.add_argument('--output')
    args = parser.parse_args(argv)
    try:
        benchmark = validate_benchmark(read(args.benchmark))
        if args.command == 'validate':
            checked = verify_sources(benchmark, args.local_root) if args.local_root else None
            if args.experiment:
                validate_experiment(read(args.experiment), benchmark)
            result = {'valid': True, 'benchmark_sha256': digest(benchmark),
                      'rules_sha256': digest(benchmark['rules']), 'verified_local_sources': checked,
                      'empirical_status': 'not_evaluated'}
        elif args.command == 'freeze':
            require(not benchmark.get('freeze'), 'An existing freeze is immutable; use a new benchmark version')
            evidence_path = Path(args.development_evidence).resolve(strict=True)
            evidence_hash = hashlib.sha256(evidence_path.read_bytes()).hexdigest()
            benchmark['freeze'] = {'rules_sha256': digest(benchmark['rules']),
                                   'development_evidence': str(evidence_path), 'development_evidence_sha256': evidence_hash,
                                   'before_acceptance': True, 'frozen_at': datetime.now(timezone.utc).isoformat()}
            result = validate_benchmark(benchmark)
        elif args.command in ('score', 'run'):
            experiment = validate_experiment(read(args.experiment), benchmark)
            if args.command == 'run':
                result = run_adapter(benchmark, experiment, args.local_root, args.output, args.adapter,
                                     args.adapter_arg, args.timeout, args.retry_failed)
            else:
                run_result = validate_result(read(args.result), experiment, benchmark)
                result = score(benchmark, experiment, run_result)
        else:
            baseline_experiment = validate_experiment(read(args.baseline_experiment), benchmark)
            candidate_experiment = validate_experiment(read(args.candidate_experiment), benchmark)
            baseline_result = validate_result(read(args.baseline_result), baseline_experiment, benchmark)
            candidate_result = validate_result(read(args.candidate_result), candidate_experiment, benchmark)
            result = compare(benchmark, baseline_experiment, candidate_experiment,
                             score(benchmark, baseline_experiment, baseline_result),
                             score(benchmark, candidate_experiment, candidate_result), args.gate)
        if getattr(args, 'output', None) and args.command != 'run':
            save(args.output, result)
        print(json.dumps(result, ensure_ascii=False, sort_keys=True, allow_nan=False))
        return 0
    except (OSError, ValueError, KeyError, TypeError) as error:
        print('error: ' + str(error), file=sys.stderr)
        return 1


if __name__ == '__main__':
    raise SystemExit(main())
