import copy
import importlib.util
from pathlib import Path
import unittest

PATH = Path(__file__).resolve().parents[2] / 'scripts/evaluation/animal_preview.py'
SPEC = importlib.util.spec_from_file_location('animal_preview', PATH)
preview = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(preview)


class AnimalPreviewTests(unittest.TestCase):
    def fixture(self):
        rows = [dict(observation_id=name, source_id=name, species='dog', generation='fixture', box_normalized=[0, 0, .4, .4], vector=vector) for name, vector in [('a', [1, 0]), ('b', [.8, .6])]]
        review = {'observations': ['a', 'b', 'missing'], 'groups': [{'members': ['a', 'b'], 'identity_assertion': 'fictional-explicit-merge'}]}
        policy = dict(generation='fixture', dimensions=2, merge_cosine=.85, uncertain_cosine=.75, duplicate_box_iou=.8)
        return rows, review, policy

    def test_replay_counts_positive_and_missing_embeddings_without_accuracy_claim(self):
        result = preview.diagnose(*self.fixture())
        self.assertEqual([t['groups_including_unembedded'] for t in result['trials']], [3, 2])
        self.assertEqual(result['trials'][1]['explicitly_confirmed_joined_pairs'], 1)
        self.assertNotIn('precision', result)
        self.assertNotIn('recall', result)

    def test_unmerged_pair_is_unverified_not_a_negative(self):
        rows, review, policy = self.fixture()
        review['groups'][0]['identity_assertion'] = None
        result = preview.diagnose(rows, review, policy)
        self.assertEqual(result['trials'][1]['unverified_joined_pairs'], 1)
        self.assertEqual(result['trials'][1]['explicitly_confirmed_joined_pairs'], 0)

    def test_constraints_and_generation_checks_fail_closed(self):
        rows, review, policy = self.fixture()
        same = copy.deepcopy(rows)
        same[1]['source_id'] = 'a'
        same[1]['box_normalized'] = [.6, .6, .4, .4]
        self.assertEqual(preview.diagnose(same, review, policy)['trials'][1]['joined_pairs'], 0)
        rows[1]['generation'] = 'other'
        with self.assertRaises(ValueError):
            preview.diagnose(rows, review, policy)


if __name__ == '__main__':
    unittest.main()
