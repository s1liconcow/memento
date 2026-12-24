"""Recompute the landing page and report from first-hit ranks. Check by default."""

import argparse
import json
from pathlib import Path

from compare import summary
from locomo import audit
from locomo_sources import summary as source_summary

ROOT = Path(__file__).resolve().parents[1]
SYSTEMS = {
    "memento": ("Memento", "0.3.0"),
    "insight": ("InsightMem", "Open-source code winner"),
    "resurface": ("Resurface", "Open-source text winner"),
    "dense": ("Vector search", "Basic search by meaning"),
}
DATASETS = {"cosqa": 500, "locomo": 1536}
CUTOFFS = (1, 5, 10)


def scores(results):
    if set(results) != set(SYSTEMS):
        raise ValueError("Expected exactly four systems")
    lengths = {name: len(rr) for name, rr in results["memento"]["ranks"].items()}
    if len(lengths) != 11:
        raise ValueError("Expected one code corpus and ten conversations")
    for label, row in results.items():
        ranks = row["ranks"]
        if {name: len(rr) for name, rr in ranks.items()} != lengths:
            raise ValueError(f"Unpaired queries for {label}")
        for dataset, total in DATASETS.items():
            values = [
                r
                for name in lengths
                if (name == "cosqa") == (dataset == "cosqa")
                for r in ranks[name]
            ]
            if len(values) != total or not all(
                type(r) is int and 0 <= r <= 10 for r in values
            ):
                raise ValueError(f"Invalid ranks for {label} on {dataset}")
            if summary(values) != row[dataset]:
                raise ValueError(f"Totals disagree with ranks for {label} on {dataset}")


def rate(count, total):
    return f"{100 * count / total:.1f}%"


def table_rows(results):
    for system, (name, note) in SYSTEMS.items():
        attr = ' class="ours"' if system == "memento" else ""
        yield f"<tr{attr}>"
        yield f'  <th scope="row">{name}<small>{note}</small></th>'
        for dataset, total in DATASETS.items():
            counts = [results[system][dataset][f"hits{k}"] for k in CUTOFFS]
            hits = " ".join(map(str, counts))
            pct = rate(counts[-1], total)
            yield (
                f'  <td data-hits="{hits}" style="--rate:{pct}">'
                f"<span>{pct}</span><small>{counts[-1]:,} / {total:,}</small></td>"
            )
        yield "</tr>"


def answer_rows(result, cited):
    _, m, h, ms, hs = audit(result)["macro"]
    scores = source_summary(result, cited["conversations"])
    if scores != cited["summary"]:
        raise ValueError("mismatched citation run")
    for label, ours, theirs in (
        ("Both answers together", m, h),
        ("One at a time", ms, hs),
        ("One at a time, with quotes", scores["macro"], hs),
    ):
        yield (
            f'<tr><th scope="row">{label}</th>'
            f"<td>{ours:.1%}</td><td>{theirs:.1%}</td></tr>"
        )


def report(results, dataset):
    title = "CoSQA" if dataset == "cosqa" else "LoCoMo"
    yield f'<table aria-label="{title} retrieval results">'
    headers = ["System", "Hit@1", "Hit@5", "Hit@10", "MRR@10"]
    yield (
        "  <thead><tr>"
        + "".join(f'<th scope="col">{h}</th>' for h in headers)
        + "</tr></thead>"
    )
    yield "  <tbody>"
    for system, (name, _) in SYSTEMS.items():
        row = results[system][dataset]
        attr = ' class="ours"' if system == "memento" else ""
        columns = "".join(
            f"<td>{rate(row[f'hits{k}'], row['queries'])}</td>" for k in CUTOFFS
        )
        yield (
            f'    <tr{attr}><th scope="row">{name}</th>{columns}'
            f"<td>{row['mrr10']:.4f}</td></tr>"
        )
    yield "  </tbody>"
    yield "</table>"

    peer = "insight" if dataset == "cosqa" else "resurface"
    a, b = results["memento"]["ranks"], results[peer]["ranks"]
    pairs = [
        (x, y)
        for key in a
        if (key == "cosqa") == (dataset == "cosqa")
        for x, y in zip(a[key], b[key], strict=True)
    ]
    wins = sum(bool(x) and not y for x, y in pairs)
    losses = sum(bool(y) and not x for x, y in pairs)
    name = SYSTEMS[peer][0]
    yield (
        f"<p>At ten results, Memento found evidence for <strong>{wins} questions</strong> "
        f"that {name} missed. {name} found evidence for <strong>{losses} questions</strong> "
        "that Memento missed.</p>"
    )


def update(path, tag, lines, write):
    text = path.read_text()
    start, end = f"<!-- {tag} -->", f"<!-- end {tag} -->"
    before, tail = text.split(start)
    _, after = tail.split(end)
    indent = before.rsplit("\n", 1)[-1]
    block = "\n".join(indent + line for line in lines)
    new = f"{before}{start}\n{block}\n{indent}{end}{after}"
    if new != text:
        if not write:
            raise SystemExit(f"Stale {tag} in {path}. Run with --write to refresh.")
        path.write_text(new)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    data = json.loads((ROOT / "eval/comparison.json").read_text())
    scores(data)
    site = ROOT / "site"
    update(site / "index.html", "comparison rows", table_rows(data), args.write)
    answer_data = json.loads((ROOT / "eval/locomo.json").read_text())
    cited = json.loads((ROOT / "eval/locomo_sources.json").read_text())
    update(
        site / "index.html", "answer rates", answer_rows(answer_data, cited), args.write
    )
    for dataset in DATASETS:
        update(
            site / "retrieval.html",
            f"{dataset} scores",
            report(data, dataset),
            args.write,
        )
