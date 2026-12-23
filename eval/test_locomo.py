"""Offline checks for the LoCoMo answer evaluation. No credentials or data needed."""

import copy
import json
import tempfile
import unittest
from pathlib import Path

import locomo as lm
import locomo_batch as batch
import locomo_clef as clef
import locomo_sources as sources


class Protocol(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.sid = "conv-26"
        self.sample = {
            "sample_id": self.sid,
            "conversation": {
                "session_1_date_time": "1:11 pm on 01 January, 2023",
                "session_1": [
                    {
                        "dia_id": "D1:1",
                        "text": "Hello",
                        "speaker": "Ada",
                        "blip_caption": "a tree",
                    }
                ],
            },
            "qa": [
                {
                    "question": f"Test {i}?",
                    "category": i % 4 + 1,
                    "evidence": ["D1:1"],
                    "answer": f"reference{i}",
                }
                for i in range(7)
            ]
            + [{"category": 5, "question": "unanswerable"}],
        }
        self.rows = [
            q
            | {
                "question_id": i,
                "actual_response": f"archive{i}",
                "expected_answer": q["answer"],
                "passed": i % 2 == 0,
            }
            for i, q in enumerate(lm.questions(self.sample))
        ]
        self.archive = {
            "detailed_results": [{"sample_id": self.sid, "question_results": self.rows}]
        }
        folder = self.work / "answers"
        folder.mkdir()
        self.path = folder / f"{self.sid}.tsv"
        self.path.write_text(
            "".join(f"{n}\treader{i}\n" for n, i in enumerate(lm.order(self.sample), 1))
        )

    def test_prompt(self):
        (episode,) = lm.episodes(self.sample["conversation"])
        self.assertIn("yesterday 2022-12-31", episode["text"])
        self.assertIn("previous week 2022-12-19 to 2022-12-25", episode["text"])
        self.assertIn("Ada: Hello [Image: a tree]", episode["text"])
        self.assertNotIn("reference", episode["text"])
        self.assertNotIn("Test", episode["text"])

    def test_coverage(self):
        dialogue = self.sample["conversation"]
        for i in range(2, 10):
            dialogue[f"session_{i}_date_time"] = dialogue["session_1_date_time"]
            dialogue[f"session_{i}"] = [
                dialogue["session_1"][0] | {"dia_id": f"D{i}:1"}
            ]
        self.sample["qa"][0]["evidence"] = ["D01:1, D:9:1"]
        self.sample["qa"][1]["evidence"] = ["D12:1"]
        self.sample["qa"][2]["evidence"] = ["D9:1"]
        lines = [
            f"{n} [1,2,3,4,5,6,7,8] Test {i}?"
            for n, i in enumerate(lm.order(self.sample), 1)
        ]
        history = [e["text"] for e in lm.episodes(dialogue)][:8]
        prompt = "\n\n".join([lm.READER, *history, "Questions\n" + "\n".join(lines)])
        self.assertEqual(
            lm.coverage(self.sample, prompt),
            {"sessions": 9, "included": 8, "turns": 9, "usable": 6, "any": 5, "all": 4},
        )
        for old, new in [("Ada", "Joe"), ("Test", "Changed"), ("1,2,", "1,1,")]:
            with self.assertRaises(ValueError):
                lm.coverage(self.sample, prompt.replace(old, new))

    def test_published(self):
        published = Path(lm.__file__).with_suffix(".json")
        result = json.loads(published.read_text())
        self.assertEqual(lm.audit(result)["questions"], 1540)
        self.assertEqual(json.loads(lm.compact_report(result)), result)
        result["summary"]["passes"][1] += 1
        with self.assertRaises(ValueError):
            lm.audit(result)

    def test_alignment(self):
        self.assertEqual(
            lm.read_answers(self.sample, self.work), {i: f"reader{i}" for i in range(7)}
        )
        for k, bad in (
            ("question_id", 9),
            ("expected_answer", "wrong"),
            ("evidence", []),
            ("category", 4),
            ("question", "changed"),
        ):
            with self.subTest(field=k), self.assertRaises(ValueError):
                modified = copy.deepcopy(self.archive)
                modified["detailed_results"][0]["question_results"][0][k] = bad
                list(lm.aligned(self.sample, modified))
        self.rows.pop()
        with self.assertRaises(ValueError):
            list(lm.aligned(self.sample, self.archive))

    def test_reject_missing_or_shifted_answer(self):
        raw = self.path.read_text()
        for bad in (
            raw.split("\n", 1)[1],
            raw.replace("1\t", "0\t", 1),
            raw.replace("reader0", "  "),
            raw + "8\tother\n",
        ):
            self.path.write_text(bad)
            with self.assertRaises(ValueError):
                lm.read_answers(self.sample, self.work)

    def test_placement_and_partial_batch(self):
        self.assertEqual({lm.swapped(self.sid, i) for i in range(7)}, {0, 1})
        for separate in (True, False):
            lm.export(self.sample, self.archive, self.work, separate)
            for path, result, body in lm.requests(
                self.sample, self.archive, self.work, separate
            ):
                state = body["state"]
                cases = [
                    json.loads(x.split(" ", 2)[2]) for x in state.split("\n\n")[1:]
                ]
                if separate:
                    self.assertNotEqual("reader" in state, "archive" in state)
                answers = {}
                for key in body["questions"]:
                    case = cases[int(key[1]) - 1]
                    response = case["answer" if separate else key[2]]
                    n = int(response[-1])
                    self.assertEqual(case["reference"], f"reference{n}")
                    self.assertEqual(
                        case["evidence"], ["[D1:1] Ada: Hello [Image: a tree]"]
                    )
                    value = n / 10 if response.startswith("reader") else 1 - n / 10
                    answers[key] = {"type": "noul", "noul": value}
                result.write_text(
                    json.dumps({"model": body["model"], "answers": answers})
                )
            self.assertEqual(
                lm.grades(self.sample, self.archive, self.work, separate),
                [[i / 10, 1 - i / 10] for i in range(7)],
            )
            path.write_text("changed")
            with self.assertRaises(ValueError):
                lm.grades(self.sample, self.archive, self.work, separate)
            with self.assertRaises(ValueError):
                lm.export(self.sample, self.archive, self.work, separate)

    def test_clef_export_keeps_only_memento_and_the_last_short_batch(self):
        chunks = list(clef.batches(self.sample, self.archive, self.work))
        self.assertEqual([len(indices) for indices, _ in chunks], [5, 2])
        self.assertEqual(
            [i for indices, _ in chunks for i in indices], lm.order(self.sample)
        )
        for indices, body in chunks:
            self.assertNotIn("archive", body["state"])
            cases = body["state"].split("\n\n")[1:]
            for i, case in zip(indices, cases, strict=True):
                self.assertEqual(
                    json.loads(case.split(" ", 2)[2])["answer"], f"reader{i}"
                )
        blind = self.work / "blind"
        blind.mkdir()
        body = chunks[0][1]
        request, result = clef.seal(self.work, body, True)
        self.assertEqual(clef.seal(self.work, body, True), (request, result))
        self.assertEqual(len(list(blind.iterdir())), 1)
        request.write_text("changed")
        for export in (True, False):
            with self.assertRaises(ValueError):
                clef.seal(self.work, body, export)

    def test_clef_crossed_text_and_sources(self):
        self.assertEqual(
            clef.swap_sources("A", "B", "A first", "B second"),
            ("A second", "B first"),
        )
        for ranked, reviewed in [("AA first", "B second"), ("A first", "C second")]:
            with self.assertRaises(ValueError):
                clef.swap_sources("A", "B", ranked, reviewed)

    def test_clef_offline_audit(self):
        result = json.loads(Path(clef.__file__).with_suffix(".json").read_bytes())
        self.assertEqual(clef.audit(result)["questions"], 1540)
        for field in ("requests", "input_tokens"):
            with self.assertRaises(ValueError):
                clef.audit(result | {field: 0})
        row = result["conversations"]["conv-26"][0]
        row[1] = 1.0 if row[1] < 0.5 else 0.0
        with self.assertRaises(ValueError):
            clef.audit(result)
        row.pop()
        with self.assertRaises(ValueError):
            clef.audit(result)

    def test_citation_selection(self):
        msgs, _ = sources.corpus(self.sample["conversation"])
        msgs["D1:2"] = ("1 January 2023", {"speaker": "Amy", "text": "Hello?"})
        queries = []

        def search(q):
            queries.append(q)
            return ["D1:2", "D1:1"]

        ids = sources.support("Who is Ada?", "A coder", search, msgs)
        self.assertEqual(queries, ["Who is Ada?", "Who is Ada? A coder"])
        self.assertEqual(ids, ["D1:1"])
        self.assertEqual(
            sources.excerpt(*msgs[ids[0]]), "On 1 January 2023, Ada said “Hello”"
        )
        with self.assertRaises(ValueError):
            sources.support("Ada", "A coder", lambda _: [], msgs)

    def test_cited_control(self):
        lm.export(self.sample, self.archive, self.work, True)
        for path, result, _ in lm.requests(self.sample, self.archive, self.work, True):
            result.write_text("control")
        dest = self.work / "cited" / "answers"
        dest.mkdir(parents=True)
        (dest / self.path.name).write_text(
            self.path.read_text().replace("reader", "quote")
        )
        sources.blind(self.sample, self.archive, self.work)
        for n, (_, verdict, _) in enumerate(
            lm.requests(self.sample, self.archive, self.work / "cited", True)
        ):
            self.assertEqual(verdict.exists(), bool(n % 2))
        path.write_text("changed")
        with self.assertRaises(ValueError):
            sources.blind(self.sample, self.archive, self.work)

    def test_cited_scores(self):
        original = json.loads(Path(lm.__file__).with_suffix(".json").read_text())
        cited = json.loads(Path(sources.__file__).with_suffix(".json").read_text())
        self.assertEqual(
            sources.summary(original, cited["conversations"]), cited["summary"]
        )
        cited["conversations"][self.sid]["scores"].pop()
        with self.assertRaises(ValueError):
            sources.summary(original, cited["conversations"])

    def test_rates(self):
        yes = [1, True, 0.5, 1, 0.5, 0]
        no = [1, False, 0.49, 0, 0.2, 1]
        s = lm.summarize([[yes], [no, no, no]])
        self.assertEqual(s["passes"], [1, 1, 1, 1, 3])
        self.assertEqual(s["macro"], [0.5] * 5)
        for bad in (-1, 1.1, float("nan"), float("inf"), True, None):
            with self.assertRaises(ValueError):
                lm.summarize([[yes[:-1] + [bad]]])
        with self.assertRaises(ValueError):
            lm.summarize([[]])

    def test_batch_results(self):
        def reply(i):
            content = json.dumps({"is_sufficient": i % 2 == 0})
            choice = {
                "finish_reason": "stop",
                "message": {"content": "```json\n" + content + "\n```"},
            }
            return json.dumps(
                {
                    "custom_id": batch.key(self.sid, i, f"reader{i}"),
                    "response": {
                        "status_code": 200,
                        "body": {
                            "model": "gpt-4o-mini-2024-07-18",
                            "choices": [choice],
                        },
                    },
                }
            )

        lines = [reply(i) for i in reversed(range(7))]
        self.assertEqual(
            batch.summarize([self.sample], self.work, lines)["macro"], 4 / 7
        )
        for bad in (
            lines[:6],
            lines + lines,
            [lines[0].replace("stop", "length")] + lines[1:],
        ):
            with self.assertRaises(ValueError):
                batch.summarize([self.sample], self.work, bad)
        self.path.write_text(self.path.read_text().replace("reader0", "edited"))
        with self.assertRaises(ValueError):
            batch.summarize([self.sample], self.work, lines)


if __name__ == "__main__":
    unittest.main()
