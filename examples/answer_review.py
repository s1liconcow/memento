"""Ground draft answers against a dated conversation using an isolated Memento store.

The JSON input has two lists, turns and pairs. See answer-review.md.
Only the current conversation is indexed. All outputs contain private material.
"""

import argparse
import json
import os
import re
import sys
import tempfile
from datetime import datetime
from pathlib import Path

from evidence import ground_drafts
from grounding import (
    checklist,
    merge_reviews,
    parse_reviews,
    render,
    retain,
    select,
    starting_sources,
)

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "eval"))
from client import fixture_view, session


def check_text(value):
    if (
        not isinstance(value, str)
        or not value.strip()
        or value.splitlines() != [value]
        or any(c in value for c in "\r\n\t")
    ):
        raise ValueError("expected a nonempty single-line field")
    return value


def checked_pairs(pairs):
    if not isinstance(pairs, list) or not pairs:
        raise ValueError("expected a list of drafts")
    checked = []
    for pair in pairs:
        if not isinstance(pair, (list, tuple)) or len(pair) != 2:
            raise ValueError("each entry must contain a question and a draft")
        checked.append((check_text(pair[0]), check_text(pair[1])))
    return checked


def timeline(turns, *, verbatim=False):
    """Prepare a message map, chronological transcript, and private MCP documents."""
    messages = {}
    history = []
    groups = []
    for turn in turns:
        uid = turn["id"]
        if not re.fullmatch(r"[a-zA-Z0-9_.:-]{1,256}", uid) or uid in messages:
            raise ValueError("expected a unique, compact source ID")
        date_time = datetime.fromisoformat(turn["at"])
        if groups and date_time < datetime.fromisoformat(groups[-1][0]):
            raise ValueError("expected chronological turns")
        stamp = f"{date_time.day} {date_time:%B %Y}"
        if not groups or groups[-1][0] != turn["at"]:
            history.append(f"\n{date_time:%A %d %B %Y} ({date_time:%H:%M})")
            groups.append((turn["at"], []))
        speaker = check_text(turn["speaker"])
        text = turn["text"]
        if not isinstance(text, str) or not text.strip():
            raise ValueError("expected nonempty turn text")
        caption = turn.get("caption") or ""
        if caption:
            check_text(caption)
        message = {"speaker": speaker, "text": text, "blip_caption": caption}
        messages[uid] = (stamp, message)
        body = f"{speaker}: {text}" + (f" [Image: {caption}]" if caption else "")
        shown = body if verbatim else " ".join(body.splitlines())
        history.append(f"{uid} {shown}")
        groups[-1][1].append({"id": uid, "kind": "episode", "text": body})
    if not messages:
        raise ValueError("empty transcript")
    return messages, "\n".join(history) + "\n", groups


def rank(groups, pairs, model):
    """Use the MCP client's normal search twice with identical retrieval budgets."""
    with tempfile.TemporaryDirectory() as tmp:
        cfg = Path(tmp) / "view.json"
        fixture_view(cfg)
        config = json.loads(cfg.read_text())
        config["projects"][0]["writable"] = True
        if model:
            config["model"] = str(model.resolve(strict=True))
        cfg.write_text(json.dumps(config))
        with session(cfg, True) as client:
            for n, (_, group) in enumerate(groups, 1):
                for i in range(0, len(group), 256):
                    client.call(
                        "write", batch=f"session_{n}-{i}", rows=group[i : i + 256]
                    )
            for question, draft in pairs:
                hits = []
                for query in (question, f"{question} {draft}"):
                    reply = client.call("search", query=query, k=10, tokens=1800)
                    hits.append(
                        re.findall(
                            r"^#\d+ test episode +uid=(\S+)", reply, re.MULTILINE
                        )
                    )
                yield hits


def write_new(path, text):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    raw = text.encode("utf-8") if isinstance(text, str) else text
    if path.is_symlink():
        raise ValueError("refusing to follow an output symlink")
    if path.exists():
        if path.read_bytes() != raw:
            raise ValueError(f"refusing to overwrite changed file {path}")
        return
    with os.fdopen(
        os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb"
    ) as stream:
        stream.write(raw)


def answer_tsv(rows):
    return "".join(f"{n}\t{text}\n" for n, (text, _) in enumerate(rows, 1))


def prepare(data, model, *, verbatim=False, preserve=True):
    messages, history, groups = timeline(data["turns"], verbatim=verbatim)
    pairs = checked_pairs(data["pairs"])
    results, review, trace = [], [], []
    for i, ((question, draft), (hits, combined)) in enumerate(
        zip(pairs, rank(groups, pairs, model), strict=True), 1
    ):
        ids = select(question, draft, messages, hits, combined, limit=2)
        if preserve:
            ids = retain(
                question,
                draft,
                ids,
                starting_sources(question, messages, hits, combined),
            )
        results.append((render(draft, ids, messages), ids))
        review.append(f"{i}\t{question}\t{draft}\t{','.join(ids)}\n")
        trace.append(
            {"question_hits": hits, "combined_hits": combined, "selected": ids}
        )
    return history, "".join(review), results, trace


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--model", type=Path, help="local Potion Code v2 directory")
    parser.add_argument(
        "--review", type=Path, help="apply a reader's TSV against the same input"
    )
    parser.add_argument(
        "--check", type=Path, help="apply the optional list-completeness review"
    )
    args = parser.parse_args()
    if args.check and not args.review:
        parser.error("--check requires --review")
    raw = args.input.read_bytes()
    data = json.loads(raw)
    out = args.out
    out.mkdir(mode=0o700, parents=True, exist_ok=True)
    if out.stat().st_mode & 0o077:
        raise ValueError("use a private output directory (mode 0700)")
    if out.is_symlink():
        raise ValueError("refusing to use a symlink as the private output directory")
    if args.review:
        if (out / "input.json").read_bytes() != raw:
            raise ValueError("review must use the original input")
        messages, _, _ = timeline(data["turns"])
        pairs = checked_pairs(data["pairs"])
        proposed = args.review.read_text()
        selected = [
            row["selected"] for row in json.loads((out / "trace.json").read_bytes())
        ]
        to_check = checklist(pairs, selected, proposed, messages)
        write_new(out / "check.tsv", "".join(to_check.values()))
        write_new(out / "review.tsv", proposed)
        write_new(
            out / "reviewed.tsv", answer_tsv(parse_reviews(proposed, pairs, messages))
        )
        if args.check:
            result = merge_reviews(
                pairs, selected, proposed, args.check.read_text(), messages
            )
            final = parse_reviews(result, pairs, messages)
            write_new(out / "final.tsv", answer_tsv(final))
            supported = ground_drafts(
                pairs, [ids for _, ids in final], messages, reviewed=True
            )
            write_new(out / "supported.tsv", answer_tsv(supported))
    else:
        history, questions, rows, trace = prepare(data, args.model)
        write_new(out / "input.json", raw)
        write_new(out / "timeline.txt", history)
        write_new(out / "questions.tsv", questions)
        write_new(out / "answers.tsv", answer_tsv(rows))
        write_new(out / "trace.json", json.dumps(trace, indent=2) + "\n")
        messages, _, _ = timeline(data["turns"])
        focused = ground_drafts(data["pairs"], [ids for _, ids in rows], messages)
        write_new(out / "focused.tsv", answer_tsv(focused))
        write_new(out / "focused.json", json.dumps([ids for _, ids in focused]) + "\n")


if __name__ == "__main__":
    main()
