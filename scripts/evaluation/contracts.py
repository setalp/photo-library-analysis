"""Versioned local evaluation contracts. No inference or network access."""
import hashlib
from datetime import date
import json
import math
from pathlib import Path
import re

BENCHMARK = 'atlas-predictive-benchmark-1'
EXPERIMENT = 'atlas-predictive-experiment-1'
RESULT = 'atlas-predictive-result-1'
SCORE = 'atlas-predictive-score-1'
HASH = re.compile(r'[0-9a-f]{64}')
DOMAINS = ('relationships', 'places', 'dates', 'identity', 'animals', 'employment', 'education', 'travel')
OBSERVABILITY = ('in_library', 'outside_sample', 'absent', 'unknown')
RULES_PATH = Path(__file__).with_name('rules-v1.json')


def require(condition, message):
    if not condition:
        raise ValueError(message)


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=False, allow_nan=False)


def digest(value):
    return hashlib.sha256(canonical(value).encode('utf-8')).hexdigest()


def read(path):
    return json.loads(Path(path).read_text(encoding='utf-8'),
                      parse_constant=lambda value: (_ for _ in ()).throw(ValueError('Nonfinite JSON value: ' + value)))


def text(value, field):
    require(isinstance(value, str) and value.strip(), field + ' must be nonempty text')


def sha(value, field):
    require(isinstance(value, str) and HASH.fullmatch(value), field + ' must be a SHA-256 digest')


def unique(rows, field, label):
    require(isinstance(rows, list), label + ' must be an array')
    ids = [row.get(field) for row in rows]
    for value in ids:
        text(value, label + '.' + field)
    require(len(ids) == len(set(ids)), 'Duplicate ' + label + ' identity')


def region(box):
    require(isinstance(box, list) and len(box) == 4 and
            all(isinstance(v, (int, float)) and not isinstance(v, bool) and math.isfinite(v) for v in box),
            'Occurrence region must be oriented normalized [x,y,width,height]')
    x, y, width, height = box
    require(x >= 0 and y >= 0 and width > 0 and height > 0 and x + width <= 1 and y + height <= 1,
            'Occurrence region exceeds the oriented image')


def period(value):
    require(isinstance(value, dict), 'Period must be an object')
    require(value.get('precision') in ('day', 'month', 'year', 'recurring_window', 'unknown'),
            'Period needs explicit precision')
    require('start' in value and 'end' in value, 'Unknown period bounds must be null')
    for bound in (value['start'], value['end']):
        require(bound is None or isinstance(bound, str), 'Period bounds must be strings or null')
    if value['precision'] == 'unknown':
        require(value['start'] is None and value['end'] is None, 'Unknown dates cannot invent bounds')
    if value['precision'] == 'recurring_window':
        require(isinstance(value.get('wraps_year'), bool) and value.get('calendar'),
                'Recurring windows need wraps_year and source calendar')
    for bound in (value['start'], value['end']):
        if bound is None:
            continue
        precision = value['precision']
        try:
            if precision == 'day':
                require(re.fullmatch(r'\d{4}-\d{2}-\d{2}', bound), 'Invalid day precision')
                date.fromisoformat(bound)
            elif precision == 'month':
                require(re.fullmatch(r'\d{4}-\d{2}', bound), 'Invalid month precision')
                date.fromisoformat(bound + '-01')
            elif precision == 'year':
                require(re.fullmatch(r'\d{4}', bound) and int(bound) > 0, 'Invalid year precision')
            elif precision == 'recurring_window' and value['calendar'] == 'gregorian':
                require(re.fullmatch(r'\d{2}-\d{2}', bound), 'Invalid recurring month/day')
                date.fromisoformat('2000-' + bound)
        except ValueError as error:
            raise ValueError('Invalid date bound: ' + bound) from error
    if value['precision'] == 'recurring_window' and value['start'] and value['end']:
        require(value['wraps_year'] == (value['start'] > value['end']), 'Recurring window year wrapping disagrees with bounds')
    elif value['start'] and value['end']:
        require(value['start'] <= value['end'], 'Period bounds are reversed')


def validate_rules(rules):
    require(rules.get('version') == 'atlas-predictive-scoring-1', 'Unsupported scoring policy')
    require(rules.get('bootstrap_resamples') == 10000, 'v1 uses exactly 10000 household resamples')
    require(rules.get('bootstrap_seed') == 20261205, 'v1 bootstrap seed is frozen')
    require(rules.get('region_iou') == 0.5 and rules.get('alignment') == 'greedy_iou_majority_v1',
            'Unsupported occurrence alignment policy')
    require(rules.get('domain_weights') == {domain: 1 for domain in DOMAINS},
            'v1 uses equal domain weights')
    require(rules == read(RULES_PATH), 'Changed scoring defaults require a new policy implementation/version')
    return rules


def validate_benchmark(data):
    require(data.get('schema_version') == BENCHMARK, 'Unsupported benchmark schema')
    text(data.get('benchmark_id'), 'benchmark_id')
    require(data.get('data_class') in ('fictional', 'redistributable', 'private'), 'Declare benchmark data_class')
    text(data.get('annotation_provenance'), 'annotation_provenance')
    validate_rules(data.get('rules', {}))
    unique(data.get('libraries'), 'id', 'library')
    require(data['libraries'], 'Benchmark has no libraries; empirical evaluation is unavailable')
    split_groups, source_splits, truth_splits, evidence_group_splits = {}, {}, {}, {}
    for library in data['libraries']:
        split = library.get('split')
        require(split in ('development', 'acceptance'), 'Unknown dataset split')
        for field in ('household_id', 'origin_id'):
            text(library.get(field), field)
            key = (field, library[field])
            require(split_groups.setdefault(key, split) == split, 'Household/shared-library origin crosses splits')
        unique(library.get('sources'), 'sha256', 'source')
        source_hashes = {source['sha256'] for source in library['sources']}
        for source in library['sources']:
            sha(source['sha256'], 'source.sha256')
            require(source_splits.setdefault(source['sha256'], split) == split, 'Source hash crosses splits')
            for field in ('path', 'copy_group', 'episode_group'):
                text(source.get(field), 'source.' + field)
                if field != 'path':
                    require(evidence_group_splits.setdefault((field, source[field]), split) == split,
                            'Copy/episode evidence group crosses splits')
            path = Path(source['path'])
            require(not path.is_absolute() and '..' not in path.parts, 'Source paths must stay inside the local data root')
        unique(library.get('entities'), 'truth_id', 'truth entity')
        truth_ids = {entity['truth_id'] for entity in library['entities']}
        for entity in library['entities']:
            require(entity.get('kind') in ('person', 'animal', 'document_subject', 'organization', 'place', 'episode'),
                    'Unknown truth entity kind')
            # Global truth IDs prevent the same household/pet being relabeled into acceptance.
            require(truth_splits.setdefault(entity['truth_id'], split) == split, 'Truth identity crosses splits')
            require(isinstance(entity.get('occurrences'), list), 'Truth occurrences must be an array')
            for occurrence in entity['occurrences']:
                require(occurrence.get('source_sha256') in source_hashes, 'Occurrence references an unknown source')
                region(occurrence.get('region'))
            if not entity['occurrences']:
                sha(entity.get('source_identity'), 'Source-only truth identity anchor')
        unique(library.get('opportunities'), 'id', 'opportunity')
        semantic = set()
        for opportunity in library['opportunities']:
            require(opportunity.get('domain') in DOMAINS, 'Unknown scoring domain')
            for field in ('question_id', 'slot', 'annotation_provenance'):
                text(opportunity.get(field), 'opportunity.' + field)
            require(opportunity.get('truth_status') in ('known', 'unknown'), 'Truth status must be known or unknown')
            require(opportunity.get('observability') in OBSERVABILITY, 'Declare evidence observability')
            subjects = opportunity.get('subjects')
            require(isinstance(subjects, list) and subjects and all(s in truth_ids for s in subjects),
                    'Opportunity subjects must resolve to truth entities in directed order')
            require(isinstance(opportunity.get('directed'), bool), 'Declare role direction')
            require(isinstance(opportunity.get('explicit'), bool), 'Declare explicit versus contextual evidence')
            period(opportunity.get('period'))
            require(isinstance(opportunity.get('source_sha256s'), list) and
                    all(s in source_hashes for s in opportunity['source_sha256s']), 'Unknown opportunity source')
            if opportunity['truth_status'] == 'known' and opportunity['observability'] in ('in_library', 'outside_sample'):
                require(opportunity['source_sha256s'], 'Recoverable known opportunity needs source evidence')
            require(isinstance(opportunity.get('source_evidence_complete'), bool), 'Declare whether source support is exhaustively annotated')
            tolerance = opportunity.get('tolerance', {})
            require(isinstance(tolerance.get('date_days'), int) and 0 <= tolerance['date_days'] <= 366,
                    'Freeze nonnegative date tolerance')
            require(isinstance(tolerance.get('predicates'), list), 'Freeze acceptable role specificity')
            require(isinstance(tolerance.get('geographic_granularity'), list), 'Freeze acceptable geographic granularity')
            require(set(tolerance['geographic_granularity']) <= {'building', 'venue', 'campus', 'street', 'neighborhood', 'city', 'region'},
                    'Unknown geographic granularity')
            if opportunity['truth_status'] == 'known':
                require(tolerance['predicates'], 'Known truth needs acceptable predicates')
                require(isinstance(opportunity.get('values'), list) and opportunity['values'], 'Known truth needs accepted literal values (null when inapplicable)')
                for value in opportunity['values']:
                    if isinstance(value, dict) and 'extent' in value:
                        extent = value['extent']
                        require(isinstance(extent, dict) and all(isinstance(extent.get(k), (int, float)) and math.isfinite(extent[k])
                                                                for k in ('latitude_deg', 'longitude_deg', 'radius_m')),
                                'Venue extent needs finite WGS84 center and radius in meters')
                        require(-90 <= extent['latitude_deg'] <= 90 and -180 <= extent['longitude_deg'] <= 180 and extent['radius_m'] >= 0,
                                'Invalid venue extent')
            semantic_key = canonical([opportunity['domain'], opportunity['slot'], subjects if opportunity['directed'] else sorted(subjects),
                                      opportunity['period'], sorted(tolerance.get('predicates'))])
            require(semantic_key not in semantic, 'Duplicate annotated semantic opportunity')
            semantic.add(semantic_key)
    if data.get('freeze') is not None:
        frozen = data['freeze']
        require(frozen.get('rules_sha256') == digest(data['rules']), 'Frozen rules hash mismatch')
        text(frozen.get('development_evidence'), 'freeze.development_evidence')
        text(frozen.get('frozen_at'), 'freeze.frozen_at')
        require(frozen.get('before_acceptance') is True, 'Rules must be frozen before acceptance inspection')
    return data


def verify_sources(data, root):
    root = Path(root).resolve(strict=True)
    checked = set()
    for library in data['libraries']:
        for source in library['sources']:
            path = (root / source['path']).resolve(strict=True)
            require(path.is_relative_to(root), 'Source symlink escapes local data root')
            if (path, source['sha256']) in checked:
                continue
            hasher = hashlib.sha256()
            with path.open('rb') as stream:
                for block in iter(lambda: stream.read(1024 * 1024), b''):
                    hasher.update(block)
            require(hasher.hexdigest() == source['sha256'], 'Local source hash mismatch: ' + source['path'])
            checked.add((path, source['sha256']))
    return len(checked)


def validate_experiment(data, benchmark):
    require(data.get('schema_version') == EXPERIMENT, 'Unsupported experiment schema')
    for field in ('experiment_id', 'configuration_id', 'baseline_id', 'component', 'model_id',
                  'quantization', 'worker_version', 'runtime_version', 'policy_version', 'budget_version',
                  'hardware', 'os', 'adapter_version'):
        text(data.get(field), field)
    for field in ('model_sha256', 'quantization_sha256', 'worker_sha256', 'prompt_sha256', 'adapter_sha256'):
        sha(data.get(field), field)
    if 'adapter_arguments_sha256' in data:
        sha(data['adapter_arguments_sha256'], 'adapter_arguments_sha256')
    if 'budget_limits' in data:
        limits = data['budget_limits']
        require(isinstance(limits, dict) and set(limits) <= {'total_timeout_seconds', 'visual_max_seconds', 'fixed_input_max_bytes'},
                'Unknown concrete experiment budget')
        for key in ('total_timeout_seconds', 'visual_max_seconds'):
            require(isinstance(limits.get(key), int) and not isinstance(limits[key], bool) and 0 < limits[key] <= 43200,
                    'Declare positive bounded concrete budget: ' + key)
        require(limits['visual_max_seconds'] <= limits['total_timeout_seconds'], 'Visual allowance exceeds total allowance')
        if 'fixed_input_max_bytes' in limits:
            require(isinstance(limits['fixed_input_max_bytes'], int) and limits['fixed_input_max_bytes'] > 0,
                    'Fixed-input byte allowance must be positive')
    require(data.get('benchmark_sha256') == digest(benchmark), 'Experiment benchmark hash mismatch')
    require(data.get('rules_sha256') == digest(benchmark['rules']), 'Experiment scoring rules hash mismatch')
    require(data.get('split') in ('development', 'acceptance'), 'Experiment split is required')
    require(data.get('track') in ('fixed_input_extraction', 'fixed_evidence_reasoning', 'full_pipeline'), 'Unknown experiment track')
    require(data.get('ablation') in ('baseline', 'model_only', 'reasoning_only', 'discovery_only', 'combined', 'animal_evidence'), 'Declare paired ablation')
    require(data.get('comparison_basis') in ('identical_inputs', 'equal_total_budget'), 'Declare comparison input/budget basis')
    require(isinstance(data.get('candidate_index'), int) and 0 <= data['candidate_index'] <= 3, 'At most three initial candidates')
    require(isinstance(data.get('adapter_revision'), int) and 0 <= data['adapter_revision'] <= 2, 'At most two development adapter revisions')
    require(data.get('observation_width') == 1, 'Initial comparisons use observation width one')
    require(isinstance(data.get('selected_inputs'), dict), 'Record selected source hashes per library')
    libraries = {lib['id']: lib for lib in benchmark['libraries'] if lib['split'] == data['split']}
    require(set(data['selected_inputs']) == set(libraries), 'Selected inputs must cover every library in the split')
    for library_id, hashes in data['selected_inputs'].items():
        require(isinstance(hashes, list) and len(hashes) == len(set(hashes)) and
                set(hashes) <= {s['sha256'] for s in libraries[library_id]['sources']}, 'Selected source hashes are invalid')
    if data['split'] == 'acceptance':
        require(benchmark.get('freeze'), 'Acceptance requires rules frozen on development evidence')
        require(data.get('adapter_frozen') is True, 'Freeze adapter before acceptance')
    return data


def validate_result(data, experiment, benchmark):
    require(data.get('schema_version') == RESULT, 'Unsupported run-result schema')
    require(data.get('experiment_sha256') == digest(experiment), 'Result experiment hash mismatch')
    libraries = {lib['id']: lib for lib in benchmark['libraries'] if lib['split'] == experiment['split']}
    unique(data.get('libraries'), 'library_id', 'result library')
    require({lib['library_id'] for lib in data['libraries']} == set(libraries), 'Missing/extra run library result')
    for run in data['libraries']:
        library = libraries[run['library_id']]
        source_hashes = {s['sha256'] for s in library['sources']}
        require(run.get('outcome') in ('complete', 'failed', 'cancelled', 'partial'), 'Unknown run outcome')
        require('publication_revision' in run and 'attempt_outcomes' in run, 'Record publication and attempt outcomes')
        require(isinstance(run['attempt_outcomes'], list), 'Attempt outcomes must be an array')
        unique(run.get('entities'), 'id', 'runtime entity')
        entity_ids = {e['id'] for e in run['entities']}
        for entity in run['entities']:
            require(entity.get('kind') in ('person', 'animal', 'document_subject', 'organization', 'place', 'episode'), 'Unknown runtime entity kind')
            require(isinstance(entity.get('occurrences'), list), 'Runtime occurrences must be an array')
            for occurrence in entity['occurrences']:
                require(occurrence.get('source_sha256') in source_hashes, 'Unknown runtime occurrence source')
                region(occurrence.get('region'))
            if entity.get('source_identity') is not None:
                sha(entity['source_identity'], 'Runtime source-only identity anchor')
        unique(run.get('predictions'), 'id', 'prediction')
        for prediction in run['predictions']:
            require(prediction.get('domain') in DOMAINS, 'Unknown prediction domain')
            for field in ('slot', 'predicate'):
                text(prediction.get(field), 'prediction.' + field)
            require(isinstance(prediction.get('subjects'), list) and prediction['subjects'] and
                    all(subject in entity_ids for subject in prediction['subjects']), 'Unknown predicted subject')
            require(isinstance(prediction.get('leading'), bool), 'Declare leading predictions')
            require(isinstance(prediction.get('directed'), bool), 'Declare prediction direction')
            require(isinstance(prediction.get('rank'), int) and prediction['rank'] >= 1, 'Candidate rank starts at one')
            require('value' in prediction, 'Prediction value must be explicit, including null')
            period(prediction.get('period'))
            require(isinstance(prediction.get('source_sha256s'), list), 'Prediction sources must be an array')
            # Unknown hashes are scored as citation failures, never silently removed.
            for source in prediction['source_sha256s']:
                sha(source, 'prediction source')
        metrics = run.get('metrics', {})
        for field in ('elapsed_seconds', 'cold_seconds', 'warm_seconds', 'startup_seconds',
                      'peak_aggregate_memory_bytes', 'swap_growth_bytes'):
            require(field in metrics, 'Missing metric field: ' + field)
            value = metrics[field]
            require(value is None or isinstance(value, (int, float)) and not isinstance(value, bool) and
                    math.isfinite(value) and value >= 0, 'Invalid measured metric: ' + field)
        require('cancellation_resume' in run, 'Record cancellation/resume result or null')
        unique(run.get('audits', []), 'prediction_id', 'claim audit')
        for audit in run.get('audits', []):
            require(audit['prediction_id'] in {p['id'] for p in run['predictions']}, 'Audit references missing prediction')
            require(audit.get('status') in ('verified_correct', 'verified_false', 'unverifiable'), 'Unknown audit status')
            require(audit.get('blinded') is True, 'Promotion audits must be blinded')
            text(audit.get('provenance'), 'audit.provenance')
    return data
