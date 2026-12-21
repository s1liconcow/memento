"""Reproduce an offline *retrieval* experiment. No model API, never execute trace commands.
Inputs: the pinned Inferact JSON and ScaleAI default test parquet (see eval/README.md).
"""

import argparse
import concurrent.futures
import hashlib
import json
import re
import subprocess
import tarfile
import tempfile
from pathlib import Path

import duckdb
from client import cli, session

REPOS = ("flipt-io/flipt", "navidrome/navidrome", "qutebrowser/qutebrowser")
SHA = (
    "670f1ae8325fd70aac6ae6bdf4b03bbbd740d6ac8f2b49d8a02daaee3193fbc3",
    "1067f72c1f43bbc578276888625db3b836cebb535546c9eaf824c5d5dd104a7f",
)


def normalize(s):
    return "".join(
        c for c in s.replace(r"\n", " ").replace(r"\t", " ").lower() if c.isalnum()
    )


def reads(dialog):
    # Messages can contain several tool results. Exclude padded, synthetic assistant text.
    res = []
    for turn in dialog[1:]:
        if turn["from"] != "human":
            continue
        raw = turn["value"].split("Lorem ipsum dolor sit amet")[0].strip()
        if "Updated the following files" in raw or "apply_patch" in raw:
            break
        for part in re.split(r"(?m)^Command: ", raw)[1:]:
            cmd = part.split("\nChunk ID:")[0]
            if re.search(
                r"\b(?:tee|gofmt|pytest|go test|npm test)\b|(?<![2])\s+>\s*[^&]", cmd
            ):
                return res
            if "\nOutput:" not in part:
                continue
            body = part.split("\nOutput:", 1)[1].strip()
            if body:
                res.append((cmd, body))
            if len(res) == 4:
                return res
    return res


def match(args):
    for src, digest in zip((args.traces, args.cases), SHA):
        with src.open("rb") as f:
            assert hashlib.file_digest(f, "sha256").hexdigest() == digest
    traces = json.loads(args.traces.read_bytes())
    prompts = [
        normalize(
            r["conversations"][0]["value"]
            .split("</environment_context>")[-1]
            .split("Lorem ipsum")[0]
        )
        for r in traces
    ]
    chosen = []
    for repo in REPOS:
        rows = duckdb.sql(
            "SELECT instance_id, base_commit, problem_statement, requirements, patch FROM read_parquet(?) WHERE repo=? ORDER BY instance_id",
            params=[str(args.cases), repo],
        ).fetchall()
        matched = []
        for task, rev, issue, req, patch in rows:
            key = normalize(issue)[:200]
            hits = [i for i, p in enumerate(prompts) if key and key in p]
            if len(hits) != 1:
                continue
            idx = hits[0]
            commands = reads(traces[idx]["conversations"])
            if not commands:
                continue
            matched.append(
                {
                    "repo": repo,
                    "task": task,
                    "rev": rev,
                    "issue": issue,
                    "requirements": req,
                    "patch": patch,
                    "trace": idx,
                    "reads": commands,
                }
            )
        print(repo, len(matched), "unique pairs with reads")
        assert len(matched) >= args.offset + args.per_repo
        chosen.extend(matched[args.offset : args.offset + args.per_repo])
    assert len({r["trace"] for r in chosen}) == len(chosen)
    return chosen


def checkout(case, work=None):
    work = work or args.work
    repo = case["repo"]
    rev = case["rev"]
    assert re.fullmatch("[0-9a-f]{40}", rev) and repo in REPOS
    root = work / rev
    if (root / ".git" / "index").exists():
        return
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        tgz = Path(tmp) / "code.tgz"
        subprocess.run(
            [
                "curl",
                "-fsSL",
                "--retry",
                "3",
                "--max-time",
                "180",
                f"https://codeload.github.com/{repo}/tar.gz/{rev}",
                "-o",
                tgz,
            ],
            check=True,
        )
        with tarfile.open(tgz) as f:

            def safe(t, path):
                if not t.isfile() or ".git" in Path(t.name).parts:
                    return None
                return tarfile.data_filter(t, path)

            f.extractall(tmp, filter=safe)
        extracted = next(p for p in Path(tmp).iterdir() if p.is_dir())
        subprocess.run(["git", "init", "-q", "-b", "main"], cwd=extracted, check=True)
        subprocess.run(["git", "add", "-f", "--all"], cwd=extracted, check=True)
        extracted.rename(root)


def prepare():
    chosen = match(args)
    (args.work / "pairs.json").write_text(json.dumps(chosen))
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(checkout, chosen))


def build(case, work=None, reuse=None):
    work = work or args.work
    if reuse is None:
        reuse = args.reuse
    root = work / case["rev"]
    cfg = work / (case["rev"] + ".json")
    cfg.write_text(
        json.dumps(
            {
                "organization": "bench",
                "principal": "test",
                "active": "repo",
                "cache": str(work / "index" / case["rev"]),
                "objects": str(work / "objects"),
                "projects": [{"id": "repo", "team": "open"}],
            }
        )
    )
    if not reuse:
        cli(cfg, "index", "repo", root)
    return cfg


def queries(issue, req):
    # Feed only user-visible issue and requirements. Never consult the trace, patch or tests.
    def clean(s):
        return re.sub(
            r"(?i)\b(title|summary|problem|description|expected|behavior|current|steps|actual|should|must|currently|request|feature|bug)\b",
            " ",
            s,
        )

    terms = []
    for text in [issue, req]:
        for word in re.findall(r"[\w.]{3,}", text):
            if (
                "_" in word
                or re.search(r"[a-z][A-Z]", word)
                or "." in word.strip(".")
                or word.isupper()
            ) and word not in terms:
                terms.append(word)
    quoted = re.findall(r"\x60([^\x60\n]{3,80})\x60", issue + "\n" + req)

    def choose(s):
        return " ".join(dict.fromkeys(clean(s).split()))[:490]

    topic = choose(issue)
    identifiers = choose(" ".join(terms)) or topic
    excerpts = choose(" ".join(quoted)) or choose(req) or topic
    return [
        ("files", topic),
        ("search", identifiers),
        ("files", choose(req + " " + excerpts)),
        ("search", excerpts),
    ]


def evaluate(case, enc):
    cfg = build(case)
    reads = case["reads"]
    # Gold labels include *every* pre-existing file in the patch, even languages
    # the native parser cannot index. Exclude new files absent from the base commit.
    root = args.work / case["rev"]
    gold = {
        p
        for p in re.findall(r"(?m)^--- a/(.+)$", case["patch"])
        if (root / p).is_file()
    }
    baseline = "\n".join(cmd + "\n" + s for cmd, s in reads)
    stock = sum(len(enc.encode_ordinary(s)) for _, s in reads)
    found = []
    seen = []
    with session(cfg) as c:
        if args.ask:
            question = (
                (case["issue"] + "\n" + case["requirements"])
                .encode()[:2048]
                .decode(errors="ignore")
            )
            found.append(c.call("ask", question=question))
        for tool, query in (
            []
            if args.ask
            else queries(case["issue"], case["requirements"])[: len(reads)]
        ):
            if tool == "files":
                text = c.call(
                    "files", query=query, k=50, tokens=1000, related=bool(found)
                )
            else:
                text = c.call("search", query=query, k=18, tokens=860, exclude=seen)
            seen.extend(map(int, re.findall(r"(?m)^#(\d+) ", text)))
            found.append(text)
    graph = "\n".join(found)

    def matched(s):
        return sorted(p for p in gold if p in s)

    return {
        "task": case["task"],
        "repo": case["repo"],
        "trace": case["trace"],
        "base": case["rev"],
        "gold": sorted(gold),
        "codex_hits": matched(baseline),
        "mcp_hits": matched(graph),
        "codex_reads": len(reads),
        "mcp_reads": len(found),
        "codex_tokens": stock,
        "mcp_tokens": sum(len(enc.encode_ordinary(x)) for x in found),
    }


def run():
    import tiktoken

    enc = tiktoken.get_encoding("o200k_base")
    chosen = json.loads((args.work / "pairs.json").read_text())
    results = []
    for case in chosen:
        row = evaluate(case, enc)
        print(
            row["trace"],
            row["codex_tokens"],
            row["mcp_tokens"],
            len(row["gold"]),
            len(row["codex_hits"]),
            len(row["mcp_hits"]),
            flush=True,
        )
        results.append(row)
    totals = {
        key: sum(x[key] for x in results)
        for key in ("codex_tokens", "mcp_tokens", "codex_reads", "mcp_reads")
    }
    totals["policy"] = "one ask" if args.ask else "files + search"
    totals["tasks"] = len(results)
    totals["reduction"] = 1 - totals["mcp_tokens"] / totals["codex_tokens"]
    totals["gold_files"] = sum(len(x["gold"]) for x in results)
    totals["labeled_tasks"] = sum(bool(x["gold"]) for x in results)
    for arm in ("codex", "mcp"):
        totals[arm + "_files"] = sum(len(x[arm + "_hits"]) for x in results)
        totals[arm + "_any_hit"] = sum(bool(x[arm + "_hits"]) for x in results)
    print(totals)
    args.output.write_text(
        json.dumps({"summary": totals, "cases": results}, indent=2) + "\n"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("work", type=Path)
    parser.add_argument("--traces", type=Path)
    parser.add_argument("--cases", type=Path)
    parser.add_argument("--per-repo", type=int, default=10)
    parser.add_argument("--offset", type=int, default=0)
    parser.add_argument("--prepare", action="store_true")
    parser.add_argument("--reuse", action="store_true")
    parser.add_argument(
        "--ask",
        action="store_true",
        help="Measure one default ask using the raw issue and requirements",
    )
    parser.add_argument("--output", type=Path, default=Path("traces-results.json"))
    args = parser.parse_args()
    args.work = args.work.resolve()
    args.work.mkdir(exist_ok=True, parents=True)
    if args.prepare:
        prepare()
    else:
        run()
