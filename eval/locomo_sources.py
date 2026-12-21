"""Add dated excerpts to frozen predictions using the same Memento turn search.

The selection function receives only the conversation, question and reader answer.
No grader, evidence labels or competitors are involved in citation selection.
"""

import argparse
import json
import re
import statistics
import tempfile
from collections import Counter
from datetime import datetime
from pathlib import Path

from compare import retriever
from locomo import (
    ARCHIVE,
    DATA,
    audit,
    bootstrap,
    digest,
    export,
    grades,
    order,
    pinned,
    probability,
    questions,
    read_answers,
    references,
    render,
    requests,
    turns,
)


def support(question, answer, search, messages):
    """Fuse question and question-with-answer searches, favoring the named speaker."""
    ranks = Counter()
    for query in (question, f"{question} {answer}"):
        for i, uid in enumerate(dict.fromkeys(search(query))):
            ranks[uid] += 1 / (4 + i)
    if not ranks:
        raise ValueError("no results for citation search")
    for uid in ranks:
        _, msg = messages[uid]
        if re.search(rf"\b{re.escape(msg['speaker'])}\b", question, re.IGNORECASE):
            ranks[uid] *= 1.4
        # Prefer statements over follow-up questions.
        if msg["text"].rstrip().endswith("?"):
            ranks[uid] *= 0.7

    top = ranks.most_common(2)
    return [uid for uid, value in top if value >= top[0][1] * 0.65]


def excerpt(date, msg):
    text = " ".join(msg["text"].split())
    return f"On {date}, {msg['speaker']} said “{text}”"


def corpus(dialogue):
    messages = {}
    docs = []
    for n, rows in turns(dialogue):
        when = datetime.strptime(
            dialogue[f"session_{n}_date_time"], "%I:%M %p on %d %B, %Y"
        )
        for msg in rows:
            uid = msg["dia_id"]
            messages[uid] = (f"{when.day} {when:%B %Y}", msg)
            docs.append((uid, f"session_{n}", render(msg)))
    return messages, docs


def cite(dialogue, pairs, model):
    messages, docs = corpus(dialogue)
    with (
        tempfile.TemporaryDirectory() as tmp,
        retriever("memento", Path(tmp), docs, model.resolve(), False) as search,
    ):
        for question, answer in pairs:
            ids = support(question, answer, search, messages)
            quotes = [excerpt(*messages[uid]) for uid in ids]
            yield " ".join([answer, *quotes]), ids


def prepare(data, work, model):
    dest = work / "cited"
    (dest / "answers").mkdir(parents=True, exist_ok=True)
    for sample in data:
        sid = sample["sample_id"]
        answers = read_answers(sample, work)
        items = questions(sample)
        pairs = [(items[i]["question"], answers[i]) for i in order(sample)]
        results = list(cite(sample["conversation"], pairs, model))
        path = dest / "answers" / f"{sid}.tsv"
        raw = "".join(f"{i}\t{text}\n" for i, (text, _) in enumerate(results, 1))
        if path.exists() and path.read_text() != raw:
            raise ValueError(f"refusing to replace {path}")
        path.write_text(raw)
        indices = dict(zip(order(sample), [ids for _, ids in results], strict=True))
        (dest / f"{sid}.json").write_text(
            json.dumps([indices[i] for i in range(len(indices))])
        )
        print(sid, len(results), len(raw), flush=True)


def blind(sample, archive, work):
    """Reuse the other system's separate scores only for byte-identical requests."""
    dest = work / "cited"
    export(sample, archive, dest, True)
    for i, (path, result, _) in enumerate(requests(sample, archive, dest, True)):
        if i % 2:
            original = work / "separate"
            if path.read_bytes() != (original / "blind" / path.name).read_bytes():
                raise ValueError("the control request changed")
            raw = (original / "verdicts" / path.name).read_bytes()
            if result.exists() and result.read_bytes() != raw:
                raise ValueError("the control verdict changed")
            result.write_bytes(raw)


def score(sample, archive, work, original):
    dest = work / "cited"
    sid = sample["sample_id"]
    raw = read_answers(sample, work)
    if (
        digest((work / "answers" / f"{sid}.tsv").read_bytes())
        != original["answers_sha256"]
    ):
        raise ValueError("different base answers")
    answers = read_answers(sample, dest)
    results = grades(sample, archive, dest, True)
    sources = json.loads((dest / f"{sid}.json").read_text())
    messages, _ = corpus(sample["conversation"])
    hits = 0
    for i, (q, ids, (_, h)) in enumerate(
        zip(questions(sample), sources, results, strict=True)
    ):
        if h != original["rows"][i][5]:
            raise ValueError("control score changed")
        if len(ids) not in (1, 2) or len(set(ids)) != len(ids):
            raise ValueError("invalid source count")
        quotes = [excerpt(*messages[uid]) for uid in ids]
        if answers[i] != " ".join([raw[i], *quotes]):
            raise ValueError("answer text or excerpt changed")
        hits += bool(references(q).intersection(ids))
    return {
        "answers_sha256": digest((dest / "answers" / f"{sid}.tsv").read_bytes()),
        "hits": hits,
        "excerpts": sum(map(len, sources)),
        "scores": [m for m, _ in results],
    }


def summary(base, cited):
    groups = base["conversations"]
    if groups.keys() != cited.keys():
        raise ValueError("missing conversation")
    gains = losses = 0
    counts = {}
    rates = []
    vs_reader = []
    vs_honcho = []
    for sid, group in groups.items():
        scores = cited[sid]["scores"]
        rows = group["rows"]
        if not re.fullmatch("[a-f0-9]{64}", cited[sid]["answers_sha256"]):
            raise ValueError("missing prediction digest")
        passed = [probability(s) >= 0.5 for s in scores]
        counts[sid] = sum(passed)
        for outcome, row in zip(passed, rows, strict=True):
            gains += outcome and row[4] < 0.5
            losses += not outcome and row[4] >= 0.5
        n = len(rows)
        rates.append(counts[sid] / n)
        vs_reader.append((counts[sid] - sum(row[4] >= 0.5 for row in rows)) / n)
        vs_honcho.append((counts[sid] - sum(row[5] >= 0.5 for row in rows)) / n)
    return {
        "passes": sum(counts.values()),
        "macro": statistics.mean(rates),
        "counts": counts,
        "gained": gains,
        "lost": losses,
        "vs_reader": bootstrap(vs_reader),
        "vs_honcho": bootstrap(vs_honcho),
        "hits": sum(c["hits"] for c in cited.values()),
        "excerpts": sum(c["excerpts"] for c in cited.values()),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="stage", required=True)
    check = sub.add_parser("audit")
    check.add_argument(
        "report", type=Path, nargs="?", default=Path(__file__).with_suffix(".json")
    )
    for stage in ("prepare", "blind", "score"):
        p = sub.add_parser(stage)
        p.add_argument("data", type=Path)
        p.add_argument("work", type=Path)
        p.add_argument("model" if stage == "prepare" else "archive", type=Path)
        if stage == "score":
            p.add_argument("original", type=Path)
    check.add_argument(
        "--original", type=Path, default=Path(__file__).with_name("locomo.json")
    )
    args = parser.parse_args()
    if args.stage in ("audit", "score"):
        original = json.loads(args.original.read_text())
        audit(original)
    if args.stage == "audit":
        report = json.loads(args.report.read_text())
        actual = summary(original, report["conversations"])
        if actual != report["summary"]:
            raise ValueError("score mismatch")
        print(json.dumps(actual, indent=2))
        return
    data = pinned(args.data, DATA)
    if args.stage == "prepare":
        prepare(data, args.work, args.model)
        return
    archive = pinned(args.archive, ARCHIVE)
    if args.stage == "blind":
        for sample in data:
            blind(sample, archive, args.work)
        return
    groups = {
        s["sample_id"]: score(
            s, archive, args.work, original["conversations"][s["sample_id"]]
        )
        for s in data
    }
    result = {"summary": summary(original, groups), "conversations": groups}
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
