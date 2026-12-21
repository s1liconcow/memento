"""Audit the archived pilot without running third-party tests or calling a model."""

import copy
import unittest
from pathlib import Path

from pilot60 import REPORT, audit, load, statistics, upper_loss


class PilotTests(unittest.TestCase):
    def test_published(self):
        report = load(REPORT)
        audit(report)
        rows = report["cases"]
        self.assertEqual(len({c["key"] for c in rows}), 60)
        old = {
            r["task"]
            for name in ("development", "holdout", "repair-fresh")
            for r in load(Path(__file__).parent / (name + ".json"))["cases"]
        }
        self.assertFalse(old.intersection(r["task"] for r in rows))
        self.assertEqual(sum(r["pass_to_pass"] + r["fail_to_pass"] for r in rows), 7037)
        self.assertEqual(sum(r["hint_tokens"] for r in rows), 79999)
        s = report["summary"]["overall"]
        self.assertEqual(
            (s["stock"], s["memento"], s["both"], s["neither"]), (45, 47, 42, 10)
        )
        self.assertEqual((len(s["gained"]), len(s["lost"])), (5, 3))
        self.assertAlmostEqual(s["mcnemar_p"], 186 / 256)
        self.assertEqual(s["paired_ci95"], [-3 / 60, 8 / 60])
        self.assertAlmostEqual(s["loss_upper95"], 0.12418721)
        self.assertFalse(s["no_observed_regression"])
        self.assertFalse(s["loss_below_5pct"])
        strict = report["summary"]["all_out_of_scope_edits_fail"]
        self.assertEqual((strict["stock"], strict["memento"]), (44, 46))

    def test_changed_archive(self):
        report = copy.deepcopy(load(REPORT))
        report["cases"][0]["stock"]["resolved"] = True
        with self.assertRaises(ValueError):
            audit(report)

    def test_small_samples(self):
        self.assertAlmostEqual(upper_loss(10, 0), 1 - 0.05**0.1)
        self.assertLess(upper_loss(60, 0), 0.05)
        self.assertEqual(upper_loss(60, 60), 1)
        same = {
            "repo": "r",
            "task": "q",
            "stock": {"resolved": True},
            "memento": {"resolved": True},
        }
        self.assertEqual(statistics([same])["mcnemar_p"], 1)
        self.assertFalse(statistics([same])["loss_below_5pct"])
        other = {**same, "task": "p", "memento": {"resolved": False}}
        self.assertEqual(statistics([same, other])["paired_ci95"], [-1, 0])

    def test_spannercg_same_tree(self):
        root = Path(__file__).parent
        timing = load(root / "indexer.json")
        calls = load(root / "targets.json")
        self.assertEqual(set(timing["trials"]), {"rust", "spannercg"})
        for tool, runs in timing["trials"].items():
            self.assertEqual(len(runs), 5)
            for trial in runs:
                self.assertEqual(trial["tree"], calls["tree"])
            for step, value in timing["median"][tool].items():
                self.assertEqual(value, sorted(r[step] for r in runs)[2])
        for key, p in calls["profiles"].items():
            self.assertAlmostEqual(
                p["precision"], p["correct"] / p["proposed"], msg=key
            )
            self.assertAlmostEqual(
                p["recall"], p["correct"] / calls["eligible"], msg=key
            )


if __name__ == "__main__":
    unittest.main()
