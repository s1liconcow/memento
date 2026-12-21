"""Compare retrieval with the same model and top-k. See eval/README.md for inputs."""

import argparse
import hashlib
import json
import re
import statistics
import subprocess
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor
from contextlib import contextmanager
from itertools import groupby
from pathlib import Path
from threading import Lock

from client import BIN, fixture_view, session
from cosqa import fetch

SYSTEMS = ("memento", "insight", "resurface", "dense")
REFERENCES = {
    "insight": (
        "insight/src/insightmem",
        "db4e45b234a5eb18fc10d65585ddd9a9cb479477036035afbc41e9decf6debb3",
    ),
    "resurface": (
        "resurface/core",
        "c3b9bb28da8189028d9f3597633fa4ddc955e75c1923ad8b1a0c073e836ae89f",
    ),
}


def check_source(data, system):
    """Check the runtime Python sources against the published revisions."""
    folder, digest = REFERENCES[system]
    root = data / folder
    h = hashlib.sha256()
    for file in sorted(root.rglob("*.py")):
        if "tests" not in file.relative_to(root).parts:
            h.update(file.relative_to(root).as_posix().encode() + b"\0")
            h.update(hashlib.sha256(file.read_bytes()).digest())
    if h.hexdigest() != digest:
        raise ValueError(f"Missing or changed {system} source tree in {root}")


def corpora(data):
    (data / "cosqa").mkdir(exist_ok=True, parents=True)
    code = fetch(
        data / "cosqa",
        "code_idx_map.txt",
        "be8a910ca03cb9f1b38a0eba6dc8109eeb8040a40aaba1a467a7b8426d261f3f",
    )
    test = fetch(
        data / "cosqa",
        "cosqa-retrieval-test-500.json",
        "27d3552b2e7dd86cf9f9a0b3c135e6777d4faafa9c29fb1b9b01ece945974ad6",
    )
    assert len(code) == len(set(code.values())) == 6267 and len(test) == 500
    assert all(code[q["code"]] == q["retrieval_idx"] for q in test)
    yield (
        "cosqa",
        [(str(i), "code", body) for body, i in code.items()],
        [(q["doc"], {str(q["retrieval_idx"])}) for q in test],
    )

    raw = (data / "locomo10.json").read_bytes()
    assert hashlib.sha256(raw).hexdigest() == (
        "79fa87e90f04081343b8c8debecb80a9a6842b76a7aa537dc9fdf651ea698ff4"
    )
    for g in json.loads(raw):
        docs = [
            (turn["dia_id"], key, turn["speaker"] + ": " + turn["text"])
            for key, turns in g["conversation"].items()
            if isinstance(turns, list)
            for turn in turns
        ]
        ids = {uid for uid, _, _ in docs}
        assert len(ids) == len(docs)
        questions = []
        for q in g["qa"]:
            if q["category"] not in (1, 2, 3, 4):
                continue
            # A few fields contain multiple IDs, extra colons or leading zeros.
            gold = {
                f"D{int(a)}:{int(b)}"
                for a, b in re.findall(r"D:?(\d+):(\d+)", " ".join(q["evidence"]))
            }
            if gold & ids:
                questions.append((q["question"], gold & ids))
        yield g["sample_id"], docs, questions


def batches(docs):
    for sid, group in groupby(docs, lambda doc: doc[1]):
        group = list(group)
        for i in range(0, len(group), 256):
            yield f"{sid}-{i}", sid, group[i : i + 256]


class Potion:
    """Both reference APIs consume the same normalized production vectors."""

    model_name = "potion-code-v2:256"
    dim = 256

    def __init__(self, proc):
        self.proc = proc
        self.lock = Lock()

    def encode_documents(self, texts):
        import numpy as np

        with self.lock:
            self.proc.stdin.write(json.dumps(texts) + "\n")
            self.proc.stdin.flush()
            v = np.asarray(json.loads(self.proc.stdout.readline()), dtype=np.float32)
        assert v.shape == (len(texts), self.dim)
        norms = np.linalg.norm(v, axis=1, keepdims=True)
        assert (norms > 0).all()
        return v / norms

    encode_queries = encode_documents

    def embed(self, texts, timeout_s=None):
        return self.encode_documents(texts).tolist()


def insight(root, docs, encoder, role):
    from insightmem.coding.config import PROFILE_VERSION, stable_id
    from insightmem.coding.parse import chunk_spans
    from insightmem.coding.service import CodingMemoryService
    from insightmem.store import MemoryMessage

    service = CodingMemoryService(root / "i.db", encoder)
    # Recover original document IDs even for partial or merged source slices.
    source = {}
    cfg = service.config
    for bid, sid, batch in batches(docs):
        service.add(bid, "p", sid, [MemoryMessage(role, d[2]) for d in batch])
        for j, (uid, _, text) in enumerate(batch):
            mid = stable_id("message", "p", bid, j)
            spans = chunk_spans(
                text, cfg.chunk_units, cfg.overlap_units, cfg.max_chunk_chars
            )
            for idx, (start, end) in enumerate(spans):
                source[stable_id("chunk", mid, start, end, PROFILE_VERSION)] = uid
                for _, stop in spans[idx + 1 :]:
                    source[stable_id("evidence-v1", [(mid, start, stop)])] = uid
    return lambda q: [source[hit.id] for hit in service.search("p", q, 10)]


def resurface(root, docs, encoder):
    import core

    db = core.build(
        core.CoreConfig(
            db_path=str(root / "r.db"),
            paths=("keyword", "dense"),
            embedder=encoder,
            group_by_session=False,
        )
    )
    for bid, sid, batch in batches(docs):
        db.write([core.Record(*d) for d in batch], space_id="p", batch_id=bid)
    assert not db.missing_vector_records("p")

    def search(query):
        hits = db.search(query, space_id="p", top_k=10)
        assert any("dense" in h.path_scores for h in hits)
        return [h.record_id for h in hits]

    return search


def dense(docs, encoder):
    import numpy as np

    matrix = np.vstack(
        [
            encoder.encode_documents([d[2] for d in batch])
            for _, _, batch in batches(docs)
        ]
    )

    def search(query):
        scores = matrix @ encoder.encode_queries([query])[0]
        return [docs[i][0] for i in np.argsort(-scores, kind="stable")[:10]]

    return search


@contextmanager
def retriever(system, root, docs, model, code):
    if system == "memento":
        cfg = root / "view.json"
        fixture_view(cfg)
        profile = json.loads(cfg.read_text())
        profile["projects"][0]["writable"] = True
        profile["model"] = str(model)
        cfg.write_text(json.dumps(profile))
        kind = "code" if code else "episode"
        with session(cfg, True) as client:
            for bid, _, batch in batches(docs):
                rows = [{"id": i, "kind": kind, "text": t} for i, _, t in batch]
                client.call("write", batch=bid, rows=rows)

            def search(query):
                reply = client.call("search", query=query, k=10, tokens=1800)
                return re.findall(rf"^#\d+ test {kind} +uid=(\S+)", reply, re.MULTILINE)

            yield search
        return

    command = [BIN.parent / "examples/bench_embed", model]
    with subprocess.Popen(
        command, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as proc:
        encoder = Potion(proc)
        try:
            if system == "insight":
                yield insight(root, docs, encoder, "tool" if code else "user")
            elif system == "resurface":
                yield resurface(root, docs, encoder)
            else:
                yield dense(docs, encoder)
        finally:
            proc.stdin.close()
            assert proc.wait(timeout=30) == 0


def evaluate(system, data, model, name, docs, queries):
    if system in REFERENCES:
        package = str((data / REFERENCES[system][0]).parent)
        if package not in sys.path:
            sys.path.insert(0, package)
    ids = {d[0] for d in docs}
    ranks = []
    with (
        tempfile.TemporaryDirectory() as tmp,
        retriever(system, Path(tmp), docs, model, name == "cosqa") as search,
    ):
        for query, gold in queries:
            hits = search(query)
            assert 0 < len(hits) <= 10 and set(hits) <= ids, (system, name, hits)
            ranks.append(next((i for i, uid in enumerate(hits, 1) if uid in gold), 0))
    return ranks


def summary(ranks):
    return {
        "queries": len(ranks),
        **{f"hits{k}": sum(0 < r <= k for r in ranks) for k in (1, 5, 10)},
        "mrr10": round(statistics.mean(1 / r if r else 0 for r in ranks), 4),
    }


def save(path, results):
    # Keep each conversation on its own line for reviewable rank diffs.
    raw = json.dumps(results, indent=2)
    path.write_text(
        re.sub(r"\[[0-9,\s]+\]", lambda m: "".join(m[0].split()), raw) + "\n"
    )


def run(args):
    if not __debug__:
        raise SystemExit("Run the evaluator with assertions enabled")
    for system in args.systems:
        if system in REFERENCES:
            check_source(args.data, system)
    tasks = list(corpora(args.data.resolve()))
    assert len(tasks) == 11
    assert sum(len(d) for _, d, _ in tasks[1:]) == 5882
    assert sum(len(q) for _, _, q in tasks[1:]) == 1536
    results = {}
    for system in args.systems:
        ranks = {}
        with ProcessPoolExecutor(max_workers=args.jobs) as pool:
            for name, docs, questions in tasks:
                # Shard only queries. Each worker has its own complete store.
                n = args.jobs if system == "insight" and name == "cosqa" else 1
                futures = [
                    pool.submit(
                        evaluate,
                        system,
                        args.data.resolve(),
                        args.model.resolve(),
                        name,
                        docs,
                        questions[i::n],
                    )
                    for i in range(n)
                ]
                values = [None] * len(questions)
                for i, future in enumerate(futures):
                    values[i::n] = future.result()
                ranks[name] = values
                print(system, name, summary(values), flush=True)
        results[system] = {
            "cosqa": summary(ranks["cosqa"]),
            "locomo": summary(
                [r for name, rr in ranks.items() if name != "cosqa" for r in rr]
            ),
            "ranks": ranks,
        }
        print(system, "locomo", results[system]["locomo"], flush=True)
    save(args.output, results)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("data", type=Path)
    p.add_argument("model", type=Path)
    p.add_argument("--systems", nargs="+", choices=SYSTEMS, default=SYSTEMS)
    p.add_argument("--jobs", type=int, default=1)
    p.add_argument("--output", type=Path, required=True)
    run(p.parse_args())
