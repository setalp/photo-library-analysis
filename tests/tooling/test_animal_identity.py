import copy
import importlib.util
from pathlib import Path
import unittest

PATH = Path(__file__).resolve().parents[2] / "scripts/evaluation/animal_identity.py"
SPEC = importlib.util.spec_from_file_location("animal_identity", PATH)
animal = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(animal)


def fixture():
    rows = []
    for home in ("fictional-home-a", "fictional-home-b"):
        for role, day, background in (("gallery", "day1", "yard"), ("query", "day2", "room")):
            rows.append({"id": home + role, "identity": "fictional-pet", "household": home,
                         "role": role, "day": day, "background": background, "frame": home + role,
                         "scene": "physical", "detected": True})
    return {"schema": "animal-identity-evaluation-1", "scope": "engineering",
            "development_households": ["fictional-development"],
            "acceptance_households": ["fictional-home-a", "fictional-home-b"],
            "development_manifest": "fictional-dev", "acceptance_manifest": "fictional-accept",
            "generation": "a" * 64, "policy_fingerprint": "b" * 64, "frozen_merge_cosine": .99,
            "occurrences": rows, "groups": [{"id": "group-a", "members": [r["id"] for r in rows[:2]]}, {"id": "group-b", "members": [r["id"] for r in rows[2:]]}]}


class AnimalEvaluationTests(unittest.TestCase):
    def test_decision_receipt_binds_model_and_all_matching_thresholds(self):
        policy = {"generation": "fixture-generation", "dimensions": 2, "merge_cosine": .99, "uncertain_cosine": .8, "duplicate_box_iou": .95}
        fingerprint = animal.decision_fingerprint(policy)
        self.assertEqual(fingerprint, "4195943c2acf2681b2a6c19456eef20f215c2fa4f315bad300181e38d6ee4018")
        for field, value in (("generation", "different"), ("dimensions", 3), ("merge_cosine", .9), ("uncertain_cosine", .7), ("duplicate_box_iou", .8)):
            changed = dict(policy, **{field: value})
            self.assertNotEqual(fingerprint, animal.decision_fingerprint(changed))

    def test_engineering_perfection_is_not_empirical_acceptance(self):
        result = animal.evaluate(fixture())
        self.assertEqual(result["pairwise_merge_precision"], 1)
        self.assertEqual(result["accepted_cross_day_attachment_recall"], 1)
        self.assertFalse(result["passed"])

    def test_zero_links_have_null_precision_and_fail(self):
        data = fixture()
        data["scope"] = "household_held_out"
        data["groups"] = []
        result = animal.evaluate(data)
        self.assertIsNone(result["pairwise_merge_precision"])
        self.assertEqual(result["accepted_cross_day_attachment_recall"], 0)
        self.assertFalse(result["passed"])

    def test_detector_misses_count_in_cross_day_recall(self):
        data = fixture()
        data["occurrences"][1]["detected"] = False
        data["groups"][0]["members"].pop()
        result = animal.evaluate(data)
        self.assertEqual(result["detection_misses"], 1)
        self.assertEqual(result["accepted_cross_day_attachment_recall"], .5)

    def test_same_frame_different_animal_and_poster_fail(self):
        data = fixture()
        data["scope"] = "household_held_out"
        data["occurrences"][1]["identity"] = "different-pet"
        data["occurrences"][1]["frame"] = data["occurrences"][0]["frame"]
        self.assertEqual(animal.evaluate(data)["constraint_violations"], 1)
        data["occurrences"][1]["scene"] = "depicted"
        result = animal.evaluate(data)
        self.assertEqual(result["constraint_violations"], 1)
        self.assertFalse(result["passed"])

    def test_background_and_split_leakage_fail(self):
        data = fixture()
        data["occurrences"][1]["scene"] = "background"
        self.assertEqual(animal.evaluate(data)["background_false_links"], 1)
        data = fixture()
        data["development_households"].append("fictional-home-a")
        with self.assertRaises(ValueError):
            animal.evaluate(data)

    def test_households_have_equal_weight_and_intervals_are_repeatable(self):
        data = fixture()
        data["groups"] = data["groups"][:1]
        result = animal.evaluate(data)
        self.assertEqual(result["accepted_cross_day_attachment_recall"], .5)
        self.assertEqual(result, animal.evaluate(copy.deepcopy(data)))


if __name__ == "__main__":
    unittest.main()
