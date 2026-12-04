import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('batching', Path(__file__).parents[1] / 'native/check_batching.py')
batching = importlib.util.module_from_spec(spec)
spec.loader.exec_module(batching)


class BatchingAcceptanceChecks(unittest.TestCase):
    def test_mismatch_and_missing_trace_cannot_pass(self):
        request = {'id': 'one'}
        single = {'id': 'one', 'body': {'color': 'red'}, 'input_tokens': 10, 'token_ids': [1, 2]}
        batch = {'results': [dict(single)], 'max_active_width': 1}
        batching.compare([single], batch, [request])
        batch['results'][0]['token_ids'] = [1, 3]
        with self.assertRaisesRegex(RuntimeError, 'token mismatch'):
            batching.compare([single], batch, [request])
        single.pop('token_ids')
        with self.assertRaisesRegex(RuntimeError, 'Missing token trace'):
            batching.compare([single], batch, [request])

    def test_passing_outputs_without_exercising_batching_are_rejected(self):
        row = {'id': 'one', 'body': {}, 'input_tokens': 10, 'token_ids': [1]}
        batch = {'results': [row], 'max_active_width': 1}
        for condition in ('removal', 'alignment', 'separate'):
            with self.subTest(condition=condition), self.assertRaises(RuntimeError):
                batching.compare([row], batch, [{'id': 'one'}], **{condition: True})

    def test_window_fixture_requires_measured_wrap_and_wrapped_removal(self):
        row = {'id': 'one', 'body': {}, 'input_tokens': 8, 'token_ids': [1, 2, 3, 4]}
        batch = {'results': [row], 'max_active_width': 1, 'row_removals': 1}
        with self.assertRaisesRegex(RuntimeError, 'physically wrapped'):
            batching.compare([row], batch, [{'id': 'one'}], window=10)
        batch['wrapped_row_removals'] = 1
        batching.compare([row], batch, [{'id': 'one'}], window=10)
        with self.assertRaisesRegex(RuntimeError, 'did not cross'):
            batching.compare([row], batch, [{'id': 'one'}], window=20)

    def test_image_fixture_requires_distinct_independent_outputs_and_batch_parity(self):
        singles = [{'id': str(index), 'body': {'word': 'APPLE'}, 'input_tokens': 20,
                    'token_ids': [1, 2]} for index in range(2)]
        requests = [{'id': str(index)} for index in range(2)]
        batch = {'results': [dict(row) for row in singles], 'max_active_width': 2}
        with self.assertRaisesRegex(RuntimeError, 'distinct independent'):
            batching.compare(singles, batch, requests, distinct=True)
        singles[1] = dict(singles[1], token_ids=[1, 3])
        batch['results'] = [dict(row) for row in singles]
        with self.assertRaisesRegex(RuntimeError, 'distinct independent structured outputs'):
            batching.compare(singles, batch, requests, distinct=True)
        singles[1] = dict(singles[1], body={'word': 'TRAIN'}, token_ids=[1, 3])
        batch['results'] = [dict(row) for row in singles]
        batching.compare(singles, batch, requests, distinct=True)
        batch['results'][1]['token_ids'] = [1, 2]
        with self.assertRaisesRegex(RuntimeError, 'token mismatch'):
            batching.compare(singles, batch, requests, distinct=True)


if __name__ == '__main__':
    unittest.main()
