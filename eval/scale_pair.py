"""Pair the existing scale.py topic workload against one frozen fixture."""

import argparse
import hashlib
import json
import os
import random
import re
import statistics
import time
from pathlib import Path

import client
import scale


PROJECTS = 2000
PER_PROJECT = 50
TOPICS = ("checkout", "receipts", "replication", "catalog")
REQUESTS = 40


def select_binary(path):
    client.BIN = Path(path).resolve(strict=True)


def prepare_fixture(root, baseline):
    select_binary(baseline)
    root = root.resolve()
    root.mkdir(parents=True, exist_ok=False)
    cfg = scale.generate(root, PROJECTS, PER_PROJECT)
    start = time.perf_counter()
    client.cli(cfg, "sync")
    elapsed = time.perf_counter() - start
    status = json.loads(client.cli(cfg, "status"))
    if sum(p["memories"] for p in status["projects"]) != PROJECTS * PER_PROJECT:
        raise ValueError("original binary did not sync the complete scale fixture")
    print(json.dumps({"fixture": str(cfg), "sync_s": elapsed}))


def fixture_state(cfg):
    cache = Path(json.loads(cfg.read_text())["cache"])
    dbs = list(cache.glob("*/graph.sqlite"))
    if len(dbs) != 1:
        raise ValueError("expected exactly one pre-synced graph.sqlite")
    wal = dbs[0].with_name("graph.sqlite-wal")
    state = []
    for path in (cfg, dbs[0], wal):
        if not path.exists() and path == wal:
            continue
        stat = path.stat()
        state.append((str(path), stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtime_ns))
    return state


def warm(c):
    page = json.loads(c.call("status"))
    if len(page["projects"]) > 12 or page["total"] != PROJECTS or page["write"]:
        raise ValueError("expected the read-only, pre-synced scale fixture")
    rare = "R0000X000"
    if rare not in c.call("search", query=rare, tokens=200, k=3):
        raise ValueError("missing rare warmup match")


def topic_arm(cfg):
    before = fixture_state(cfg)
    times = []
    replies = []
    with client.session(cfg) as c:
        warm(c)
        for i in range(REQUESTS):
            start = time.perf_counter()
            reply = c.call("search", query=TOPICS[i % len(TOPICS)], tokens=220, k=4)
            if not reply or "No matches" in reply:
                raise ValueError("missing scale topic matches")
            times.append((time.perf_counter() - start) * 1000)
            replies.append(reply)
    if fixture_state(cfg) != before:
        raise ValueError("an MCP arm modified the synchronized fixture")
    fingerprint = hashlib.sha256(scale.encode(replies)).hexdigest()
    return {
        "ok": True,
        "value": statistics.median(times),
        "fingerprint": fingerprint,
        "samples_ms": times,
    }


def check_fresh_cases(c, rng, checked):
    distinct_topics = (
        "billing", "reporting", "observability", "monitoring", "events", "payments",
    )
    handles = re.compile(r"^#(\d+)", re.MULTILINE)
    projects = re.compile(r"^#\d+ (p\d{4}) ", re.MULTILINE)
    seen_queries = set()

    def check(category, tool, args, *, match=None, empty=False):
        if tool == "search":
            query = args["query"]
            if query in seen_queries or query in TOPICS or query == "R0000X000":
                raise ValueError(f"search guardrail repeats query {query!r}")
            seen_queries.add(query)
        start = time.perf_counter()
        reply = c.call(tool, **args)
        elapsed = (time.perf_counter() - start) * 1000
        if not reply or (reply == "No matches") != empty or (match and match not in reply):
            raise ValueError(f"unexpected {tool} reply for {args}: {reply}")
        ids = [int(value) for value in handles.findall(reply)]
        if tool == "search":
            if set(ids).intersection(args.get("exclude", ())) or len(ids) > args.get("k", 8):
                raise ValueError(f"search did not apply k/exclude for {args}")
        returned_projects = set(projects.findall(reply))
        if tool == "search" and args.get("project") and returned_projects - {args["project"]}:
            raise ValueError(f"search escaped its project filter for {args}")
        if args.get("scope") == "project" and returned_projects - {"p0000"}:
            raise ValueError(f"search escaped the active project for {args}")
        if args.get("scope") == "team" and any(int(p[1:]) >= 20 for p in returned_projects):
            raise ValueError(f"search escaped the active team for {args}")
        checked.append({
            "category": category,
            "tool": tool,
            "args": args,
            "ms": elapsed,
            "fingerprint": hashlib.sha256(reply.encode()).hexdigest(),
        })
        return ids

    for i, query in enumerate(distinct_topics):
        check("unseen", "search", {"query": query, "tokens": 128 + i * 32, "k": i + 1})

    for i, region in enumerate(rng.sample(range(70), 24)):
        topic = rng.choice(distinct_topics)
        args = {
            "query": f"{topic} region{region} plan",
            "tokens": (48, 64, 128, 220, 720, 8192)[i % 6],
            "k": (1, 2, 5, 9, 16, 50)[i % 6],
            "detail": i % 2 == 0,
            "kind": (None, "all", "memory", "decision")[i % 4],
            "scope": ("org", "team", "project", "org")[i % 4],
        }
        if i % 4 == 3:
            args["project"] = f"p{rng.randrange(1, PROJECTS):04d}"
        check("unseen", "search", args)

    first_ids = check("unseen", "search", {"query": "migration", "k": 8, "tokens": 720})
    if len(first_ids) != 8:
        raise ValueError("expected eight handles to exercise the exclusion filter")
    check("unseen", "search", {
        "query": "migration plan",
        "kind": "memory",
        "k": 16,
        "tokens": 1100,
        "exclude": first_ids,
    })

    for query, kind in (("use runbook", "code"), ("zzqvaøžz", "all"), ("roll forward", "procedure")):
        check("unseen", "search", {"query": query, "kind": kind, "k": 3, "tokens": 90}, empty=True)

    for sample in rng.sample(range(1, PROJECTS * PER_PROJECT), 48):
        project, row = divmod(sample, PER_PROJECT)
        query = f"R{project:04d}X{row:03d}"
        key = f"p{project:04d}.setting{row}"
        check("rare", "search", {"query": query, "tokens": 200, "k": 3}, match=query)
        check("get", "get", {"project": f"p{project:04d}", "key": key, "tokens": 200}, match=key)


def guardrail_arm(cfg, seed):
    before = fixture_state(cfg)
    records = []
    with client.session(cfg) as c:
        warm(c)
        check_fresh_cases(c, random.Random(seed), records)
    if fixture_state(cfg) != before:
        raise ValueError("a guardrail arm modified the synchronized fixture")
    summaries = {
        category: scale.summary([call["ms"] for call in records if call["category"] == category])
        for category in ("unseen", "rare", "get")
    }
    digest = hashlib.sha256(scale.encode([call["fingerprint"] for call in records])).hexdigest()
    return {"ok": True, "fingerprint": digest, "summary": summaries, "calls": records}


def check_reference(reference, seed, result):
    prior = json.loads(reference.read_text())
    if prior["seed"] != seed or len(prior["calls"]) != len(result["calls"]):
        raise ValueError("reference guardrail report used a different workload")
    keys = ("tool", "args", "fingerprint")
    for expected, actual in zip(prior["calls"], result["calls"]):
        if any(expected[key] != actual[key] for key in keys):
            raise ValueError(f"guardrail mismatch for {actual['tool']} {actual['args']}")


def save_raw(directory, seed, result):
    directory.mkdir(parents=True, exist_ok=True)
    target_tag = hashlib.sha256(os.fsencode(client.BIN)).hexdigest()[:12]
    path = directory / f"{seed}-{client.BIN.name}-{target_tag}.json"
    with path.open("x", encoding="utf-8") as file:
        json.dump(dict(result, seed=seed, target=str(client.BIN)), file, allow_nan=False)
        file.write("\n")
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--prepare", type=Path, metavar="NEW_FIXTURE_DIRECTORY")
    mode.add_argument("--fixture", type=Path, metavar="CONFIG_JSON")
    mode.add_argument("--guardrails", type=Path, metavar="CONFIG_JSON")
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--raw-dir", type=Path, help="Save each arm's individual latencies")
    parser.add_argument("--reference", type=Path, help="Compare a guardrail arm with this raw report")
    args = parser.parse_args()
    if args.prepare:
        if args.baseline is None:
            parser.error("--prepare requires --baseline")
        prepare_fixture(args.prepare, args.baseline)
        return
    if args.baseline is not None:
        parser.error("--baseline requires --prepare")
    select_binary(os.environ["ENSEMBLE_TARGET"])
    seed = int(os.environ["ENSEMBLE_SEED"])
    scratch = Path(os.environ["ENSEMBLE_TMP"]).resolve(strict=True)
    if not scratch.is_dir():
        raise ValueError("expected an isolated runner scratch directory")
    if args.guardrails:
        if args.raw_dir is None:
            parser.error("--guardrails requires --raw-dir")
        result = guardrail_arm(args.guardrails.resolve(strict=True), seed)
        output = save_raw(args.raw_dir, seed, result)
        if args.reference:
            check_reference(args.reference, seed, result)
        print(json.dumps({
            "ok": result["ok"],
            "summary": result["summary"],
            "fingerprint": result["fingerprint"],
            "raw": str(output),
        }))
        return
    if args.reference:
        parser.error("--reference requires --guardrails")
    result = topic_arm(args.fixture.resolve(strict=True))
    if args.raw_dir:
        save_raw(args.raw_dir, seed, result)
    print(json.dumps(result, allow_nan=False))


if __name__ == "__main__":
    main()
