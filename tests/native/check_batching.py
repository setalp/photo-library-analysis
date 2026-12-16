#!/usr/bin/env python3
"""Compare single and batched greedy decoding on fictional inputs and pinned weights."""
import argparse
import copy
import json
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[2]


def require(value, message):
    if not value:
        raise RuntimeError(message)


class Worker:
    def __init__(self, executable, model, timeout):
        self.timeout = timeout
        self.messages = queue.Queue()
        self.errors = tempfile.TemporaryFile(mode='w+')
        self.process = subprocess.Popen([str(executable), '--model', str(model)],
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=self.errors, text=True)
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        for line in self.process.stdout:
            self.messages.put(line)
        self.messages.put(None)

    def response(self):
        try:
            line = self.messages.get(timeout=self.timeout)
        except queue.Empty as error:
            raise RuntimeError('Native batching check timed out') from error
        if line is None:
            self.errors.seek(0)
            raise RuntimeError('Worker exited: ' + self.errors.read()[-4000:])
        value = json.loads(line)
        require(not value.get('error'), 'Worker error: ' + str(value.get('error')))
        return value

    def call(self, request):
        self.process.stdin.write(json.dumps(request) + '\n')
        self.process.stdin.flush()
        return self.response()

    def close(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        self.reader.join(timeout=5)
        self.process.stdin.close()
        self.process.stdout.close()
        self.errors.close()


def request(name, color, long=False):
    properties = {'color': {'type': 'string', 'enum': ['red', 'green', 'blue']}}
    if long:
        properties['explanation'] = {'type': 'string', 'enum': [
            'The fictional card names one color and contains no other relevant information.',
            'The supplied card explicitly identifies its color without any additional interpretation.',
        ]}
    schema = {'type': 'object', 'additionalProperties': False,
              'properties': properties, 'required': list(properties)}
    return {'id': name, 'prompt': 'Read this fictional card and return its color. Card: ' + color + '.',
            'schema': json.dumps(schema), 'max_tokens': 128, 'trace_tokens': True}


def align(worker, requests, minimum=0, offsets=None):
    """Use measured tokens so test coverage does not depend on a guessed tokenizer."""
    requests = copy.deepcopy(requests)
    offsets = offsets or [0] * len(requests)
    target = minimum
    for _ in range(16):
        rows = worker.call({'measure': requests})['measurements']
        require(len(rows) == len(requests), 'Missing token measurement')
        counts = []
        for wanted, row in zip(requests, rows):
            require(row.get('id') == wanted['id'] and type(row.get('input_tokens')) is int,
                    'Invalid token measurement: ' + str(row))
            counts.append(row['input_tokens'])
        target = max(target, max(n - offset for n, offset in zip(counts, offsets)))
        if all(n == target + offset for n, offset in zip(counts, offsets)):
            return requests
        for item, count, offset in zip(requests, counts, offsets):
            item['prompt'] += ' neutral' * (target + offset - count)
    raise RuntimeError('Could not construct the measured prompt-length fixture')


def compare(singles, batch, requests, *, tokens=True, removal=False, alignment=False, separate=False, window=None, distinct=False):
    results = batch.get('results', [])
    require(len(results) == len(requests), 'Missing batch response')
    for single, result, wanted in zip(singles, results, requests):
        require(single.get('id') == result.get('id') == wanted['id'], 'Responses reordered or misidentified')
        require(not single.get('error') and not result.get('error'), 'Decode failed: ' + str(result))
        require(isinstance(single.get('token_ids'), list) and bool(single['token_ids']), 'Missing token trace')
        # Fast-forward reads forced tokens in one pass alone but one per step in
        # a batch; the JSON is the same, its tokenization can differ.
        require(not tokens or single['token_ids'] == result.get('token_ids'),
                'Single/batch token mismatch: ' + wanted['id'])
        require(single.get('body') == result.get('body') and isinstance(result.get('body'), dict),
                'Single/batch structured output mismatch: ' + wanted['id'])
        require(single.get('input_tokens') == result.get('input_tokens'), 'Prompt changed between executions')
    if distinct:
        require(len(singles) >= 2 and len({tuple(row['token_ids']) for row in singles}) == len(singles),
                'Image fixtures did not produce distinct independent token traces')
        require(len({json.dumps(row['body'], sort_keys=True, separators=(',', ':'))
                     for row in singles}) == len(singles),
                'Image fixtures did not produce distinct independent structured outputs')
    if separate:
        require(batch.get('max_active_width') == 1 and batch.get('alignment_tokens', 0) > 0,
                'Distant prompts did not decode the earlier row alone')
    else:
        require(batch.get('max_active_width') == len(requests), 'Test never exercised a merged batch')
    if removal:
        require(batch.get('row_removals', 0) > 0, 'Test never removed a completed row')
    if alignment:
        require(batch.get('alignment_tokens', 0) > 0, 'Test never aligned different prompt lengths')
    if window is not None:
        require(all(r['input_tokens'] < window < r['input_tokens'] + len(r['token_ids']) for r in singles),
                'Measured requests did not cross the sliding-window boundary')
        require(batch.get('wrapped_row_removals', 0) > 0, 'No row was removed from a physically wrapped cache')


def image_requests(directory):
    """Identical text inputs; only the fictional image distinguishes each request."""
    from make_fixture import render
    schema = {'type': 'object', 'additionalProperties': False,
              'properties': {'word': {'type': 'string', 'enum': ['APPLE', 'TRAIN']}},
              'required': ['word']}
    requests = []
    for index, word in enumerate(('APPLE', 'TRAIN')):
        name = str(index)
        render(directory, name, f'''
            <rect width="1100" height="750" fill="white"/>
            <text x="550" y="430" text-anchor="middle" font-family="Helvetica"
                  font-size="180" font-weight="bold" fill="black">{word}</text>''')
        requests.append({'id': name, 'prompt': 'Read the large printed word in this image. '
                         'Return compact JSON with no whitespace outside strings.',
                         'image': str(directory / (name + '.png')), 'schema': json.dumps(schema),
                         'max_tokens': 128, 'trace_tokens': True})
    return requests


SHARED = ('These fictional instructions are shared by every request in this check. '
          'Read the request-specific text that follows them and answer with compact JSON. '
          + ' '.join(f'Rule {n}: answer only from the supplied fictional text.' for n in range(40)))


def prefix_requests(directory):
    """Shared instructions first; the image and card text are request-specific."""
    rows = image_requests(directory)
    for row in rows:
        row['prefix'] = SHARED
    texts = [dict(request(f'text-{i}', color), prefix=SHARED) for i, color in enumerate(['red', 'green'])]
    return rows + texts


def check_prefix_and_fast_forward(worker, directory):
    """Cached prefixes and grammar fast-forward against full prefill and one-token steps."""
    cases = []
    for item in prefix_requests(directory):
        exact = worker.call(dict(item, prefix_cache=False, fast_forward=False))
        # Text-only prompts are discovered from repeats; images mark their boundary.
        cached = [worker.call(item) for _ in range(3)]
        require(exact.get('prefix_cache') == 'none', 'Reference request reused a prefix')
        require(cached[-1].get('prefix_cache') == 'hit' and cached[-1].get('prefix_tokens', 0) >= 256,
                'Shared prefix was not reused: ' + str(cached[-1].get('prefix_cache')))
        require(all(row.get('body') == exact.get('body') for row in cached),
                'Prefix cache or fast-forward changed the structured output: ' + item['id'])
        require(all(row.get('input_tokens') == exact.get('input_tokens') for row in cached),
                'Prompt changed between executions')
        slow = worker.call(dict(item, fast_forward=False))
        require(slow.get('token_ids') == exact.get('token_ids'),
                'Prefix cache changed greedy tokens: ' + item['id'])
        require(cached[-1].get('forced_tokens', 0) > 0, 'Grammar fast-forward never fed forced tokens')
        cases.append({'id': item['id'], 'input_tokens': exact['input_tokens'],
                      'prefix_tokens': cached[-1]['prefix_tokens'],
                      'forced_tokens': cached[-1]['forced_tokens'],
                      'same_tokens_with_fast_forward': cached[-1].get('token_ids') == exact.get('token_ids'),
                      'seconds_exact': exact.get('seconds'), 'seconds_cached': cached[-1].get('seconds'),
                      'prefill_exact': exact.get('prefill_seconds'),
                      'prefill_cached': cached[-1].get('prefill_seconds')})
    return cases


def check(executable, model=None, timeout=600):
    cache = subprocess.run([str(executable), '--self-test-cache'], capture_output=True,
                           text=True, check=True, timeout=60)
    cache = json.loads(cache.stdout)
    require(cache.get('passed') is True and cache.get('cache_cases', 0) >= 7, 'Incomplete cache checks')
    if model is None:
        return {'passed': True, 'scope': 'CPU cache mechanics only; no model decoding', 'cache': cache}
    config = json.loads((model / 'config.json').read_text())
    text_config = config.get('text_config', config)
    window = text_config.get('sliding_window')
    require(type(window) is int and 16 < window < 7800, 'Unknown model sliding-window configuration')
    images = tempfile.TemporaryDirectory(prefix='atlas-batch-images-')
    worker = Worker(executable, model, timeout)
    cases = []
    try:
        ready = worker.response()
        require(ready.get('ready') == 'atlas-guided-v3', 'Unexpected worker protocol')
        require(ready.get('prompt_prefix') is True and ready.get('grammar_fast_forward') is True,
                'Worker lacks prefix caching or grammar fast-forward')
        print('Checking prefix cache and grammar fast-forward', file=sys.stderr, flush=True)
        prefix_cases = check_prefix_and_fast_forward(worker, Path(images.name))
        mixed = [request('short', 'red'), request('long', 'blue', long=True)]
        fixtures = [
            ('equal-length-four-rows', align(worker, [request(str(i), c) for i, c in enumerate(['red', 'blue', 'green', 'red'])]), {}),
            ('alignment-and-early-completion', align(worker, mixed, offsets=[0, 2]), {'removal': True, 'alignment': True}),
            ('sliding-window-wrap', align(worker, mixed, minimum=window - 4), {'removal': True, 'window': window}),
        ]
        distant = copy.deepcopy(fixtures[1][1])
        distant[1]['prompt'] += ' neutral' * 96
        fixtures.append(('separate-decode-groups', distant, {'separate': True}))
        photos = image_requests(Path(images.name))
        fixtures.append(('image-prefill', align(worker, photos), {'distinct': True}))
        for name, requests, expectations in fixtures:
            print('Checking native decoding: ' + name, file=sys.stderr, flush=True)
            exact = [dict(item, fast_forward=False) for item in requests]
            singles = [worker.call(item) for item in exact]
            batch = worker.call({'batch': exact})
            compare(singles, batch, exact, **expectations)
            forwarded = [worker.call(item) for item in requests]
            compare(forwarded, worker.call({'batch': requests}), requests, tokens=False,
                    **{k: v for k, v in expectations.items() if k in ('distinct', 'separate')})
            cases.append({'name': name, 'input_tokens': [r['input_tokens'] for r in singles],
                          'output_tokens': [r['output_tokens'] for r in singles],
                          'row_removals': batch.get('row_removals'),
                          'wrapped_row_removals': batch.get('wrapped_row_removals'),
                          'alignment_tokens': batch.get('alignment_tokens'),
                          **({'independent_outputs': [r['body'] for r in singles]}
                             if name == 'image-prefill' else {})})
    finally:
        worker.close()
        images.cleanup()
    return {'passed': True, 'scope': 'Pinned-model greedy token parity and cache mechanics',
            'cache': cache, 'cases': cases, 'prefix_cases': prefix_cases}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--worker', type=Path, required=True)
    parser.add_argument('--model', type=Path)
    parser.add_argument('--cache-only', action='store_true')
    parser.add_argument('--timeout', type=int, default=600)
    args = parser.parse_args()
    require(args.timeout > 0, 'Timeout must be positive')
    require(args.cache_only != (args.model is not None), 'Choose --cache-only or --model')
    if args.model:
        from check_release import verify_model
        verify_model(args.model, json.loads((ROOT / 'contracts/development-model.json').read_text()))
    print(json.dumps(check(args.worker.resolve(), args.model, args.timeout), indent=2))


if __name__ == '__main__':
    main()
