"""Repeatable local scale probe. Generates standard am1 blocks, then uses the real MCP server."""

import argparse
import concurrent.futures
import hashlib
import json
import math
import os
import platform
import statistics
import tempfile
import time
import zlib
from pathlib import Path

from client import BIN, cli, session


def sha(b):
    return hashlib.sha256(b).hexdigest()


def encode(row):
    return json.dumps(row, sort_keys=True, separators=(",", ":")).encode()


def generate(root, n, per):
    projects = []
    topics = (
        "checkout",
        "billing",
        "receipts",
        "reporting",
        "catalog",
        "observability",
        "monitoring",
        "replication",
        "events",
        "payments",
    )
    for i in range(n):
        project = f"p{i:04d}"
        team = f"t{i // 20:03d}"
        projects.append(
            {"id": project, "team": team, "depends_on": [f"p{(i + 21) % n:04d}"]}
        )
        scope = f"org/{team}/{project}"
        rows = [
            {
                "id": f"d{j}",
                "key": f"{project}.setting{j}",
                "kind": "decision",
                "source": f"design-{i}",
                "text": f"{topics[(j + i) % 10]} migration plan. Use runbook R{i:04d}X{j:03d} to roll region{(i + j) % 70} forward.",
            }
            for j in range(per)
        ]
        block = {
            "v": 1,
            "scope": scope,
            "seq": 1,
            "at": 1700000000,
            "bid": "bootstrap",
            "parent": "",
            "digest": sha(encode(rows)),
            "rows": rows,
        }
        data = zlib.compress(encode(block), 3)
        digest = sha(data)
        key = sha(scope.encode())
        obj = root / "objects" / ("am1-" + key)
        (obj / "blocks").mkdir(parents=True)
        (obj / "blocks" / digest).write_bytes(data)
        (obj / "HEAD").write_bytes(
            encode({"v": 1, "seq": 1, "block": digest, "scope": key})
        )
    cfg = root / "config.json"
    cfg.write_text(
        json.dumps(
            {
                "organization": "org",
                "principal": "bench",
                "active": "p0000",
                "projects": projects,
                "objects": str(root / "objects"),
                "cache": str(root / "cache"),
            }
        )
    )
    return cfg


def summary(times):
    return {
        "n": len(times),
        "p50_ms": round(statistics.median(times), 3),
        "p95_ms": round(sorted(times)[math.ceil(len(times) * 0.95) - 1], 3),
        "max_ms": round(max(times), 3),
    }


def measure(c, n, fn):
    values = []
    for i in range(n):
        start = time.perf_counter()
        fn(c, i)
        values.append((time.perf_counter() - start) * 1000)
    return summary(values)


def run(root, args):
    n, per = args.projects, args.per_project
    cfg = generate(root, n, per)
    meta = {
        "projects": n,
        "teams": math.ceil(n / 20),
        "memories": n * per,
        "platform": platform.system() + " " + platform.machine(),
        "cpus": os.cpu_count(),
        "binary_bytes": BIN.stat().st_size,
    }

    def rare(c, i):
        p = (i * 427) % n
        term = f"R{p:04d}X{i % per:03d}"
        result = c.call("search", query=term, tokens=200, k=3)
        assert term in result, (term, result)

    def exact(c, i):
        p = f"p{(i * 427) % n:04d}"
        key = f"{p}.setting{i % per}"
        assert key in c.call("get", project=p, key=key, tokens=200)

    def topic(c, i):
        assert "No matches" not in c.call(
            "search",
            query=["checkout", "receipts", "replication", "catalog"][i % 4],
            tokens=220,
            k=4,
        )

    start = time.perf_counter()
    cli(cfg, "sync")
    meta["restore_s"] = round(time.perf_counter() - start, 3)
    meta["cache_bytes"] = sum(p.stat().st_size for p in root.rglob("*.sqlite*"))
    with session(cfg) as c:
        page = json.loads(c.call("stats"))
        assert len(page["projects"]) <= 12 and page["total"] == n
        assert (
            sum(p["memories"] for p in json.loads(cli(cfg, "stats"))["projects"])
            == n * per
        )
        rare(c, 0)
        meta["get"] = measure(c, 200, exact)
        meta["rare"] = measure(c, 150, rare)
        meta["topic_10pct"] = measure(c, 40, topic)
    print(meta, flush=True)

    def worker(i):
        with session(cfg) as c:
            rare(c, i)
            barrier.wait(timeout=60)
            return measure(c, 50, lambda c, j: rare(c, i * 50 + j))

    import threading

    t = []
    barrier = threading.Barrier(
        args.workers, action=lambda: t.append(time.perf_counter())
    )
    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
        stats = list(pool.map(worker, range(args.workers)))
    meta.update(
        workers=args.workers,
        queries=args.workers * 50,
        concurrent_rare_qps=round(50 * args.workers / (time.perf_counter() - t[0]), 1),
        slowest_worker_p95_ms=max(x["p95_ms"] for x in stats),
    )
    print(meta, flush=True)
    args.output.write_text(json.dumps(meta, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--projects", type=int, default=2000)
    parser.add_argument("--per-project", type=int, default=50)
    parser.add_argument("--workers", type=int, default=8)
    parser.add_argument("--output", type=Path, default=Path("scale.json"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as root:
        run(Path(root).resolve(), args)
