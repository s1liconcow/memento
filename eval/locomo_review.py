"""Reproduce ranked and independently reviewed answers using the private LoCoMo replay.

The preparation step reads dated messages, questions and frozen reader drafts only.
Keep reviewer inputs, revisions, and grading data in separate directories.
"""

import argparse
import json
import sys
from concurrent.futures import ProcessPoolExecutor
from datetime import datetime
from pathlib import Path

import locomo

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "examples"))
from answer_review import answer_tsv, prepare, timeline, write_new
from grounding import (
    checklist,
    merge_reviews,
    parse_reviews,
    render,
    retain,
    starting_sources,
)

# The answer generator reads only the draft manifest, never the score files.
DRAFT_SHA256 = {
    "conv-26": "473467c989e3967d9538b2b149125ce76f6a00c8dc7a2fa405def673474ef55a",
    "conv-30": "7e297c2cbf169e1ca85c33a2d2b4850b3c37b72d381a302a7d378119e7c5bd93",
    "conv-41": "4553c055c7c5aeb58df5340f4eb06d049ad67cee7d8382fa37c6d02f0ee6fe10",
    "conv-42": "6b5bf983bac9aab1ea675e826a1dcc09022c3f5186e21d7f601ea470ec864a23",
    "conv-43": "f1ad777ea821cd37f18a4b07e898fbc4fb306a5c1c2fa6a23657e6d359e3f3bf",
    "conv-44": "b5c6b96bc121eb879f087aa62578b16e8211466bec667facdf1ec84cc57b2686",
    "conv-47": "2ff5d28459ff27719e88a8afc256cd4f5ceac43ecfa6b5d7a8fa106638286474",
    "conv-48": "9ea3b3999142d570a936e94d6b0245fccc57095e9a77da7124d96debb48e0bc7",
    "conv-49": "3c04bf119db5b26d3af8a2904cfc5facdc1d9ddd528b4f4c7a9eb5d74e939f5b",
    "conv-50": "e81acc56714f673a3c7b59971fdad5dd0ec1a728e05ae23eacfe81c8397145a5",
}


def inputs(sample, replay):
    sid = sample["sample_id"]
    expected = DRAFT_SHA256[sid]
    if locomo.digest((replay / "answers" / f"{sid}.tsv").read_bytes()) != expected:
        raise ValueError(f"unexpected draft answers for {sid}")
    drafts = locomo.read_answers(sample, replay)
    questions = locomo.questions(sample)
    pairs = [(questions[i]["question"], drafts[i]) for i in locomo.order(sample)]
    turns = []
    conversation = sample["conversation"]
    for n, messages in locomo.turns(conversation):
        when = datetime.strptime(
            conversation[f"session_{n}_date_time"], "%I:%M %p on %d %B, %Y"
        )
        turns.extend(
            {
                "id": m["dia_id"],
                "at": when.isoformat(),
                "speaker": m["speaker"],
                "text": m["text"],
                "caption": m.get("blip_caption"),
            }
            for m in messages
        )
    return {"turns": turns, "pairs": pairs}


def first(args):
    sid, data, model, root = args
    history, questions, results, trace = prepare(
        data, model, verbatim=True, preserve=False
    )
    write_new(root / "packs" / f"{sid}.txt", history)
    write_new(root / "packs" / f"{sid}.tsv", questions)
    write_new(root / "r1" / "answers" / f"{sid}.tsv", answer_tsv(results))
    write_new(root / "r1" / "traces" / f"{sid}.json", json.dumps(trace))
    return sid, len(results)


def second(sid, data, reviews, root):
    messages, history, _ = timeline(data["turns"], verbatim=True)
    if history != (root / "packs" / f"{sid}.txt").read_text():
        raise ValueError(f"changed timeline for {sid}")
    rows = (root / "packs" / f"{sid}.tsv").read_text().splitlines()
    trace = json.loads((root / "r1" / "traces" / f"{sid}.json").read_bytes())
    for i, ((question, draft), row, ranked) in enumerate(
        zip(data["pairs"], rows, trace, strict=True), 1
    ):
        hints = ",".join(ranked["selected"])
        if row != f"{i}\t{question}\t{draft}\t{hints}":
            raise ValueError(f"changed reader input at {sid}/{i}")
    result = parse_reviews(
        (reviews / f"{sid}.tsv").read_text(), data["pairs"], messages
    )
    write_new(root / "r2" / "answers" / f"{sid}.tsv", answer_tsv(result))
    write_new(
        root / "r2" / "traces" / f"{sid}.json",
        json.dumps([{"selected": ids} for _, ids in result]),
    )
    return sid, len(result)


def complete(sid, data, root, reviews, checks):
    """Build the exploratory follow-up from the unmodified first search traces."""
    dest = root / "complete"
    messages, history, _ = timeline(data["turns"], verbatim=True)
    trace = json.loads((root / "r1" / "traces" / f"{sid}.json").read_bytes())
    ranked = []
    for (question, draft), row in zip(data["pairs"], trace, strict=True):
        prior = starting_sources(
            question, messages, row["question_hits"], row["combined_hits"]
        )
        updated = retain(question, draft, row["selected"], prior)
        ranked.append((render(draft, updated, messages), updated))
    selected = [ids for _, ids in ranked]
    proposed = (reviews / f"{sid}.tsv").read_text()
    tasks = checklist(data["pairs"], selected, proposed, messages)
    write_new(dest / "r1" / "answers" / f"{sid}.tsv", answer_tsv(ranked))
    write_new(
        dest / "r1" / "traces" / f"{sid}.json",
        json.dumps([{"selected": ids} for ids in selected]),
    )
    write_new(dest / "packs" / f"{sid}.txt", history)
    write_new(
        dest / "packs" / f"{sid}.tsv",
        "".join(
            f"{n}\t{q}\t{draft}\t{','.join(ids)}\n"
            for n, ((q, draft), ids) in enumerate(
                zip(data["pairs"], selected, strict=True), 1
            )
        ),
    )
    write_new(dest / "lists" / f"{sid}.tsv", "".join(tasks.values()))
    if checks is not None:
        final = merge_reviews(
            data["pairs"],
            selected,
            proposed,
            (checks / f"{sid}.tsv").read_text(),
            messages,
        )
        write_new(dest / "reviews" / f"{sid}.tsv", final)
        second(sid, data, dest / "reviews", dest)
    return sid, len(tasks)


def export(sample, archive, root):
    """Keep the original SOLO messages and group boundaries, dropping unused controls."""
    for arm in ("r1", "r2"):
        for i, (path, _, body) in enumerate(
            locomo.requests(sample, archive, root / arm, True)
        ):
            if i % 2 == 0:
                write_new(path, json.dumps(body, ensure_ascii=False))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("prepare", "review", "complete", "export"):
        cmd = commands.add_parser(name)
        cmd.add_argument("dataset", type=Path)
        cmd.add_argument("out", type=Path)
        if name != "export":
            cmd.add_argument("replay", type=Path)
        if name == "prepare":
            cmd.add_argument("model", type=Path)
            cmd.add_argument("--jobs", type=int, default=1, choices=range(1, 11))
        elif name in {"review", "complete"}:
            cmd.add_argument("reviews", type=Path)
            if name == "complete":
                cmd.add_argument("--checks", type=Path)
        else:
            cmd.add_argument("archive", type=Path)
    args = parser.parse_args()
    data = locomo.pinned(args.dataset, locomo.DATA)
    args.out.mkdir(parents=True, mode=0o700, exist_ok=True)
    if args.command == "export":
        archive = locomo.pinned(args.archive, locomo.ARCHIVE)
        for sample in data:
            export(sample, archive, args.out)
        return
    cases = [(g["sample_id"], inputs(g, args.replay)) for g in data]
    if args.command == "prepare":
        tasks = [(sid, d, args.model, args.out) for sid, d in cases]
        with ProcessPoolExecutor(max_workers=args.jobs) as pool:
            for sid, n in pool.map(first, tasks):
                print(sid, n, flush=True)
    elif args.command == "complete":
        for sid, d in cases:
            print(*complete(sid, d, args.out, args.reviews, args.checks))
    else:
        for sid, d in cases:
            print(*second(sid, d, args.reviews, args.out))


if __name__ == "__main__":
    main()
