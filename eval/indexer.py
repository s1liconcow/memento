"""Compare local writer cold builds, unchanged refreshes and edits. No pushes."""

import argparse
import hashlib
import json
import os
import sqlite3
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

from client import BIN, cli, fixture_view


def run(root, *args, home=None):
    env = {**os.environ}
    if home:
        env.update(
            HOME=str(home),
            XDG_CONFIG_HOME=str(home / "config"),
            XDG_CACHE_HOME=str(home / "cache"),
            CI="true",
        )
    result = subprocess.run(
        args, check=False, cwd=root, capture_output=True, text=True, env=env
    )
    if result.returncode:
        raise RuntimeError(
            f"{args} exited {result.returncode}: {result.stderr[-2000:]} {result.stdout[-500:]}"
        )
    return result.stdout.strip()


def snapshot(root):
    # Only staged, tracked inputs. Never modify the source checkout.
    run(args.checkout, "git", "checkout-index", "--all", f"--prefix={root}/")
    run(root, "git", "init", "-q", "-b", "main")
    run(root, "git", "add", "-f", "--all")
    run(
        root,
        "git",
        "-c",
        "user.name=Benchmark",
        "-c",
        "user.email=bench@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "benchmark",
    )
    return run(root, "git", "write-tree")


def profile(db):
    with sqlite3.connect(db) as c:
        return {
            name: c.execute(f"select count(*) from {name}").fetchone()[0]
            for name in ("nodes", "files", "edges")
        }


def logical(db):
    # Ignore row handles, SQLite physical layout and timestamps.
    digest = hashlib.sha256()
    with sqlite3.connect(db) as c:
        for sql in (
            "select uid,name,kind,path,lo,hi,body from docs where mem=0 order by uid",
            "select a.uid,b.uid,e.relation from edges e join docs a on e.src=a.id join docs b on e.dst=b.id order by 1,2,3",
            "select a.uid,b.uid,e.relation,origin,line,col from xref e join docs a on e.src=a.id join docs b on e.dst=b.id order by 1,2,3,4,5,6",
            "select path,body from sources order by path",
        ):
            for row in c.execute(sql):
                digest.update(json.dumps(row).encode() + b"\n")
        assert not c.execute("pragma foreign_key_check").fetchall()
    return digest.hexdigest()


def trial(arm):
    with tempfile.TemporaryDirectory(dir=args.scratch) as tmp:
        tmp = Path(tmp)
        root = tmp / "repo"
        root.mkdir()
        home = tmp / "profile"
        home.mkdir()
        tree = snapshot(root)
        changed = root / args.edit
        assert changed.is_file() and changed.resolve().is_relative_to(root)
        config = tmp / "client" / "view.json"
        fixture_view(config)
        record = {"tree": tree}
        for stage in ["cold", "unchanged", "edit"]:
            if stage == "edit":
                with changed.open("a") as fd:
                    fd.write(
                        "\nexport function mementoIndexProbe() { return 314159; }\n"
                    )
            cmd = (
                [BIN, "-c", config, "index", "test", root]
                if arm == "rust"
                else [
                    "node",
                    "--liftoff-only",
                    Path(__file__).resolve().with_name("spannercg.cjs"),
                    args.spannercg,
                    "index" if stage == "cold" else "sync",
                ]
            )
            start = time.perf_counter_ns()
            raw = run(root, *cmd, home=home)
            record[stage + "_ms"] = round((time.perf_counter_ns() - start) / 1e6, 2)
            if arm == "rust":
                stats = json.loads(raw)
                record[stage + "_parsed"] = stats["parsed"]
                record[stage + "_nodes_changed"] = stats["updated_nodes"]
                if stage == "unchanged":
                    assert stats["parsed"] == 0 and stats["unchanged"]
                elif stage == "edit":
                    assert stats["parsed"] == 1
            db = (
                next(config.parent.glob("cache/*/*.native*-source.db"))
                if arm == "rust"
                else root / ".spannercg" / "spannercg.db"
            )
            if stage == "cold":
                record["cold_counts"] = profile(db)
        with sqlite3.connect(db) as c:
            assert (
                c.execute(
                    "select count(*) from nodes where name='mementoIndexProbe'"
                ).fetchone()[0]
                == 1
            )
        if arm == "rust":
            record["occurrences"] = stats["occurrences"]
            graph = next(config.parent.glob("cache/*/graph.sqlite"))
            with sqlite3.connect(graph) as c:
                record["resolved_sites"] = c.execute(
                    "select count(*) from xref"
                ).fetchone()[0]
            fresh = tmp / "verify" / "view.json"
            fixture_view(fresh)
            cli(fresh, "index", "test", root)
            assert logical(graph) == logical(
                next(fresh.parent.glob("cache/*/graph.sqlite"))
            )
            record["equals_clean_rebuild"] = True
        return record


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("checkout", type=Path)
    parser.add_argument("--edit", default="src/utils.ts")
    parser.add_argument("--scratch", type=Path)
    parser.add_argument(
        "--spannercg",
        type=lambda path: Path(path).resolve(),
        help="built SpannerCG source tree",
    )
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.scratch:
        args.scratch = args.scratch.resolve()
    assert args.edit.endswith(".ts") and args.repeats >= 1
    arms = {"rust": []}
    if args.spannercg:
        arms["spannercg"] = []
    for i in range(args.repeats):
        for arm in list(arms) if i % 2 == 0 else list(reversed(arms)):
            result = trial(arm)
            print(arm, result, flush=True)
            arms[arm].append(result)
    assert len({r["tree"] for samples in arms.values() for r in samples}) == 1
    summary = {
        arm: {
            k: statistics.median(r[k] for r in samples)
            for k in ["cold_ms", "unchanged_ms", "edit_ms"]
        }
        for arm, samples in arms.items()
    }
    data = {
        "memento": run(".", BIN, "--version"),
        "spannercg": json.loads((args.spannercg / "package.json").read_text())[
            "version"
        ]
        if args.spannercg
        else None,
        "edit": args.edit,
        "revision": run(args.checkout, "git", "rev-parse", "HEAD"),
        "tracked_paths": len(run(args.checkout, "git", "ls-files").splitlines()),
        "node": run(".", "node", "--version"),
        "median": summary,
        "trials": arms,
    }
    print(summary)
    args.output.write_text(json.dumps(data, indent=2) + "\n")
