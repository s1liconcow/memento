"""Reproduce blinded three-way judgments from private votes or audit public counts."""

import argparse
import json
import random
import re
import statistics
from pathlib import Path

import locomo
import locomo_review
import locomo_sources
from answer_review import write_new
from grounding import excerpt

DEV = {"conv-26", "conv-30", "conv-41"}
ARMS = ("cited", "ranked", "reviewed")
PAIRS = ((0, 1), (1, 2), (0, 2))
WINDOW = 15


def ballot(n, question, messages, direct, ids, rng):
    """Represent each quoted utterance once. Each answer names its own sources."""
    references = [uid for uid in question["evidence"] if uid in messages]
    keys = sorted(set(references).union(*ids))
    rng.shuffle(keys)
    names = {uid: str(i) for i, uid in enumerate(keys, 1)}
    lines = []
    for uid in keys:
        date, message = messages[uid]
        caption = message.get("blip_caption")
        line = f"{names[uid]} {date} {message['speaker']}: " + " ".join(
            message["text"].split()
        )
        lines.append(line + (f" [caption: {caption}]" if caption else ""))

    def show(sources, captions=True):
        return ",".join(
            names[uid]
            + ("+" if captions and messages[uid][1].get("blip_caption") else "")
            for uid in sources
        )

    order = list(range(3))
    rng.shuffle(order)
    names_by_draft = {}
    options = []
    for key, arm in zip("ABC", order, strict=True):
        text = names_by_draft.setdefault(direct[arm], key)
        label = direct[arm] if text == key else f"= {text}"
        options.append(f"{key} [{show(ids[arm], arm != 0)}] {label}")
    block = (
        f"#{n} {question['question']}\nRef [{show(references)}] {question['answer']}\n"
        + "\n".join(options + lines)
    )
    return block, order


def conversation(sample, replay, root, reviews, followup=False):
    sid = sample["sample_id"]
    messages, _ = locomo_sources.corpus(sample["conversation"])
    questions = locomo.questions(sample)
    order = locomo.order(sample)
    dirs = (replay / "cited", root / "r1", root / "r2")
    predictions = [locomo.read_answers(sample, d) for d in dirs]
    drafts = locomo.read_answers(sample, replay)
    baseline = json.loads((dirs[0] / f"{sid}.json").read_bytes())
    hashes = json.loads(Path(locomo_sources.__file__).with_suffix(".json").read_bytes())
    digests = [locomo.digest((d / "answers" / f"{sid}.tsv").read_bytes()) for d in dirs]
    if digests[0] != hashes["conversations"][sid]["answers_sha256"]:
        raise ValueError("expected the archived dated predictions")
    traces = [json.loads((d / "traces" / f"{sid}.json").read_bytes()) for d in dirs[1:]]
    reviewed = (reviews / f"{sid}.tsv").read_text().splitlines()
    locomo_review.second(sid, locomo_review.inputs(sample, replay), reviews, root)
    seed = (
        "memento-complete-local-v1/" if followup else "memento-frozen-blind-local-v1/"
    )
    rng = random.Random(seed + sid)
    cases = []
    for n, (i, one, two, row) in enumerate(
        zip(order, *traces, reviewed, strict=True), 1
    ):
        question = questions[i]
        _, turns, revision = row.split("\t")
        ids = [baseline[i], one["selected"], two["selected"]]
        if ids[2] != turns.split(","):
            raise ValueError("reviewed sources changed")
        direct = [drafts[i], drafts[i], drafts[i] if revision == "=" else revision]
        for j, source in enumerate(ids):
            quote = excerpt if j else locomo_sources.excerpt
            prediction = " ".join([direct[j], *(quote(*messages[k]) for k in source)])
            if predictions[j][i] != prediction:
                raise ValueError(f"answer or provenance changed for {sid}/{n}")
        gold = locomo.references(question).intersection(messages)
        text, placement = ballot(n, question, messages, direct, ids, rng)
        cases.append(
            {
                "prompt": text,
                "placement": placement,
                "index": i,
                "hits": "".join(str(int(bool(gold.intersection(s)))) for s in ids)
                if gold
                else "---",
                "edited": direct[2] != direct[0],
                "sources": list(map(len, ids)),
            }
        )
    return cases, digests


def unpack(path, digest, start, cases):
    data = json.loads(path.read_bytes())
    if (
        data["sha256"] != digest
        or data["first"] != start
        or data["last"] != start + len(cases) - 1
    ):
        raise ValueError(f"unexpected ballot digest or range for {path.name}")
    results = []
    for votes, case in zip(data["votes"], cases, strict=True):
        if not isinstance(votes, str) or not re.fullmatch("[01]{3}", votes):
            raise ValueError("each question needs three decisions")
        results.append("".join(votes[case["placement"].index(i)] for i in range(3)))
    return results


def run(args):
    data = locomo.pinned(args.data, locomo.DATA)
    results = {}
    for sample in data:
        sid = sample["sample_id"]
        cases, digests = conversation(
            sample, args.replay, args.work, args.reviews, args.followup
        )
        first = []
        second = []
        for i in range(0, len(cases), WINDOW):
            block = cases[i : i + WINDOW]
            name = f"{i + 1:03d}-{i + len(block):03d}"
            text = "\n\n".join(c["prompt"] for c in block) + "\n"
            if args.command == "pack":
                write_new(args.votes / "judge" / sid / (name + ".txt"), text)
                continue
            digest = locomo.digest(text.encode())
            path = Path(sid) / (name + ".json")
            first.extend(unpack(args.votes / "votes" / path, digest, i + 1, block))
            if i == 0:
                second.extend(
                    unpack(args.votes / "replicate" / path, digest, i + 1, block)
                )
        if args.command == "pack":
            continue
        results[sid] = {
            "answers_sha256": digests,
            "votes": first,
            "replicate": second,
            "citation_hit": [case["hits"] for case in cases],
            "turns": [sum(case["sources"][j] for case in cases) for j in range(3)],
            "revisions": sum(case["edited"] for case in cases),
        }
    if args.command == "pack":
        write_new(
            args.votes / "judge" / "instructions.txt",
            Path(__file__).with_name("locomo-blind-rubric.txt").read_bytes(),
        )
        return
    return {
        "arms": list(ARMS),
        "followup": args.followup,
        "conversations": results,
        "summary": summary(results, args.followup),
    }


def compare(groups, a, b):
    counts = []
    for group in groups:
        before = sum(row[a] == "0" for row in group)
        after = sum(row[b] == "0" for row in group)
        gains = sum(row[a] == "0" and row[b] == "1" for row in group)
        counts.append((len(group), before, after, gains))
    _, before, after, gains = map(sum, zip(*counts, strict=True))
    return {
        "errors": [before, after],
        "reduction": 1 - after / before if before else None,
        "fixed": gains,
        "regressed": after - before + gains,
    }


def interval(groups, a, b):
    errors = [
        tuple(sum(s[k] == "0" for s in group) for k in (a, b)) for group in groups
    ]
    rng = random.Random(531779)
    draws = []
    for _ in range(20000):
        left, right = map(sum, zip(*rng.choices(errors, k=len(errors)), strict=True))
        if left:
            draws.append(1 - right / left)
    draws.sort()
    return {
        "valid_draws": len(draws),
        "ci95": [draws[max(0, int(q * len(draws)) - 1)] for q in (0.025, 0.975)]
        if draws
        else None,
    }


def summary(groups, followup=False):
    if groups.keys() != locomo.SIZES.keys():
        raise ValueError("unexpected histories")
    histories = {}
    disagreements = 0
    duplicate = 0
    for sid in sorted(groups):
        g = groups[sid]
        size = locomo.SIZES[sid]
        rows = g["votes"]
        extra = g["replicate"]
        hits = g["citation_hit"]
        if len(rows) != size or len(hits) != size or len(extra) != WINDOW:
            raise ValueError("incomplete history")
        if not all(
            re.fullmatch("[01]{3}", r)
            for r in rows + extra + [h for h in hits if h != "---"]
        ):
            raise ValueError("invalid ballot")
        if len(g["answers_sha256"]) != 3 or not all(
            re.fullmatch("[a-f0-9]{64}", h) for h in g["answers_sha256"]
        ):
            raise ValueError("invalid answer digest")
        if (
            not 0 <= g["revisions"] <= size
            or len(g["turns"]) != 3
            or any(
                not size <= n <= size * cap
                for n, cap in zip(g["turns"], (2, 4 if followup else 2, 4), strict=True)
            )
        ):
            raise ValueError("invalid review counts")
        histories[sid] = rows
        disagreements += sum(
            a != b
            for x, y in zip(rows[:WINDOW], extra, strict=True)
            for a, b in zip(x, y, strict=True)
        )
        duplicate += 3 * len(extra)

    def subset(keys):
        sample = [histories[k] for k in sorted(keys)]
        return {
            "questions": sum(map(len, sample)),
            "macro": [
                statistics.fmean(
                    sum(row[i] == "1" for row in s) / len(s) for s in sample
                )
                for i in range(3)
            ],
            "comparisons": [
                compare(sample, a, b) | interval(sample, a, b) for a, b in PAIRS
            ],
        }

    usable = [h for g in groups.values() for h in g["citation_hit"] if h != "---"]
    if len(usable) != 1536:
        raise ValueError("expected 1536 usable evidence references")
    return {
        "all": subset(histories),
        "dev": subset(DEV),
        ("other_seven" if followup else "confirmation"): subset(histories.keys() - DEV),
        "agreement": {"decisions": duplicate, "same": duplicate - disagreements},
        "citations": [sum(h[i] == "1" for h in usable) for i in range(3)],
        "turns": list(
            map(sum, zip(*(g["turns"] for g in groups.values()), strict=True))
        ),
        "revisions": sum(g["revisions"] for g in groups.values()),
    }


def audit(report):
    if (
        report["arms"] != list(ARMS)
        or type(report["followup"]) is not bool
        or summary(report["conversations"], report["followup"]) != report["summary"]
    ):
        raise ValueError("published metrics differ from recorded decisions")
    return report["summary"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("pack", "score"):
        p = commands.add_parser(name)
        p.add_argument("--followup", action="store_true")
        for arg in ("data", "replay", "work", "reviews", "votes"):
            p.add_argument(arg, type=Path)
    check = commands.add_parser("audit")
    check.add_argument(
        "report", type=Path, nargs="?", default=Path(__file__).with_suffix(".json")
    )
    args = parser.parse_args()
    result = (
        audit(json.loads(args.report.read_bytes()))
        if args.command == "audit"
        else run(args)
    )
    if result is not None:
        raw = json.dumps(result, indent=2, allow_nan=False)
        if args.command == "score":
            # Keep arrays of blinded decisions compact without hiding individual verdicts.
            raw = re.sub(
                r'\[\s*"[01-]{3}"(?:,\s*"[01-]{3}")+\s*\]',
                lambda m: json.dumps(json.loads(m[0])),
                raw,
            )
        print(raw)


if __name__ == "__main__":
    main()
