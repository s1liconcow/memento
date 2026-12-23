import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "examples"))
import answer_review
import locomo
import locomo_blind
import locomo_review
from evidence import anchors, focus, ground_drafts
from grounding import (
    checklist,
    merge_reviews,
    multiple,
    parse_reviews,
    render,
    retain,
    select,
    starting_sources,
)


def messages(*turns):
    return {
        uid: (stamp, {"speaker": speaker, "text": text, "blip_caption": caption})
        for uid, stamp, speaker, text, caption in turns
    }


class GroundingTest(unittest.TestCase):
    def test_answer_details_and_speaker_break_broad_topic_ties(self):
        data = messages(
            (
                "broad",
                "4 Apr 2024",
                "Nora",
                "Our garden has grown a lot this year.",
                "",
            ),
            (
                "wrong",
                "5 Apr 2024",
                "Luis",
                "I planted basil and chives in the garden.",
                "",
            ),
            (
                "direct",
                "6 Apr 2024",
                "Nora",
                "I planted basil and chives in the garden.",
                "",
            ),
        )
        ranked = select(
            "What did Nora plant in the garden?",
            "Basil and chives.",
            data,
            ["broad", "wrong"],
            ["wrong", "direct"],
            1,
        )
        self.assertEqual(ranked, ["direct"])

    def test_match_relative_event_to_the_dated_statement(self):
        data = messages(
            ("late", "12 May 2024", "Nora", "I adopted a kitten recently.", ""),
            ("dated", "10 May 2024", "Nora", "I adopted a kitten yesterday!", ""),
            ("unrelated", "9 May 2024", "Nora", "The football match was great.", ""),
        )
        ranked = select(
            "When did Nora adopt a kitten?",
            "On 9 May 2024.",
            data,
            ["late", "dated"],
            ["unrelated", "late", "dated"],
            1,
        )
        self.assertEqual(ranked, ["dated"])

    def test_diversity_preserves_distinct_items_from_a_list(self):
        data = messages(
            ("basil", "4 Apr 2024", "Nora", "I planted basil in the garden.", ""),
            ("repeat", "4 Apr 2024", "Nora", "I planted basil in the garden.", ""),
            ("mint", "8 Apr 2024", "Nora", "I planted mint in the garden.", ""),
        )
        ranked = select(
            "What did Nora plant in the garden?",
            "Basil and mint.",
            data,
            ["basil", "repeat", "mint"],
            ["basil", "repeat", "mint"],
            2,
        )
        self.assertEqual(set(ranked), {"basil", "mint"})

    def test_caption_can_ground_specific_visual_fact(self):
        data = messages(
            (
                "direct",
                "4 Apr 2024",
                "Nora",
                "I found this while walking.",
                "red feather on snow",
            ),
            ("broad", "8 Apr 2024", "Nora", "I like walking in winter.", ""),
        )
        ranked = select(
            "What did Nora find while walking?",
            "A red feather.",
            data,
            ["broad", "direct"],
            ["missing", "direct", "direct"],
            1,
        )
        self.assertEqual(ranked, ["direct"])

    def test_empty_input_and_unrelated_turns(self):
        self.assertEqual(select("Who ran?", "Nora", {}, [], []), [])
        data = messages(("only", "4 Apr 2024", "Luis", "The trees are green.", ""))
        self.assertEqual(select("Who ran?", "Nora", data, ["missing"], []), [])


class EvidenceTest(unittest.TestCase):
    def test_calendar_anchors_respect_the_message_date(self):
        self.assertEqual(
            anchors("1 March 2024", "Yesterday, not yesterday morning. Last month."),
            {"yesterday": "29 February 2024", "last month": "February 2024"},
        )
        self.assertEqual(
            anchors(
                "1 January 2024",
                "Last Sunday, last year and last weekend. Last Monday? Last week. Tomorrow.",
            ),
            {
                "last sunday": "31 December 2023",
                "last year": "2023",
                "last weekend": "30 December 2023 to 31 December 2023",
                "last monday": "25 December 2023",
                "last week": "25 December 2023 to 31 December 2023",
                "tomorrow": "2 January 2024",
            },
        )

    def test_same_date_exchange_and_unmodified_draft(self):
        turns = messages(
            ("x", "29 February 2024", "Adi", "I spoke at a convention.", ""),
            ("y", "1 March 2024", "Lee", "When was the release?", ""),
            ("z", "1 March 2024", "Adi", "Yesterday.", ""),
        )
        pairs = [("When did Adi announce the release?", "29 February 2024.")]
        ((answer, ids),) = ground_drafts(pairs, [["x"]], turns)
        self.assertEqual(ids[:2], ["y", "z"])
        self.assertIn("Adi said “Yesterday.” [Calendar", answer)
        self.assertTrue(answer.startswith(pairs[0][1] + " On "))
        turns["y"] = ("28 February 2024", turns["y"][1])
        self.assertEqual(focus(*pairs[0], ["x"], turns), ["x"])

    def test_speaker_filter_keeps_complementary_and_reviewed_quotes(self):
        turns = messages(
            ("a", "2 May 2024", "Ari", "I bought a bike.", ""),
            ("b", "2 May 2024", "Bea", "Love your helmet.", ""),
            ("c", "2 May 2024", "Bea", "Yesterday I went on a walk.", ""),
        )
        pair = ("What did Ari buy?", "A bike and helmet.")
        self.assertEqual(focus(*pair, ["c", "a", "b"], turns), ["a", "b"])
        ((answer, ids),) = ground_drafts([pair], [["c", "a"]], turns, reviewed=True)
        self.assertEqual(ids, ["c", "a"])
        self.assertEqual(answer, render(pair[1], ids, turns))
        with self.assertRaises(ValueError):
            ground_drafts([pair], [], turns, reviewed=True)


class ReviewTest(unittest.TestCase):
    def setUp(self):
        self.pairs = [["Which day?", "Tuesday."], ["What color?", "Blue."]]
        self.turn = {
            "id": "a",
            "speaker": "Nora",
            "at": "2024-07-01T12:00",
            "text": "On Tuesday.",
            "caption": "a green door",
        }
        self.data = {"turns": [self.turn], "pairs": self.pairs}
        self.messages = answer_review.timeline(self.data["turns"])[0]
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def test_edited_and_unchanged(self):
        result = parse_reviews("1\ta\t=\n2\ta\tGreen.\n", self.pairs, self.messages)
        self.assertEqual(
            result[0][0],
            "Tuesday. On 1 July 2024, Nora said “On Tuesday.” [Image caption: a green door]",
        )
        self.assertTrue(result[1][0].startswith("Green. "))
        self.assertEqual(result[1][1], ["a"])

    def test_reject_unknown_ids_duplicates_missing_and_malformed_rows(self):
        for row in [
            "1\ta\t=",
            "1\tb\t=\n2\ta\t=",
            "1\ta,a\t=\n2\ta\t=",
            "1\ta\t=\n1\ta\t=",
            "1\ta\t=\n2\ta\t ",
            "1\ta\t=\n2\ta\tnew\tanswer",
        ]:
            with self.subTest(row=row), self.assertRaises(ValueError):
                parse_reviews(row, self.pairs, self.messages)
        with self.assertRaises(ValueError):
            render("draft", list("abcde"), dict.fromkeys("abcde", self.messages["a"]))

    def test_inputs(self):
        for bad in [["XY"], [["x", "y\n"]], [["x", "y\u2028"]], [], [["x", 3]]]:
            with self.assertRaises(ValueError):
                answer_review.checked_pairs(bad)
        for records in [
            [self.turn, self.turn],
            [self.turn, self.turn | {"id": "b", "at": "2023-07-01"}],
            [self.turn | {"id": "a,b"}],
        ]:
            with self.assertRaises(ValueError):
                answer_review.timeline(records)
        _, history, _ = answer_review.timeline(
            [self.turn | {"text": "line\nother: extra"}]
        )
        self.assertNotIn("\nother:", history)

    def test_order_independence(self):
        with patch.object(
            answer_review,
            "rank",
            lambda groups, pairs, model: [(["a"], ["a"])] * len(pairs),
        ):
            answers = answer_review.prepare(self.data, None)[2]
            reversed_data = self.data | {"pairs": list(reversed(self.pairs))}
            self.assertEqual(
                answers, list(reversed(answer_review.prepare(reversed_data, None)[2]))
            )

    def test_private_outputs_and_replay(self):
        path = self.root / "data"
        raw = b"original\r\n"
        answer_review.write_new(path, raw)
        self.assertEqual(path.read_bytes(), raw)
        if os.name == "posix":
            self.assertEqual(path.stat().st_mode & 0o077, 0)
        answer_review.write_new(path, raw)
        with self.assertRaises(ValueError):
            answer_review.write_new(path, "changed")
        link = self.root / "alias"
        link.symlink_to(path)
        with self.assertRaises(ValueError):
            answer_review.write_new(link, raw)

    def test_review_detects_changed_hints(self):
        with patch.object(
            answer_review,
            "rank",
            lambda groups, pairs, model: [(["a"], ["a"])] * len(pairs),
        ):
            locomo_review.first(("demo", self.data, None, self.root))
        path = self.root / "packs/demo.tsv"
        path.write_text(path.read_text().replace("\ta\n", "\tb\n"))
        with self.assertRaisesRegex(ValueError, "changed reader input"):
            locomo_review.second("demo", self.data, self.root, self.root)

    def test_pinned_drafts(self):
        original = json.loads(Path(locomo.__file__).with_suffix(".json").read_text())
        self.assertEqual(
            {
                sid: data["answers_sha256"]
                for sid, data in original["conversations"].items()
            },
            locomo_review.DRAFT_SHA256,
        )

    def test_supplement_deduplicates(self):
        self.assertTrue(multiple("What routes did they take?", "Bus, train, ferry."))
        self.assertEqual(
            retain(
                "What routes did they take?",
                "Bus, train, ferry.",
                ["a", "b"],
                ["a", "c"],
            ),
            ["a", "b", "c"],
        )
        self.assertEqual(retain("Who drove?", "Nora.", ["a"], ["b"]), ["a"])
        self.assertEqual(
            starting_sources("Did Nora call?", self.messages, ["a", "a"], ["x", "a"]),
            ["a"],
        )

    def test_follow_up_subset(self):
        reviewed = "1\ta\t=\n2\ta\tGreen.\n"
        ids = [["a"], ["a"]]
        todo = checklist(self.pairs, ids, reviewed, self.messages)
        self.assertEqual(list(todo), [2])
        merged = merge_reviews(
            self.pairs, ids, reviewed, "2\ta\tBright green.", self.messages
        )
        self.assertEqual(merged, "1\ta\t=\n2\ta\tBright green.\n")
        for wrong in ["", "1\ta\t=\n", "2\tb\t=\n", "2\ta\t=\n2\ta\t="]:
            with self.assertRaises(ValueError):
                merge_reviews(self.pairs, ids, reviewed, wrong, self.messages)

    def test_blinding_and_reversal(self):
        path = self.root / "votes.json"
        cases = [{"placement": [2, 0, 1]}, {"placement": [1, 2, 0]}]
        data = {"first": 1, "last": 2, "votes": ["110", "100"], "sha256": "abc"}
        path.write_text(json.dumps(data))
        self.assertEqual(locomo_blind.unpack(path, "abc", 1, cases), ["101", "010"])
        with self.assertRaises(ValueError):
            locomo_blind.unpack(path, "xyz", 1, cases)
        for bad in [["101"], ["001", "1x0"], ["yes", "111"]]:
            path.write_text(json.dumps(data | {"votes": bad}))
            with self.assertRaises(ValueError):
                locomo_blind.unpack(path, "abc", 1, cases)

    def test_error_reduction(self):
        metrics = locomo_blind.compare(
            [["011", "001", "000"], ["100", "011", "111"]], 0, 1
        )
        self.assertEqual(
            metrics, {"errors": [4, 3], "fixed": 2, "regressed": 1, "reduction": 0.25}
        )
        self.assertIsNone(locomo_blind.compare([["111"]], 0, 1)["reduction"])


class DecisionAudit(unittest.TestCase):
    def test_saved_runs_share_baseline_and_recompute(self):
        root = Path(__file__).parent
        reports = [
            json.loads((root / name).read_bytes())
            for name in ("locomo_blind.json", "locomo_complete.json")
        ]
        baseline = json.loads((root / "locomo_sources.json").read_bytes())[
            "conversations"
        ]
        for i, report in enumerate(reports):
            self.assertIs(report["followup"], bool(i))
            calculated = locomo_blind.audit(report)
            self.assertEqual(calculated["all"]["questions"], 1540)
            self.assertEqual(calculated["agreement"]["decisions"], 450)
            for sid, g in report["conversations"].items():
                self.assertEqual(
                    g["answers_sha256"][0], baseline[sid]["answers_sha256"]
                )

    def test_reject_missing_or_invalid_decisions(self):
        report = json.loads(
            Path(locomo_blind.__file__).with_suffix(".json").read_bytes()
        )
        votes = report["conversations"]["conv-26"]["votes"]
        votes[0] = "11?"
        with self.assertRaisesRegex(ValueError, "invalid ballot"):
            locomo_blind.audit(report)
        del votes[0]
        with self.assertRaisesRegex(ValueError, "incomplete history"):
            locomo_blind.audit(report)


if __name__ == "__main__":
    unittest.main()
