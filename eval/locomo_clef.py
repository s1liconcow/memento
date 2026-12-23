"""Export the frozen answer experiments for solo Clef grading or audit their scores."""

import argparse
import json
import re
import statistics
import sys
from pathlib import Path

import locomo
import locomo_review
from locomo_blind import compare, interval

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "examples"))
from answer_review import answer_tsv, timeline, write_new
from evidence import ground_drafts
from grounding import render

ARMS = [
    "archive",
    "ranked",
    "reviewed",
    "initial_ranked",
    "initial_reviewed",
    "reviewed_sources_only",
    "reviewed_text_only",
    "focused",
    "checked_sources",
]
PAIRS = [
    (0, 1),
    (1, 2),
    (0, 2),
    (0, 3),
    (3, 4),
    (0, 4),
    (1, 5),
    (5, 2),
    (1, 6),
    (6, 2),
    (0, 7),
    (7, 8),
    (0, 8),
    (1, 7),
    (5, 8),
]
MODEL = "@cf/cloudflare/clef-flash"


def published(name):
    return json.loads(Path(__file__).with_name(f"locomo{name}.json").read_bytes())[
        "conversations"
    ]


def swap_sources(original, corrected, ranked, reviewed):
    """Cross the two direct answers with the opposite set of excerpts."""
    if not ranked.startswith(original + " ") or not reviewed.startswith(
        corrected + " "
    ):
        raise ValueError("answer text and source boundary disagree")
    return original + reviewed[len(corrected) :], corrected + ranked[len(original) :]


def diagnostics(sample, replay, work, jobs):
    """Measure the contribution of changing only text or only supporting evidence."""
    sid = sample["sample_id"]
    drafts, ranked, reviewed = [
        locomo.read_answers(sample, path)
        for path in (replay, work / "complete/r1", work / "complete/r2")
    ]
    lines = (work / "complete/reviews" / f"{sid}.tsv").read_text().splitlines()
    outputs = [[], []]
    for n, (i, line) in enumerate(zip(locomo.order(sample), lines, strict=True), 1):
        number, _, edit = line.split("\t")
        if number != str(n):
            raise ValueError("misaligned reader decision")
        direct = drafts[i] if edit == "=" else edit
        pair = swap_sources(drafts[i], direct, ranked[i], reviewed[i])
        for rows, text in zip(outputs, pair, strict=True):
            rows.append(f"{n}\t{text}\n")
    for arm, rows in zip(ARMS[5:7], outputs, strict=True):
        write_new(jobs / arm / "answers" / f"{sid}.tsv", "".join(rows))

    data = locomo_review.inputs(sample, replay)
    messages, _, _ = timeline(data["turns"], verbatim=True)
    for stage, arm in enumerate(ARMS[7:], 1):
        path = work / "complete" / f"r{stage}" / "traces" / f"{sid}.json"
        choices = [row["selected"] for row in json.loads(path.read_bytes())]
        answers = ranked if stage == 1 else reviewed
        for i, ids in zip(locomo.order(sample), choices, strict=True):
            if not answers[i].endswith(render("", ids, messages)):
                raise ValueError("source trace differs from the frozen answer")
        grounded = ground_drafts(data["pairs"], choices, messages, reviewed=stage == 2)
        write_new(jobs / arm / "answers" / f"{sid}.tsv", answer_tsv(grounded))
        write_new(
            jobs / arm / "sources" / f"{sid}.json",
            json.dumps([ids for _, ids in grounded]),
        )


def inputs(data, replay, work, jobs):
    """Freeze all five answer sets before exporting any requests."""
    roots = [
        replay / "cited",
        work / "complete/r1",
        work / "complete/r2",
        work / "r1",
        work / "r2",
    ]
    first, final = published("_blind"), published("_complete")
    samples = locomo.pinned(data / "locomo10.json", locomo.DATA)
    archive = locomo.pinned(data / "honcho.json", locomo.ARCHIVE)
    for sample in samples:
        sid = sample["sample_id"]
        checks = final[sid]["answers_sha256"] + first[sid]["answers_sha256"][1:]
        for root, expected in zip(roots, checks, strict=True):
            path = root / "answers" / f"{sid}.tsv"
            if locomo.digest(path.read_bytes()) != expected:
                raise ValueError(f"prediction changed: {path}")
    for sample in samples:
        diagnostics(sample, replay, work, jobs)
    return samples, archive, roots + [jobs / arm for arm in ARMS[5:]]


def batches(sample, archive, root):
    """Even requests are Memento's. The historical comparator never leaves this loop."""
    order = locomo.order(sample)
    for i, (_, _, body) in enumerate(locomo.requests(sample, archive, root, True)):
        if i % 2 == 0:
            start = i // 2 * locomo.GROUP
            yield order[start : start + locomo.GROUP], body


def seal(jobs, body, export):
    raw = json.dumps(body, ensure_ascii=False).encode()
    key = locomo.digest(raw) + ".json"
    request, result = jobs / "blind" / key, jobs / "verdicts" / key
    if export and not result.exists():
        write_new(request, raw)
    if request.is_symlink() or request.read_bytes() != raw:
        raise ValueError(f"changed request: {request}")
    return request, result


def run(data, replay, work, jobs, export=False):
    samples, archive, roots = inputs(data, replay, work, jobs)
    if export:
        for name in ("blind", "verdicts"):
            (jobs / name).mkdir(mode=0o700, parents=True, exist_ok=True)
    requests = set()
    conversations = {}
    for sample in samples:
        sid = sample["sample_id"]
        rows = [[None] * len(ARMS) for _ in locomo.questions(sample)]
        for arm, root in enumerate(roots):
            for indices, body in batches(sample, archive, root):
                request, result = seal(jobs, body, export)
                requests.add(request.stem)
                if not export:
                    scores = locomo.read_verdict(request, result, body)
                    for n, i in enumerate(indices, 1):
                        rows[i][arm] = scores[f"q{n}"]
        conversations[sid] = rows
    if {p.stem for p in (jobs / "blind").glob("*.json")} != requests:
        raise ValueError("unexpected requests in run directory")
    if export:
        return {"requests": len(requests)}
    if {p.stem for p in (jobs / "verdicts").glob("*.json")} != requests:
        raise ValueError("unexpected verdicts in run directory")
    manifest = []
    tokens = 0
    for key in sorted(requests):
        reply = json.loads((jobs / "verdicts" / f"{key}.json").read_bytes())
        usage = reply["usage"]
        if type(usage["input_tokens"]) is not int or usage["input_tokens"] <= 0:
            raise ValueError("invalid token count")
        tokens += usage["input_tokens"]
        manifest.append([key, reply])
    return {
        "model": MODEL,
        "arms": ARMS,
        "requests": len(requests),
        "input_tokens": tokens,
        "manifest_sha256": locomo.digest(json.dumps(manifest, sort_keys=True).encode()),
        "summary": summarize(conversations),
        "conversations": conversations,
    }


def summarize(conversations):
    if {sid: len(rows) for sid, rows in conversations.items()} != locomo.SIZES:
        raise ValueError("unexpected question counts")
    original = published("_sources")
    labels = published("")
    groups = []
    categories = {str(i): [0] * len(ARMS) for i in range(1, 5)}
    changed = 0
    for sid in sorted(conversations):
        group = []
        for row, previous, meta in zip(
            conversations[sid],
            original[sid]["scores"],
            labels[sid]["rows"],
            strict=True,
        ):
            if len(row) != len(ARMS):
                raise ValueError("incomplete answer comparison")
            changed += row[0] != previous
            votes = "".join(str(int(locomo.probability(p) >= 0.5)) for p in row)
            for j, vote in enumerate(votes):
                categories[str(meta[0])][j] += vote == "0"
            group.append(votes + str(int(previous >= 0.5)))
        groups.append(group)
    return {
        "questions": sum(map(len, groups)),
        "errors": [
            sum(row[i] == "0" for g in groups for row in g) for i in range(len(ARMS))
        ],
        "macro": [
            statistics.mean(sum(row[i] == "1" for row in g) / len(g) for g in groups)
            for i in range(len(ARMS))
        ],
        "errors_by_category": categories,
        "comparisons": {
            f"{ARMS[a]}_to_{ARMS[b]}": compare(groups, a, b) | interval(groups, a, b)
            for a, b in PAIRS
        },
        "archive_repeat": compare(groups, len(ARMS), 0) | {"scores_changed": changed},
    }


def audit(report):
    batches_per_arm = sum(
        (n + locomo.GROUP - 1) // locomo.GROUP for n in locomo.SIZES.values()
    )
    if (
        report["model"] != MODEL
        or type(report["requests"]) is not int
        or not batches_per_arm <= report["requests"] <= batches_per_arm * len(ARMS)
        or type(report["input_tokens"]) is not int
        or report["input_tokens"] < report["requests"]
        or report["arms"] != ARMS
        or not re.fullmatch("[a-f0-9]{64}", report["manifest_sha256"])
        or summarize(report["conversations"]) != report["summary"]
    ):
        raise ValueError("inconsistent Clef results")
    return report["summary"]


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    sub = cli.add_subparsers(dest="stage", required=True)
    for command in ("export", "score"):
        parser = sub.add_parser(command)
        for name in ("data", "replay", "work", "jobs"):
            parser.add_argument(name, type=Path)
    sub.add_parser("audit").add_argument(
        "report", nargs="?", type=Path, default=Path(__file__).with_suffix(".json")
    )
    args = cli.parse_args()
    if args.stage == "audit":
        result = audit(json.loads(args.report.read_bytes()))
    else:
        result = run(
            args.data, args.replay, args.work, args.jobs, args.stage == "export"
        )
    raw = json.dumps(result, indent=2, allow_nan=False)
    # Keep nine probabilities on one line per question in the public score file.
    print(
        re.sub(
            r"\[(?:\s*[\d.e+-]+,){8}\s*[\d.e+-]+\s*\]",
            lambda match: json.dumps(json.loads(match[0]), separators=(",", ":")),
            raw,
        )
    )


if __name__ == "__main__":
    main()
