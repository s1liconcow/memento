"""Find the conversations that answer LongMemEval questions, through the MCP write and search tools.

Scores follow the retrieval metrics of the LongMemEval authors, for whole sessions. The
30 questions without an answer have no target and are left out. Session names are opaque,
because the published ones mark the answers.
"""

import argparse
import hashlib
import json
import re
import statistics
import tempfile
import time
from concurrent.futures import ProcessPoolExecutor
from math import log2
from pathlib import Path

import client

SHA = "d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442"
CUTOFFS = (3, 5, 10, 20)


def halves(questions):
    """Split each question type in two by a hash of the question ID."""
    kinds = {}
    for q in questions:
        kinds.setdefault(q["question_type"], []).append(q["question_id"])
    first = set()
    for ids in kinds.values():
        ids.sort(key=lambda i: hashlib.sha256(i.encode()).hexdigest())
        first.update(ids[: len(ids) // 2])
    return first


def turns(q):
    for i, session in enumerate(q["haystack_sessions"]):
        for j, turn in enumerate(session):
            if turn["content"].strip():
                text = f"{turn['role'].capitalize()}: {turn['content']}"
                yield {
                    "id": f"s{i}-{j}",
                    "kind": "episode",
                    "session": f"s{i}",
                    "text": text[:60000],
                }


def run(task):
    q, embedder, results, tokens = task
    targets = {
        f"s{i}"
        for i, name in enumerate(q["haystack_session_ids"])
        if name in q["answer_session_ids"]
    }
    with tempfile.TemporaryDirectory() as tmp:
        cfg = Path(tmp) / "view.json"
        client.fixture_view(cfg)
        view = json.loads(cfg.read_text())
        view["projects"][0]["writable"] = True
        if embedder:
            view["dialogue"] = embedder
        cfg.write_text(json.dumps(view))
        with client.session(cfg, True) as c:
            rows = list(turns(q))
            for i in range(0, len(rows), 256):
                c.call("write", batch=str(i), rows=rows[i : i + 256])
            # The first search embeds the turns, so it is not timed.
            c.call("search", query="warm", sessions=True)
            start = time.perf_counter()
            reply = c.call(
                "search",
                query=q["question"],
                sessions=True,
                k=results,
                tokens=tokens,
            )
            ms = (time.perf_counter() - start) * 1000
    found = re.findall(r"^#\d+ test episode +uid=(s\d+)-\d+", reply, re.MULTILINE)
    assert len(found) == len(set(found)) and len(found) >= min(
        results, len(q["haystack_sessions"])
    ) * bool(embedder)
    return {
        "id": q["question_id"],
        "type": q["question_type"],
        "ranks": sorted(found.index(t) + 1 if t in found else 0 for t in targets),
        "ms": round(ms, 2),
    }


def gain(positions):
    """The authors' DCG, which gives the first two places the same weight."""
    return sum(1 if p < 2 else 1 / log2(p) for p in positions)


def score(rows, results):
    out = {"questions": len(rows)}
    for k in [k for k in CUTOFFS if k <= results]:
        hits = [[r for r in row["ranks"] if 0 < r <= k] for row in rows]
        sizes = [len(row["ranks"]) for row in rows]
        mean = lambda values: round(100 * sum(values) / len(rows), 2)
        out[f"recall_all@{k}"] = mean(len(h) == n for h, n in zip(hits, sizes))
        out[f"recall_any@{k}"] = mean(bool(h) for h in hits)
        out[f"recall_part@{k}"] = mean(len(h) / n for h, n in zip(hits, sizes))
        out[f"ndcg@{k}"] = mean(
            gain(h) / gain(range(1, min(k, n) + 1)) for h, n in zip(hits, sizes)
        )
    out["median_ms"] = round(statistics.median(r["ms"] for r in rows), 1)
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("data", type=Path, help="longmemeval_s_cleaned.json")
    p.add_argument("--dialogue", help="folder with the embedding model")
    p.add_argument("--half", choices=["tuning", "test", "both"], default="both")
    p.add_argument("--results", type=int, default=10)
    p.add_argument("--tokens", type=int, default=4096)
    p.add_argument("--jobs", type=int, default=1)
    p.add_argument("--output", type=Path)
    a = p.parse_args()
    raw = a.data.read_bytes()
    assert hashlib.sha256(raw).hexdigest() == SHA, "unexpected dataset version"
    questions = [q for q in json.loads(raw) if not q["question_id"].endswith("_abs")]
    tuning = halves(questions)
    if a.half != "both":
        questions = [
            q for q in questions if (q["question_id"] in tuning) == (a.half == "tuning")
        ]
    with ProcessPoolExecutor(a.jobs) as pool:
        rows = list(
            pool.map(run, ((q, a.dialogue, a.results, a.tokens) for q in questions))
        )
    parts = {
        "tuning": [r for r in rows if r["id"] in tuning],
        "test": [r for r in rows if r["id"] not in tuning],
        "both": rows,
    }
    summary = {name: score(part, a.results) for name, part in parts.items() if part}
    print(json.dumps(summary, indent=2))
    if a.output:
        a.output.write_text(json.dumps({"summary": summary, "rows": rows}) + "\n")


if __name__ == "__main__":
    main()
