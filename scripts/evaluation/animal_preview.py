#!/usr/bin/env python3
"""Read-only, bounded replay of saved animal preview vectors; no model inference.

Reports aggregate engineering behavior only. Explicit user merges supply positive
pairs; every other pair remains unverified, never a negative identity label.
Keep reports under ignored local storage. Images, vectors, names and source IDs
are never included in the output.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path
import sqlite3


def overlap(a, b):
    intersection = max(0, min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0])) * max(0, min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1]))
    return intersection / (a[2] * a[3] + b[2] * b[3] - intersection)


def diagnose(rows, review, policy):
    if not policy or len(rows) > 512 or not 0 < policy['dimensions'] <= 8192:
        raise ValueError('Missing policy or oversized saved preview')
    rows = sorted(rows, key=lambda r: r['observation_id'])
    if len({r['observation_id'] for r in rows}) != len(rows):
        raise ValueError('Duplicate saved observation')
    for row in rows:
        if row['generation'] != policy['generation'] or len(row['vector']) != policy['dimensions'] or not all(math.isfinite(x) for x in row['vector']) or sum(x*x for x in row['vector']) <= 1e-12:
            raise ValueError('Mismatched or invalid saved vector')
    positives = [set(g['members']) for g in review['groups'] if g.get('identity_assertion')]
    scores = {}
    for i, a in enumerate(rows):
        for j, b in enumerate(rows[i+1:], i+1):
            if a['species'] != b['species'] or (a['source_id'] == b['source_id'] and overlap(a['box_normalized'], b['box_normalized']) < policy['duplicate_box_iou']):
                continue
            scores[i, j] = sum(x*y for x, y in zip(a['vector'], b['vector'])) / math.sqrt(sum(x*x for x in a['vector']) * sum(x*x for x in b['vector']))
    trials = []
    for name, threshold in [('physical_policy_threshold', policy['merge_cosine']), ('preview_candidate_threshold', policy['uncertain_cosine'])]:
        groups = [{i} for i in range(len(rows))]
        for (i, j), _ in sorted(scores.items(), key=lambda item: (-item[1], item[0])):
            if scores[i, j] < threshold:
                continue
            left, right = next(g for g in groups if i in g), next(g for g in groups if j in g)
            if left is right:
                continue
            if all(scores.get(tuple(sorted((a, b))), -2) >= threshold for a in left for b in right):
                left.update(right)
                groups.remove(right)
        joined = [(i, j) for group in groups for i in group for j in group if i < j]
        confirmed = sum(any(rows[i]['observation_id'] in group and rows[j]['observation_id'] in group for group in positives) for i, j in joined)
        trials.append({'policy': name, 'threshold': threshold, 'groups_including_unembedded': len(groups) + len(review['observations']) - len(rows), 'non_singleton_groups': sum(len(g) > 1 for g in groups), 'max_group_size': max(map(len, groups), default=0), 'joined_pairs': len(joined), 'explicitly_confirmed_joined_pairs': confirmed, 'unverified_joined_pairs': len(joined) - confirmed, 'embedded_group_size_histogram': dict(Counter(map(len, groups)))})
    return {'schema_version': 'animal-preview-diagnostic-1', 'scope': 'saved-vector engineering replay; unmerged pairs are not negatives; no accuracy estimate', 'generation': policy['generation'], 'embedding_count': len(rows), 'detection_count': len(review['observations']), 'compatible_cosine_max': max(scores.values(), default=None), 'trials': trials}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--database', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    with sqlite3.connect(args.database.resolve().as_uri() + '?mode=ro', uri=True, timeout=5) as db:
        db.execute('PRAGMA query_only=ON')
        db.execute('BEGIN')
        def read(key):
            row = db.execute('SELECT value FROM state WHERE key=?', (key,)).fetchone()
            if row is None:
                raise ValueError('Required saved preview state is unavailable')
            return json.loads(row[0])
        result = diagnose(read('animal_review_appearances_v1'), read('animal-review-state-1'), read('animal_prepared_configuration_v1')['policy'])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2, allow_nan=False) + '\n')
    print(json.dumps(result))


if __name__ == '__main__':
    main()
