"""Measure real tool responses for the same code retrieval set in the fixed CoSQA corpus."""

import argparse
import hashlib
import json
import re
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

from client import session


def fetch(root, name, sha):
    path = root / name
    if not path.exists():
        subprocess.run(
            [
                "curl",
                "-fsSL",
                "--retry",
                "3",
                "https://raw.githubusercontent.com/Jun-jie-Huang/CoCLR/14ebcacf9e9bc3e7109102632bc63047876f27d2/data/search/"
                + name,
                "-o",
                path,
            ],
            check=True,
        )
    assert hashlib.sha256(path.read_bytes()).hexdigest() == sha
    return json.loads(path.read_bytes())


def run(args):
    data = args.data.resolve()
    data.mkdir(parents=True, exist_ok=True)
    code = fetch(
        data,
        "code_idx_map.txt",
        "be8a910ca03cb9f1b38a0eba6dc8109eeb8040a40aaba1a467a7b8426d261f3f",
    )
    digest = {
        "dev": "ccdfffee7ae1f1cf1a0406566a61c984f4fbce678c8ea108eedd03d11bff9518",
        "test": "27d3552b2e7dd86cf9f9a0b3c135e6777d4faafa9c29fb1b9b01ece945974ad6",
    }[args.split]
    questions = fetch(data, f"cosqa-retrieval-{args.split}-500.json", digest)
    docs = [{"id": str(i), "kind": "code", "text": body} for body, i in code.items()]
    assert (
        len(docs) == 6267
        and len(questions) == 500
        and all(code[q["code"]] == q["retrieval_idx"] for q in questions)
    )
    results = {}
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        cfg = d / "view.json"
        profile = {
            "organization": "bench",
            "principal": "offline",
            "active": "samples",
            "projects": [{"id": "samples", "team": "code", "writable": True}],
            "cache": str(d / "cache"),
            "objects": str(d / "objects"),
        }
        for label in ["lexical", "potion"]:
            if label == "potion":
                if not args.model:
                    break
                profile["model"] = str(args.model.resolve())
            cfg.write_text(json.dumps(profile))
            with session(cfg, True) as c:
                begin = time.perf_counter()
                for i in range(0, len(docs), 400):
                    c.call("write", batch=str(i), rows=docs[i : i + 400])
                c.call("search", query="warm up", k=10)
                setup = time.perf_counter() - begin
                ranks = []
                times = []
                for q in questions:
                    t = time.perf_counter()
                    s = c.call("search", query=q["doc"], tokens=1800, k=10)
                    times.append(1000 * (time.perf_counter() - t))
                    uids = [
                        int(i)
                        for i in re.findall(r"(?m)^#\d+ samples code\s+uid=(\d+)", s)
                    ]
                    target = q["retrieval_idx"]
                    ranks.append(uids.index(target) + 1 if target in uids else 0)
                results[label] = {
                    "split": args.split,
                    "documents": len(docs),
                    "questions": len(questions),
                    "hits1": ranks.count(1),
                    "hits10": sum(bool(v) for v in ranks),
                    "mrr10": round(
                        statistics.mean(1 / r if r else 0 for r in ranks), 4
                    ),
                    "p50_ms": round(statistics.median(times), 3),
                    "p95_ms": round(sorted(times)[474], 3),
                    "index_warm_s": round(setup, 2),
                }
                print(results[label], flush=True)
    args.output.write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("data", type=Path)
    p.add_argument("--model", type=Path)
    p.add_argument("--split", choices=["dev", "test"], default="dev")
    p.add_argument("--output", type=Path, default=Path("cosqa.json"))
    run(p.parse_args())
