"""Compare call locations with TypeScript's resolved signatures on a fixed checkout."""

import argparse
import json
import sqlite3
import tempfile
from collections import defaultdict
from pathlib import Path

from client import cli, fixture_view
from indexer import run


def score(db, query, labels):
    calls = defaultdict(set)
    with sqlite3.connect(db) as c:
        for src, line, dst, start in c.execute(query):
            key = f"{src}:{line}"
            if key in labels:
                calls[key].add(f"{dst}:{start}")
    correct = sum(labels[k] in values for k, values in calls.items())
    n = sum(map(len, calls.values()))
    return {
        "proposed": n,
        "sites_with_prediction": len(calls),
        "correct": correct,
        "precision": correct / max(n, 1),
        "recall": correct / len(labels),
    }


def measure(args):
    compiler = json.loads(
        run(
            ".",
            "node",
            Path(__file__).with_name("call-targets.cjs"),
            args.typescript_root,
        )
    )
    labels = compiler.pop("labels")
    assert labels
    result = {
        "tree": run(args.checkout, "git", "write-tree"),
        **compiler,
        "eligible": len(labels),
        "profiles": {},
    }
    for profile in ["rust", "spannercg"]:
        if profile == "spannercg" and not args.spannercg:
            continue
        for scip in [False, True]:
            key = profile + ("_scip" if scip else "")
            with tempfile.TemporaryDirectory(dir=args.scratch) as tmp:
                base = Path(tmp).resolve()
                project = base / "checkout"
                project.mkdir()
                run(
                    args.checkout,
                    "git",
                    "checkout-index",
                    "--all",
                    f"--prefix={project}/",
                )
                run(project, "git", "init", "-q", "-b", "main")
                run(project, "git", "add", "-f", "--all")
                assert run(project, "git", "write-tree") == result["tree"]
                flags = ["--scip", args.scip] if scip else []
                if profile == "rust":
                    cfg = base / "view.json"
                    fixture_view(cfg)
                    stats = json.loads(cli(cfg, "index", "test", project, *flags))
                    db = next(base.glob("cache/*/graph.sqlite"))
                    q = "select a.path,x.line,b.path,b.lo from xref x join docs a on x.src=a.id join docs b on x.dst=b.id where x.relation='calls'"
                    fields = {
                        k: stats[k]
                        for k in ("files", "nodes", "occurrences", "scip_documents")
                    }
                    with sqlite3.connect(db) as c:
                        fields["resolved"] = dict(
                            c.execute(
                                "select origin||'_'||relation,count(*) from xref group by origin,relation"
                            )
                        )
                else:
                    run(
                        project,
                        "node",
                        "--liftoff-only",
                        Path(__file__).resolve().with_name("spannercg.cjs"),
                        args.spannercg,
                        "index",
                        *([args.scip] if scip else []),
                        home=base,
                    )
                    db = project / ".spannercg" / "spannercg.db"
                    q = "select a.file_path,e.line,b.file_path,b.start_line from edges e join nodes a on e.source=a.id join nodes b on e.target=b.id where e.kind='calls'"
                    with sqlite3.connect(db) as c:
                        fields = {
                            "calls": c.execute(
                                "select count(*) from edges where kind='calls'"
                            ).fetchone()[0]
                        }
                outcome = {**fields, **score(db, q, labels)}
                result["profiles"][key] = outcome
                print(key, outcome, flush=True)
    return result


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("checkout", type=Path)
    p.add_argument(
        "--typescript-root",
        type=Path,
        required=True,
        help="Same tree with TypeScript dependencies installed",
    )
    p.add_argument("--scip", type=lambda p: Path(p).resolve(), required=True)
    p.add_argument("--spannercg", type=lambda p: Path(p).resolve())
    p.add_argument("--scratch", type=Path)
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args()
    args.output.write_text(json.dumps(measure(args), indent=2) + "\n")
