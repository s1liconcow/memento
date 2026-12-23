"""Recompute the published search comparisons without launching a server."""

import json
import math
import random
import statistics
import unittest
from pathlib import Path

import scale_pair


class ScaleReport(unittest.TestCase):
    def test_paired_search(self):
        report = json.loads(Path(__file__).with_name("scale-paired.json").read_text())
        comparisons = report["comparisons"]
        self.assertEqual(report["workload"]["topic_cycle"], list(scale_pair.TOPICS))
        self.assertEqual(
            {c["ordered_replies_sha256"] for c in comparisons.values()},
            {"fa75b0ff03a1248400facb0d13d3d46d6591f0df2150e2bf2c1b0924cd152ad4"},
        )
        for name, a, b in (
            ("first", "base", "r1"),
            ("confirmed", "r1", "final"),
            ("verified", "base", "final"),
        ):
            with self.subTest(comparison=name):
                run = comparisons[name]
                self.assertEqual((run["A"], run["B"]), (a, b))
                seed = run["schedule_seed"]
                rng = random.Random(seed)
                seeds = rng.sample(range(1, 2**31), 12)
                order = ["AB", "BA"] * 6
                rng.shuffle(order)
                trials = run["samples_ms"]
                self.assertEqual([p["seed"] for p in trials], seeds)
                self.assertEqual([p["order"] for p in trials], order)
                for pair in trials:
                    for arm in ("A", "B"):
                        self.assertEqual(len(pair[arm]), scale_pair.REQUESTS)
                        self.assertTrue(all(math.isfinite(x) and x > 0 for x in pair[arm]))
                for label, window in (
                    ("all", slice(None)),
                    ("first_four", slice(4)),
                    ("repeats", slice(4, None)),
                ):
                    expected = run["summary"][label]
                    medians = [
                        [statistics.median(t[arm][window]) for t in trials]
                        for arm in ("A", "B")
                    ]
                    for series, published in zip(medians, expected["geomean_ms"]):
                        self.assertAlmostEqual(statistics.geometric_mean(series), published, places=5)
                    ratios = [math.log(x / y) for x, y in zip(*medians)]
                    self.assertEqual(sum(r > 0 for r in ratios), expected["wins"])
                    self.assertAlmostEqual(
                        -100 * math.expm1(-statistics.mean(ratios)), expected["reduction_pct"], places=4
                    )
                    # Reuse Ensemble's resampling schedule, expressed as latency reductions.
                    rng = random.Random(f"interval-{seed}")
                    draws = sorted(
                        sum(rng.choices(ratios, k=len(ratios))) / len(ratios) for _ in range(10000)
                    )
                    for index, published in zip((249, 9749), expected["ci95_pct"]):
                        self.assertAlmostEqual(-100 * math.expm1(-draws[index]), published, places=4)
                    if label == "all":
                        self.assertGreater(expected["ci95_pct"][0], 25)


if __name__ == "__main__":
    unittest.main()
