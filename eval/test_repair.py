"""Fast checks for the paired grading and regression criteria."""

import json
import unittest
from pathlib import Path

from repair import judge, summarize


def row(name, a, b):
    return {"task": name, "stock": {"resolved": a}, "memento": {"resolved": b}}


def outcome(fix, kept="passed", errors=None):
    return {
        "outcomes": {"fix": fix, "existing": kept},
        "exit_code": int(fix == "failed"),
        "errors": errors or [],
        "changed": [],
    }


class QualityGate(unittest.TestCase):
    def test_losses_cannot_be_offset(self):
        result = summarize([row("a", True, False), row("b", False, True)])
        self.assertFalse(result["no_observed_regression"])
        self.assertEqual((result["lost"], result["gained"]), (["a"], ["b"]))
        self.assertFalse(summarize([row("a", False, False)])["no_observed_regression"])
        self.assertTrue(summarize([row("a", True, True)])["no_observed_regression"])

    def test_unique_cases(self):
        for rows in ([], [row("a", True, True)] * 2):
            with self.assertRaises(ValueError):
                summarize(rows)

    def test_missing_skipped_and_new_xfails_are_failures(self):
        case = {
            "instance_id": "example",
            "fail_to_pass": ["fix"],
            "pass_to_pass": ["existing"],
        }
        arms = {"base": outcome("failed"), "reference": outcome("passed")}
        for kept in (None, "xfail", "skipped", "failed"):
            score = judge(case, dict(**arms, stock=outcome("passed", kept)))
            self.assertFalse(score["stock"]["resolved"])
        for report in arms.values():
            report["outcomes"]["existing"] = "xfail"
        score = judge(case, dict(**arms, stock=outcome("passed", "xfail")))
        self.assertTrue(score["stock"]["resolved"])
        with self.assertRaises(ValueError):
            judge(case, {"base": outcome("passed"), "reference": outcome("passed")})
        with self.assertRaises(ValueError):
            judge(case, {"base": outcome("failed"), "reference": outcome("failed")})

    def test_no_lost_fresh_solves_and_complete_retest(self):
        root = Path(__file__).parent
        fresh = json.loads((root / "repair-fresh.json").read_text())
        self.assertTrue(summarize(fresh["cases"])["no_observed_regression"])
        isolated = json.loads((root / "repair-isolated.json").read_text())
        retest = json.loads((root / "repair-retest.json").read_text())
        self.assertEqual(isolated["summary"]["lost"], [retest["task"]])
        original = next(r for r in isolated["cases"] if r["task"] == retest["task"])
        for field in ["base", "prompt_sha256", "fail_to_pass", "pass_to_pass"]:
            self.assertEqual(original[field], retest[field])
        self.assertNotEqual(original["hint_sha256"], retest["hint_sha256"])
        self.assertEqual([run["repeat"] for run in retest["trials"]], [1, 2, 3])
        for run in retest["trials"]:
            self.assertTrue(run["reference"]["resolved"])
            self.assertFalse(run["unmodified"]["resolved"])
            self.assertFalse(
                run["stock"]["resolved"] and not run["memento"]["resolved"]
            )

    def test_published_pairs(self):
        root = Path(__file__).parent
        for name in ["initial", "batched", "isolated", "fresh"]:
            doc = json.loads((root / f"repair-{name}.json").read_text())
            self.assertEqual(summarize(doc["cases"]), doc["summary"])
            self.assertEqual(len(doc["cases"]), 10)
            for r in doc["cases"]:
                self.assertFalse(r["unmodified"]["resolved"])
                self.assertTrue(r["reference"]["resolved"])


if __name__ == "__main__":
    unittest.main()
