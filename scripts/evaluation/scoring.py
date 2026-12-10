"""Frozen semantic scoring and paired household uncertainty; stdlib only."""
from collections import Counter, defaultdict
from datetime import date
import math
import random
import statistics

from contracts import SCORE, canonical, digest, require


def iou(left, right):
    x = max(left[0], right[0])
    y = max(left[1], right[1])
    width = max(0, min(left[0] + left[2], right[0] + right[2]) - x)
    height = max(0, min(left[1] + left[3], right[1] + right[3]) - y)
    intersection = width * height
    union = left[2] * left[3] + right[2] * right[3] - intersection
    return intersection / union if union else 0


def align_entities(library, run, threshold):
    """One mapping per run; matching is independent of claims/desired answers.

    Greedy descending IoU matching is one-to-one within each source/kind. Each
    runtime cluster maps to its unique majority truth identity; ties stay unknown.
    Several runtime fragments may map to one truth identity and are reported.
    """
    truth, predicted = defaultdict(list), defaultdict(list)
    for entity in library['entities']:
        for occurrence in entity['occurrences']:
            truth[(occurrence['source_sha256'], entity['kind'])].append((entity['truth_id'], occurrence['region']))
    for entity in run['entities']:
        for occurrence in entity['occurrences']:
            predicted[(occurrence['source_sha256'], entity['kind'])].append((entity['id'], occurrence['region']))
    counts = defaultdict(Counter)
    unmatched = 0
    for key, rows in predicted.items():
        originals = sorted(truth.get(key, []), key=canonical)
        rows = sorted(rows, key=canonical)
        edges = sorted((-iou(row[1], original[1]), row[0], original[0], i, j)
                       for i, row in enumerate(rows) for j, original in enumerate(originals)
                       if iou(row[1], original[1]) >= threshold)
        used_rows, used_truth = set(), set()
        for _, runtime_id, truth_id, i, j in edges:
            if i not in used_rows and j not in used_truth:
                counts[runtime_id][truth_id] += 1
                used_rows.add(i)
                used_truth.add(j)
        unmatched += len(rows) - len(used_rows)
    mapping, cluster_rows = {}, []
    source_only = defaultdict(list)
    for entity in library['entities']:
        if not entity['occurrences']:
            source_only[(entity['kind'], entity['source_identity'])].append(entity['truth_id'])
    for entity in sorted(run['entities'], key=lambda entity: entity['id']):
        counter = counts[entity['id']]
        ranked = sorted(counter.items(), key=lambda item: (-item[1], item[0]))
        target = None
        if ranked and (len(ranked) == 1 or ranked[0][1] > ranked[1][1]):
            target = ranked[0][0]
        if not entity['occurrences'] and entity.get('source_identity'):
            anchors = source_only[(entity['kind'], entity['source_identity'])]
            if len(anchors) == 1:
                target = anchors[0]
        mapping[entity['id']] = target
        matched = sum(counter.values())
        cluster_rows.append({'runtime_id': entity['id'], 'truth_id': target,
                             'matched_occurrences': matched, 'truth_counts': dict(counter),
                             'impure_occurrences': matched - max(counter.values(), default=0),
                             'purity': max(counter.values()) / matched if matched else None})
    fragments = Counter(value for value in mapping.values() if value is not None)
    return mapping, {'mapping': mapping, 'clusters': cluster_rows,
                     'fragmented_truth_identities': {key: value for key, value in fragments.items() if value > 1},
                     'unmatched_runtime_occurrences': unmatched,
                     'mixed_cluster_count': sum(len(row['truth_counts']) > 1 for row in cluster_rows)}


def period_matches(actual, expected, tolerance):
    if actual['precision'] != expected['precision']:
        return False
    if actual['precision'] == 'recurring_window':
        return actual == expected  # Includes calendar and year wrapping; never shift February 29.
    for side in ('start', 'end'):
        left, right = actual[side], expected[side]
        if left == right:
            continue
        if actual['precision'] != 'day' or left is None or right is None:
            return False
        try:
            if abs((date.fromisoformat(left) - date.fromisoformat(right)).days) > tolerance:
                return False
        except ValueError:
            return False
    return actual.get('calendar') == expected.get('calendar')


def distance_m(left, right):
    lat1, lat2 = math.radians(left['latitude_deg']), math.radians(right['latitude_deg'])
    dlat = lat2 - lat1
    dlon = math.radians(right['longitude_deg'] - left['longitude_deg'])
    a = math.sin(dlat / 2) ** 2 + math.cos(lat1) * math.cos(lat2) * math.sin(dlon / 2) ** 2
    return 6371008.8 * 2 * math.atan2(math.sqrt(a), math.sqrt(max(0, 1 - a)))


def value_matches(prediction, opportunity):
    value = prediction['value']
    granularity = opportunity['tolerance']['geographic_granularity']
    if granularity:
        if not isinstance(value, dict) or value.get('granularity') not in granularity:
            return False
        for expected in opportunity['values']:
            if value == expected:
                return True
            if isinstance(expected, dict) and expected.get('extent'):
                extent = expected['extent']
                if all(isinstance(value.get(k), (int, float)) and math.isfinite(value[k])
                       for k in ('latitude_deg', 'longitude_deg')):
                    if not (-90 <= value['latitude_deg'] <= 90 and -180 <= value['longitude_deg'] <= 180):
                        continue
                    if distance_m(value, extent) <= extent['radius_m']:
                        return True
        return False
    return value in opportunity['values']


def subjects_match(subjects, opportunity):
    expected = opportunity['subjects']
    return subjects == expected if opportunity['directed'] else sorted(subjects) == sorted(expected)


def answer_matches(prediction, subjects, opportunity):
    return (subjects_match(subjects, opportunity)
            and prediction['directed'] == opportunity['directed']
            and prediction['predicate'] in opportunity['tolerance']['predicates']
            and period_matches(prediction['period'], opportunity['period'], opportunity['tolerance']['date_days'])
            and value_matches(prediction, opportunity))


def ratio(numerator, denominator):
    return numerator / denominator if denominator else None


def mean(values):
    values = [value for value in values if value is not None]
    return statistics.mean(values) if values else None


def counters():
    return {key: 0 for key in ('tp', 'fp', 'fn', 'known_opportunities', 'recoverable_opportunities',
                              'whole_life_recovered', 'candidate_top3_recovered', 'leading_claims',
                              'unknown_truth_claims', 'unsupported', 'unresolved', 'wrong_person',
                              'wrong_direction', 'wrong_period', 'wrong_role', 'wrong_value',
                              'wrong_source', 'critical_errors', 'verified_correct_extras',
                              'verified_false_extras', 'unverifiable', 'unchecked', 'duplicates', 'annotation_audit_conflicts')}


def metrics(counts):
    return dict(counts, precision=ratio(counts['tp'], counts['tp'] + counts['fp']),
                recall=ratio(counts['tp'], counts['recoverable_opportunities']),
                f2=ratio(5 * counts['tp'], 5 * counts['tp'] + 4 * counts['fn'] + counts['fp']),
                whole_life_completeness=ratio(counts['whole_life_recovered'], counts['known_opportunities']),
                candidate_top3_recall=ratio(counts['candidate_top3_recovered'], counts['recoverable_opportunities']),
                unverifiable_rate=ratio(counts['unverifiable'], counts['leading_claims']))


def score_library(library, run, rules):
    mapping, alignment = align_entities(library, run, rules['region_iou'])
    rows = defaultdict(counters)
    opportunities = library['opportunities']
    source_hashes = {source['sha256'] for source in library['sources']}
    audits = {audit['prediction_id']: audit for audit in run.get('audits', [])}
    deduped = {}
    for prediction in run['predictions']:
        subjects = [mapping.get(subject) or 'unmapped:' + subject for subject in prediction['subjects']]
        # Predicate is kept so compatible roles are separately scorable.
        key_subjects = subjects if prediction['directed'] else sorted(subjects)
        key = canonical([prediction['domain'], prediction['slot'], key_subjects, prediction['predicate'],
                         prediction['value'], prediction['period']])
        if key in deduped:
            if prediction['leading']:
                rows[prediction['domain']]['duplicates'] += 1
            previous = deduped[key][0]
            if (not prediction['leading'], prediction['rank'], prediction['id']) >= (
                    not previous['leading'], previous['rank'], previous['id']):
                continue
        deduped[key] = (prediction, subjects)
    recovered, top3 = set(), set()
    claims = []
    for key, (prediction, subjects) in sorted(deduped.items()):
        domain = prediction['domain']
        count = rows[domain]
        plausible = [opportunity for opportunity in opportunities
                     if opportunity['domain'] == domain and opportunity['slot'] == prediction['slot']]
        aligned = [opportunity for opportunity in plausible if subjects_match(subjects, opportunity)]
        # A same-subject or uniquely reversed direction is an attributable error.
        # Otherwise, only a unique overlapping opportunity can diagnose a wrong person.
        if not aligned:
            aligned = [opportunity for opportunity in plausible
                       if len(subjects) == 2 and subjects[::-1] == opportunity['subjects']]
        if not aligned:
            overlaps = [opportunity for opportunity in plausible if set(subjects) & set(opportunity['subjects'])]
            aligned = overlaps if len(overlaps) == 1 else []
        if not aligned:
            source_bound = [opportunity for opportunity in plausible
                            if set(prediction['source_sha256s']) & set(opportunity['source_sha256s'])]
            aligned = source_bound if len(source_bound) == 1 else []
        exact = [opportunity for opportunity in aligned if opportunity['truth_status'] == 'known'
                 and answer_matches(prediction, subjects, opportunity)]
        target = None
        if len(exact) == 1:
            target = exact[0]
        elif len(aligned) == 1:
            target = aligned[0]
        else:
            narrowed = [opportunity for opportunity in aligned
                        if prediction['predicate'] in opportunity['tolerance']['predicates']
                        and period_matches(prediction['period'], opportunity['period'], opportunity['tolerance']['date_days'])]
            if len(narrowed) == 1:
                target = narrowed[0]
        citations = prediction['source_sha256s']
        wrong_source = bool(set(citations) - source_hashes)
        unsupported = not citations
        if target and target['source_evidence_complete']:
            wrong_source = wrong_source or bool(set(citations) - set(target['source_sha256s']))
        correct = bool(target and target['truth_status'] == 'known'
                       and answer_matches(prediction, subjects, target) and not wrong_source and not unsupported)
        recoverable = bool(target and target['observability'] in ('in_library', 'outside_sample'))
        if correct and prediction['rank'] <= 3 and recoverable:
            top3.add(target['id'])
        if not prediction['leading']:
            continue
        count['leading_claims'] += 1
        audit = audits.get(prediction['id'])
        if audit and target and target['truth_status'] == 'known':
            if (audit['status'] == 'verified_false' and correct) or (audit['status'] == 'verified_correct' and not correct):
                count['annotation_audit_conflicts'] += 1
        claims.append({'key': digest(key), 'prediction_id': prediction['id'], 'domain': domain,
                       'audited': audit is not None, 'audit_status': audit['status'] if audit else None,
                       'opportunity_id': target['id'] if target else None})
        if wrong_source:
            count['wrong_source'] += 1
            count['critical_errors'] += 1
        if unsupported:
            count['unsupported'] += 1
        if target and target['truth_status'] == 'unknown':
            count['unknown_truth_claims'] += 1
            # Unknown truth is neither a false nor a true answer. Invalid citations
            # remain separately critical and therefore still block promotion.
            if not audit:
                count['unchecked'] += 1
            elif audit['status'] == 'verified_false':
                count['fp'] += 1
                count['verified_false_extras'] += 1
            elif audit['status'] == 'verified_correct':
                count['verified_correct_extras'] += 1
            else:
                count['unverifiable'] += 1
            continue
        if target and target['truth_status'] == 'known':
            if correct:
                if target['id'] not in recovered:
                    recovered.add(target['id'])
                    count['whole_life_recovered'] += 1
                    if recoverable:
                        count['tp'] += 1
                    else:
                        count['verified_correct_extras'] += 1
                else:
                    count['duplicates'] += 1
                continue
            count['fp'] += 1
            if not subjects_match(subjects, target):
                reversed_direction = target['directed'] and len(subjects) == 2 and subjects[::-1] == target['subjects']
                count['wrong_direction' if reversed_direction else 'wrong_person'] += 1
                if (reversed_direction and target['explicit']) or (domain == 'identity' and target['explicit']):
                    count['critical_errors'] += 1
            elif prediction['predicate'] not in target['tolerance']['predicates']:
                count['wrong_role'] += 1
            elif not period_matches(prediction['period'], target['period'], target['tolerance']['date_days']):
                count['wrong_period'] += 1
            elif not value_matches(prediction, target):
                count['wrong_value'] += 1
        elif wrong_source or unsupported:
            count['fp'] += 1
        elif not audit:
            count['unchecked'] += 1
        elif audit['status'] == 'verified_false':
            count['fp'] += 1
            count['verified_false_extras'] += 1
        elif audit['status'] == 'verified_correct':
            count['verified_correct_extras'] += 1
        else:
            count['unverifiable'] += 1
    for opportunity in opportunities:
        count = rows[opportunity['domain']]
        if opportunity['truth_status'] != 'known':
            continue
        count['known_opportunities'] += 1
        if opportunity['observability'] in ('in_library', 'outside_sample'):
            count['recoverable_opportunities'] += 1
            count['fn'] += opportunity['id'] not in recovered
            count['unresolved'] += opportunity['id'] not in recovered
            count['candidate_top3_recovered'] += opportunity['id'] in top3
    elapsed = run['metrics']['elapsed_seconds']
    return {'library_id': library['id'], 'household_id': library['household_id'],
            'domains': {domain: metrics(count) for domain, count in sorted(rows.items())},
            'alignment': alignment, 'claims': claims, 'runtime': run['metrics'],
            'outcome': run['outcome'], 'publication_revision': run['publication_revision'],
            'useful_findings_per_minute': ratio(sum(count['tp'] for count in rows.values()), elapsed / 60) if elapsed else None}


def aggregate(libraries, rules):
    domains = sorted({domain for library in libraries for domain in library['domains']})
    output = {}
    for domain in domains:
        rows = [library['domains'][domain] for library in libraries if domain in library['domains']]
        output[domain] = {metric: mean(row[metric] for row in rows)
                          for metric in ('precision', 'recall', 'f2', 'whole_life_completeness', 'candidate_top3_recall')}
        output[domain]['libraries'] = len(rows)
        output[domain]['unavailable_denominators'] = {metric: sum(row[metric] is None for row in rows)
                                                     for metric in ('precision', 'recall', 'f2')}
        output[domain]['totals'] = {key: sum(row[key] for row in rows) for key in counters()}
    overall = {}
    for metric in ('precision', 'recall', 'f2'):
        weighted = [(rules['domain_weights'][domain], value[metric])
                    for domain, value in output.items() if value[metric] is not None]
        overall[metric] = (sum(weight * value for weight, value in weighted) / sum(weight for weight, _ in weighted)
                           if weighted else None)
    times = [library['runtime']['elapsed_seconds'] for library in libraries]
    overall['median_runtime_seconds'] = statistics.median(times) if times and all(t is not None for t in times) else None
    overall['critical_errors'] = sum(value['totals']['critical_errors'] for value in output.values())
    overall['unverifiable_rate'] = ratio(sum(value['totals']['unverifiable'] for value in output.values()),
                                        sum(value['totals']['leading_claims'] for value in output.values()))
    return {'domains': output, 'overall': overall}


def score(benchmark, experiment, result):
    by_id = {library['id']: library for library in benchmark['libraries']}
    libraries = [score_library(by_id[run['library_id']], run, benchmark['rules']) for run in result['libraries']]
    return {'schema_version': SCORE, 'benchmark_sha256': digest(benchmark),
            'rules_sha256': digest(benchmark['rules']), 'experiment_sha256': digest(experiment),
            'result_sha256': digest(result), 'configuration_id': experiment['configuration_id'],
            'split': experiment['split'], 'track': experiment['track'], 'data_class': benchmark['data_class'],
            'quality_evidence': 'fictional_engineering_only' if benchmark['data_class'] == 'fictional' else 'unassessed_until_paired_gate',
            'libraries': libraries, **aggregate(libraries, benchmark['rules'])}


def quantile(values, fraction):
    values = sorted(values)
    offset = (len(values) - 1) * fraction
    lower = math.floor(offset)
    upper = math.ceil(offset)
    return values[lower] + (values[upper] - values[lower]) * (offset - lower)


def paired_uncertainty(baseline, candidate, rules):
    left = {library['library_id']: library for library in baseline['libraries']}
    right = {library['library_id']: library for library in candidate['libraries']}
    require(set(left) == set(right), 'Paired comparison needs identical libraries')
    households = defaultdict(list)
    for library_id, library in left.items():
        require(library['household_id'] == right[library_id]['household_id'], 'Household pairing mismatch')
        households[library['household_id']].append(library_id)
    ids = sorted(households)
    require(ids, 'No paired households')
    samples = defaultdict(list)
    rng = random.Random(rules['bootstrap_seed'])
    for _ in range(rules['bootstrap_resamples']):
        drawn = [library_id for household in rng.choices(ids, k=len(ids)) for library_id in households[household]]
        a = aggregate([left[library_id] for library_id in drawn], rules)['overall']
        b = aggregate([right[library_id] for library_id in drawn], rules)['overall']
        for metric in ('precision', 'recall', 'f2'):
            if a[metric] is not None and b[metric] is not None:
                samples[metric].append(b[metric] - a[metric])
        if a['median_runtime_seconds'] and b['median_runtime_seconds'] is not None:
            samples['runtime_reduction'].append(1 - b['median_runtime_seconds'] / a['median_runtime_seconds'])
    return {'seed': rules['bootstrap_seed'], 'resamples': rules['bootstrap_resamples'],
            'independent_households': len(ids), 'confidence': rules['confidence_interval'],
            'intervals': {metric: {'lower': quantile(values, 0.025), 'upper': quantile(values, 0.975),
                                    'available_resamples': len(values)} if values else None
                          for metric in ('precision', 'recall', 'f2', 'runtime_reduction')
                          for values in [samples[metric]]}}


def compare(benchmark, baseline_experiment, candidate_experiment, baseline, candidate, gate):
    rules = benchmark['rules']
    require(gate in ('model', 'system'), 'Unknown promotion gate')
    for key in ('benchmark_sha256', 'rules_sha256', 'split', 'track'):
        require(baseline[key] == candidate[key], 'Paired reports differ in ' + key)
    require(baseline_experiment['baseline_id'] == candidate_experiment['baseline_id'], 'Different baseline lineage')
    for key in ('budget_version', 'comparison_basis', 'track', 'hardware', 'os', 'observation_width'):
        require(baseline_experiment[key] == candidate_experiment[key], 'Unpaired experiment ' + key)
    if gate == 'model':
        require(baseline_experiment['policy_version'] == candidate_experiment['policy_version'],
                'Model substitution must hold reasoning/retrieval policy fixed')
    if baseline_experiment['comparison_basis'] == 'identical_inputs':
        require(baseline_experiment['selected_inputs'] == candidate_experiment['selected_inputs'], 'Fixed inputs differ')
    require(baseline_experiment.get('budget_limits') == candidate_experiment.get('budget_limits'),
            'Concrete total/visual/input allowances differ')
    uncertainty = paired_uncertainty(baseline, candidate, rules)
    blockers = []
    if baseline_experiment['comparison_basis'] == 'equal_total_budget' and not baseline_experiment.get('budget_limits'):
        blockers.append('Equal-budget experiment lacks frozen concrete total/visual allowances')
    if benchmark['data_class'] == 'fictional':
        blockers.append('Fictional fixtures establish mechanics, not real-world quality')
    if baseline['split'] != 'acceptance' or not benchmark.get('freeze'):
        blockers.append('Separate acceptance data and rules frozen on development evidence are required')
    if uncertainty['independent_households'] < rules['minimum_acceptance_households']:
        blockers.append('Fewer than five independent acceptance households')
    domains = sorted(set(baseline['domains']) | set(candidate['domains']))
    for domain in domains:
        a, b = baseline['domains'].get(domain), candidate['domains'].get(domain)
        if not a or not b or min(a['totals']['recoverable_opportunities'], b['totals']['recoverable_opportunities']) < rules['minimum_opportunities_per_domain']:
            blockers.append('Insufficient scorable opportunities: ' + domain)
            continue
        required = ('precision', 'recall') if gate == 'model' else ('f2',)
        if any(a[metric] is None or b[metric] is None for metric in required):
            blockers.append('Unavailable domain denominator: ' + domain)
        if gate == 'model' and any(a[metric] is not None and b[metric] is not None and
                                   b[metric] < a[metric] - rules['model_max_domain_loss'] for metric in required):
            blockers.append('Domain precision/recall regression: ' + domain)
        if gate == 'system':
            if a['f2'] is not None and b['f2'] is not None and b['f2'] < a['f2'] - rules['system_max_domain_f2_loss']:
                blockers.append('Domain F2 regression: ' + domain)
            if domain in ('relationships', 'places', 'dates') and (b['precision'] is None or b['precision'] < rules['system_inferred_precision_floor']):
                blockers.append('Inferred-domain precision below floor: ' + domain)
    a, b = baseline['overall'], candidate['overall']
    # A critical failure already present in both variants is still not release-ready.
    if b['critical_errors']:
        blockers.append('Critical attribution or citation failures remain')
    if any(domain['totals']['annotation_audit_conflicts'] for domain in candidate['domains'].values()):
        blockers.append('Blinded audit conflicts with annotations; adjudication is required')
    if (b['unverifiable_rate'] or 0) > (a['unverifiable_rate'] or 0):
        blockers.append('Unverifiable leading-claim rate increased')
    old_claims = {(library['library_id'], claim['key']) for library in baseline['libraries'] for claim in library['claims']}
    unaudited = [claim['prediction_id'] for library in candidate['libraries'] for claim in library['claims']
                if (library['library_id'], claim['key']) not in old_claims and not claim['audited']]
    if unaudited:
        blockers.append('New leading claims lack blinded audit')
    for library in candidate['libraries']:
        if library['outcome'] != 'complete':
            blockers.append('Incomplete candidate run: ' + library['library_id'])
        if library['runtime']['peak_aggregate_memory_bytes'] is None or library['runtime']['swap_growth_bytes'] is None:
            blockers.append('Missing aggregate memory/swap measurement: ' + library['library_id'])
    # Hardware support includes real packaged/offline/cancellation acceptance, not merely a memory number.
    acceptance = candidate_experiment.get('hardware_acceptance', {})
    if not all(acceptance.get(key) is True for key in ('target_16gb', 'offline', 'packaged', 'cancellation_resume')):
        blockers.append('Target-hardware packaged/offline/cancellation acceptance is incomplete')
    intervals = uncertainty['intervals']
    positive = lambda metric: intervals[metric] is not None and intervals[metric]['available_resamples'] == 10000 and intervals[metric]['lower'] > 0
    delta = {metric: b[metric] - a[metric] if b[metric] is not None and a[metric] is not None else None
             for metric in ('precision', 'recall', 'f2')}
    reduction = 1 - b['median_runtime_seconds'] / a['median_runtime_seconds'] if a['median_runtime_seconds'] and b['median_runtime_seconds'] is not None else None
    route = None
    if gate == 'model':
        if delta['recall'] is not None and delta['precision'] is not None:
            if delta['recall'] >= rules['model_quality_recall_gain'] and delta['precision'] >= 0 and positive('recall'):
                route = 'quality'
            elif reduction is not None and reduction >= rules['model_efficiency_runtime_reduction'] and min(delta['recall'], delta['precision']) >= -rules['model_efficiency_max_overall_loss'] and positive('runtime_reduction'):
                route = 'efficiency'
    elif delta['f2'] is not None and delta['recall'] is not None and delta['f2'] >= rules['system_f2_gain'] and delta['recall'] >= rules['system_recall_gain'] and positive('f2'):
        route = 'system_coverage'
    if route is None:
        blockers.append('Point estimates and paired intervals do not satisfy the frozen benefit rule')
    return {'schema_version': 'atlas-predictive-decision-1', 'gate': gate,
            'decision': 'eligible_for_release_review' if not blockers else 'retain_baseline',
            'empirical_gate': 'passed_for_this_paired_comparison' if not blockers else 'open', 'route': route,
            'release_ready': False,
            'study_requirement': 'Complete all three experiment tracks, both identical-input and equal-budget comparisons, paired ablations, and independent packaged acceptance before the release decision.',
            'exploratory': bool(blockers), 'blockers': sorted(set(blockers)),
            'unaudited_prediction_ids': unaudited, 'deltas': dict(delta, runtime_reduction=reduction),
            'uncertainty': uncertainty, 'rules_sha256': digest(rules),
            'baseline_score_sha256': digest(baseline), 'candidate_score_sha256': digest(candidate)}
