#!/usr/bin/env python3
"""Exercise the real engine/scorer on authored fictional evidence, without ML."""
import argparse
import copy
import hashlib
import json
from pathlib import Path
import subprocess

from benchmark import run_adapter, save
from contracts import digest, read, validate_benchmark, validate_experiment
from scoring import compare, score


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--engine', required=True)
    parser.add_argument('--output', required=True)
    args = parser.parse_args()
    output = Path(args.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    engine = Path(args.engine).resolve(strict=True)
    work = output / 'workspace'
    evidence = output / 'evidence.json'
    subprocess.run([str(engine), '--work', str(work), 'evaluation-fixture', str(evidence)], check=True)
    fixed = read(evidence)
    inputs = output / 'sources'
    inputs.mkdir(exist_ok=True)
    benchmark = validate_benchmark(read(Path(__file__).with_name('fixtures') / 'benchmark.json'))
    for i, source in enumerate(benchmark['libraries'][0]['sources']):
        path = inputs / source['path']
        path.parent.mkdir(parents=True, exist_ok=True)
        raw = ('source' + str(i)).encode()
        assert hashlib.sha256(raw).hexdigest() == source['sha256']
        path.write_bytes(raw)
    adapter = Path(__file__).with_name('engine_adapter.py').resolve()
    config = {'schema_version': 'atlas-engine-adapter-config-1', 'engine': str(engine),
              'engine_sha256': sha(engine), 'projection_timeout_seconds': 120,
              'libraries': {'library': {'work': str(work), 'evidence': str(evidence), 'evidence_sha256': sha(evidence)}}}
    config_path = output / 'adapter-config.json'
    save(config_path, config)
    adapter_args = ['--config', str(config_path), '--config-sha256', sha(config_path)]
    base = read(Path(__file__).with_name('fixtures') / 'experiment.json')
    base.update(adapter_version='atlas-evidence-adapter-v1', adapter_sha256=sha(adapter),
                adapter_arguments_sha256=digest(adapter_args), model_sha256=fixed['model_version'],
                runtime_version='actual-rust-engine-fictional-data', selected_inputs={
                    'library': [s['sha256'] for s in benchmark['libraries'][0]['sources']]})
    experiments, scores, results = {}, {}, {}
    for ablation in ['baseline', 'model_only', 'reasoning_only', 'discovery_only', 'combined', 'animal_evidence']:
        experiment = copy.deepcopy(base)
        experiment.update(experiment_id='engine-mechanics-' + ablation, configuration_id=ablation,
                          ablation=ablation, candidate_index=0)
        validate_experiment(experiment, benchmark)
        result = run_adapter(benchmark, experiment, inputs, output / ablation,
                             adapter, adapter_args, 120)
        experiments[ablation], results[ablation] = experiment, result
        scores[ablation] = score(benchmark, experiment, result)
        save(output / ablation / 'score.json', scores[ablation])
    decisions = {ablation: compare(benchmark, experiments['baseline'], experiments[ablation],
                                  scores['baseline'], scores[ablation], 'system')
                 for ablation in experiments if ablation != 'baseline'}
    report = {'schema_version': 'atlas-engine-mechanics-report-1', 'data_class': 'fictional',
              'scope': 'actual engine fixed-evidence replay and scoring mechanics; no extraction/model/discovery quality experiment',
              'ablations': {name: {'outcome': result['libraries'][0]['outcome'],
                                  'prediction_count': len(result['libraries'][0]['predictions'])}
                            for name, result in results.items()},
              'decisions': decisions, 'model_decision': 'retain_baseline', 'release_ready': False,
              'empirical_blockers': ['No representative annotated household development and held-out acceptance manifests found in authorized local evaluation storage',
                                     'Fictional ablations without saved alternate model/discovery results are intentional no-ops',
                                     'No independent blinded claim audit, three-track candidate evaluation or aggregate app-memory acceptance']}
    save(output / 'mechanics-report.json', report)
    print(json.dumps(report, sort_keys=True))


if __name__ == '__main__':
    main()
