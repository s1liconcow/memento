"""Render the public guides and case tables, then verify static and interactive links."""

import argparse
import json
import posixpath
import re
import subprocess
from html import escape
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "site"
PUBLIC = "https://memento-agent-memory.dchalloner.chatgpt.site"
GITHUB = "https://github.com/s1liconcow/memento"
GUIDES = {
    "README.md": "docs.html",
    "references/graph.md": "architecture.html",
    "references/indexing.md": "indexing.html",
    "eval/README.md": "methods.html",
}
PAGES = {
    "docs.html": "Getting started",
    "architecture.html": "Architecture",
    "indexing.html": "Sharing with your team",
    "repairs.html": "Issues solved",
    "exploration.html": "Token use and files found",
    "methods.html": "How we tested",
}
ISSUES = {
    "fresh": [
        "Process startup errors",
        "Local path completion",
        "Locale workaround A",
        "Tab focus completion",
        "Qt import diagnostics",
        "ELF read and seek errors",
        "WebEngine version handling",
        "Command names",
        "Qt version parsing",
        "Locale workaround B",
    ],
    "development": [
        "Qt feature flags",
        "Resource globbing and caching",
        "Key sequence types",
        "PyQtWebEngine detection",
        "Dark mode threshold",
        "Status bar text",
        "Resources in .egg packages",
        "Process signal messages",
        "Array.at compatibility",
        "Font family parsing",
    ],
}


def data(name):
    return json.loads((ROOT / "eval" / f"{name}.json").read_text())


def guide(source):
    text = (ROOT / source).read_text()
    # These source-file shortcuts are replaced by the shared guide navigation.
    text = re.sub(
        r"^\[(Website|Start here|Raw results|Side-by-side measurements|Development details|Single ask on held-out tasks)\].*$",
        "",
        text,
        flags=re.MULTILINE,
    )
    html = subprocess.run(
        ["pandoc", "-f", "gfm", "-t", "html5", "--wrap=none", "--no-highlight"],
        input=text,
        text=True,
        capture_output=True,
        check=True,
    ).stdout

    def rewrite(match):
        href, label = match.groups()
        if href.startswith(PUBLIC + "/"):
            url = href.removeprefix(PUBLIC + "/")
            if url.startswith("#"):
                url = "index.html" + url
        elif href.startswith("#"):
            url = href
        elif href.startswith("https://"):
            if "/blob/" in href:
                return label
            url = href
        else:
            path, sep, frag = href.partition("#")
            source_path = posixpath.normpath(
                posixpath.join(posixpath.dirname(source), path)
            )
            if source_path == "examples/view.json":
                url = "#example-view"
            elif source_path in GUIDES:
                url = GUIDES[source_path] + sep + frag
            elif source_path.endswith(".py"):
                url = GITHUB + "/tree/main/eval"
            else:
                return label
        return f'<a href="{url}">{label}</a>'

    html = re.sub(r'<a href="([^"]+)">(.*?)</a>', rewrite, html)
    if source == "references/graph.md":
        example = escape((ROOT / "examples/view.json").read_text().strip())
        html += f'<h2 id="example-view">Example managed view</h2>\n<p>This example allows writes to checkout and reads from two other projects.</p>\n<pre><code>{example}</code></pre>\n'
    return re.sub(r"^<h1 [^>]*>.*?</h1>\n", "", html)


def table(labels, rows):
    head = "".join(f'<th scope="col">{label}</th>' for label in labels)
    body = "\n".join(
        "<tr>" + "".join(f"<td>{cell}</td>" for cell in row) + "</tr>" for row in rows
    )
    return f'<table class="score"><thead><tr>{head}</tr></thead>\n<tbody>\n{body}\n</tbody></table>\n'


def score(case, arm):
    result = case[arm]
    mark = (
        '<span class="yes">Pass</span>'
        if result["resolved"]
        else '<span class="no">Fail</span>'
    )
    fixed = f"{result['fixed']}/{case['fail_to_pass']}"
    kept = f"{result['kept'] + result['xfail']}/{case['pass_to_pass']}"
    return f"{mark}<small>{fixed} · {kept}</small>"


def issue(label, case):
    task = escape(case["task"])
    base = escape(case["base"])
    return f"<details><summary>{escape(label)}</summary><code>{task}</code><code>Base {base}</code></details>"


def repair_page():
    doc = data("pilot60")
    summary = doc["summary"]
    overall = summary["overall"]
    if (
        overall["tasks"],
        overall["stock"],
        overall["memento"],
        overall["both"],
        overall["neither"],
        len(overall["gained"]),
        len(overall["lost"]),
        overall["paired_ci95"],
    ) != (60, 45, 47, 42, 10, 5, 3, [-0.05, 0.13333333333333333]):
        raise ValueError("review the paired pilot headlines")
    changed = {
        "a00": "WinRM passed the configured arguments to the authentication command.",
        "a13": "The SSH error message retained a trailing carriage return.",
        "a41": "The hardware facts included the expected system vendor.",
        "q00": "Failed processes reported the captured output.",
        "q18": "Invalid YAML prevented the configuration from loading.",
        "q20": "Base search URLs avoided an extra trailing slash.",
        "q22": "The command referenced QUrlQuery without importing it.",
        "q27": "Live process output handled carriage returns across multiple lines.",
    }
    groups = {"ansible/ansible": "Ansible", "qutebrowser/qutebrowser": "qutebrowser"}
    results = []
    for name, s in [*summary["by_project"].items(), ("Overall", overall)]:
        label = groups.get(name)
        results.append(
            [
                f'<a href="#{label.lower()}">{label}</a>'
                if label
                else "<strong>Overall</strong>",
                f"{s['stock']}/{s['tasks']}",
                f"{s['memento']}/{s['tasks']}",
                s["both"],
                len(s["gained"]),
                len(s["lost"]),
                s["neither"],
            ]
        )
    intro = """<p>GPT-6 Luna solved <strong>47 of 60 issues with Memento</strong> and <strong>45 alone</strong>. Five fixes appeared only with Memento. Three fixes that passed without it failed in the assisted run.</p>
<p>We ran 120 fresh Codex sessions on two projects from SWE-bench Pro. Each pair used the same base revision and issue. One session also received a single Memento answer. We graded the patches locally against the benchmark tests.</p>
"""
    intro += table(
        ["Project", "Luna", "+ Memento", "Both", "Gained", "Lost", "Neither"], results
    )
    intro += """<p>The observed gain was <strong>3.3 percentage points</strong> (75.0% to 78.3%). The 95% paired bootstrap interval spans <strong>−5.0 to +13.3 points</strong>. With only eight differing pairs, the result is consistent with a drop or an improvement (exact McNemar p = 0.727).</p>
<p>The strict check for lost fixes failed. Three losses in 60 issues give a one-sided 95% upper bound of 12.4%, above the 5% threshold set before the run. See the <a href="methods.html#patch-quality">sampling and grading rules</a>.</p>
<h2 id="different">Where the outcomes differed</h2>
<p>Each row describes a test that distinguished the two attempts. A single pair cannot establish why the model made a particular change.</p>
"""
    differences = []
    for case in doc["cases"]:
        a, b = case["stock"]["resolved"], case["memento"]["resolved"]
        if a == b:
            continue
        k = case["key"]
        differences.append(
            [
                f'<a href="#{k}">{groups[case["repo"]]} · {escape(case["label"])}</a>',
                '<span class="yes">Gained</span>'
                if b
                else '<span class="no">Lost</span>',
                changed[k],
            ]
        )
    if len(differences) != len(changed):
        raise ValueError("review the explanations for each discordant pair")
    intro += table(
        ["Issue", "With Memento", "Test result"],
        sorted(differences, key=lambda row: "Lost" not in row[1]),
    ).replace('class="score"', 'class="differences"')
    intro += """<p>The grader ignored changes outside the product directory, including two attempts that edited documentation and one that edited tests. Counting all three as failures gives 46 solves with Memento and 44 without it.</p>
<p>Expand an issue for its dataset ID and base revision. Under each result, the first fraction counts previously failing tests fixed. The second counts existing tests preserved, including unchanged expected failures. Hint tokens count only the extra answer supplied to the assisted session.</p>
"""
    for repo, name in groups.items():
        cases = [c for c in doc["cases"] if c["repo"] == repo]
        rows = []
        for case in cases:
            k = case["key"]
            cell = issue(k + " · " + case["label"], case).replace(
                "<details>", f'<details id="{k}">'
            )
            rows.append(
                [
                    cell,
                    score(case, "stock"),
                    score(case, "memento"),
                    f"{case['hint_tokens']:,}",
                ]
            )
        intro += f'<h2 id="{name.lower()}">{name}</h2>\n' + table(
            ["Issue", "Luna", "+ Memento", "Hint tokens"], rows
        )
    return intro + history()


def history():
    groups = {
        "fresh": (
            "Earlier ten-issue pilot",
            "The same eight issues passed both ways. Both runs failed local path completion and the first locale workaround. The two locale issues share a symptom across different revisions.",
        ),
        "isolated": (
            "One issue per session",
            "We repeated the development set with an independent session for every patch. The assisted patch for resource handling kept old helper names and missed 12 tests. That loss triggered a change to how Memento presents similar names.",
        ),
        "batched": (
            "Batched repeat",
            "One unaided session mixed up two checkouts. This makes the apparent two-issue gain hard to interpret. The isolated run above removes shared session context.",
        ),
        "initial": (
            "First candidate",
            "An early development version supplied a release script on the Array.at issue. The assisted patch chose an incompatible version cutoff. We tightened the criteria for including source excerpts and call chains.",
        ),
    }
    reports = {name: data("repair-" + name) for name in groups}
    labels = ["Issue", "Luna", "+ Memento", "Hint tokens"]
    intro = """<h2 id="history">Earlier checks</h2>
<p>These qutebrowser trials predate the 60 new pairs. We keep them separate because some reuse issues or share a session across several tasks. The targeted retest shows what happened after we revised the hints.</p>
"""
    summary = []
    sections = []
    for name, (title, description) in groups.items():
        doc = reports[name]
        s = doc["summary"]
        summary.append(
            [
                f'<a href="#{name}">{title}</a>',
                f"{s['stock']}/{s['tasks']}",
                f"{s['memento']}/{s['tasks']}",
                len(s["lost"]),
                len(s["gained"]),
            ]
        )
        names = ISSUES["fresh" if name == "fresh" else "development"]
        rows = [
            [
                issue(label, c),
                score(c, "stock"),
                score(c, "memento"),
                f"{c['hint_tokens']:,}",
            ]
            for label, c in zip(names, doc["cases"], strict=True)
        ]
        sections.append(
            f'<h2 id="{name}">{title}</h2>\n<p>{description}</p>\n'
            + table(labels, rows)
        )
    repeat = data("repair-retest")
    if repeat["task"] != reports["isolated"]["summary"]["lost"][0]:
        raise ValueError("unexpected retest")
    counts = [
        sum(t[arm]["resolved"] for t in repeat["trials"])
        for arm in ("stock", "memento")
    ]
    summary.append(
        [
            '<a href="#retest">Resource retest</a>',
            *(f"{v}/3" for v in counts),
            sum(
                t["stock"]["resolved"] and not t["memento"]["resolved"]
                for t in repeat["trials"]
            ),
            sum(
                t["memento"]["resolved"] and not t["stock"]["resolved"]
                for t in repeat["trials"]
            ),
        ]
    )
    rows = [
        [
            f"Attempt {t['repeat']}",
            score({**repeat, **t}, "stock"),
            score({**repeat, **t}, "memento"),
            f"{repeat['hint_tokens']:,}",
        ]
        for t in repeat["trials"]
    ]
    sections.insert(
        2,
        """<h2 id="retest">Resource retest</h2>
<p>The issue called for <code>preload()</code> and <code>_glob()</code>. The original checkout contained <code>preload_resources()</code> and <code>_glob_resources()</code>. Memento now flags similar definitions alongside the requested names. This was the only answer that changed across 20 issues.</p>
<p>Six new sessions attempted that one issue. Two assisted patches passed all 383 tests. All three unaided attempts failed. Repeating a known failure helps debug it, but cannot establish a general improvement.</p>
"""
        + table(["Same issue", *labels[1:]], rows),
    )
    return (
        intro
        + table(["Experiment", "Luna", "+ Memento", "Lost", "Gained"], summary)
        + """<p>The last four rows revisit development issues. Each gain or loss compares the two patches on the same task. The <a href="methods.html#patch-quality">grading rules</a> count any lost baseline solve as a regression.</p>
<p>Expand an issue for its ID and base commit. Under each outcome, the first fraction counts failing tests fixed and the second counts existing tests preserved, including unchanged expected failures. Hint tokens measure only the supplied retrieval text. All 20 earlier unmodified controls failed and all reference fixes passed.</p>
"""
        + "\n".join(sections)
    )


def retrieval_page():
    html = """<p>One <code>ask</code> per issue found <strong>99 of 108</strong> edited files with <strong>89.5% less retrieval text</strong> than the recorded Codex exploration.</p>
<p>These 30 SWE-bench Pro tasks measure early file discovery. A path in a directory listing counts. The <a href="repairs.html">Luna experiment</a> separately tests whether patches pass. Total model token usage remains unmeasured.</p>
"""
    for split, title in [
        ("holdout", "Evaluation set"),
        ("development", "Development set"),
    ]:
        ask = data("ask-" + split)
        multi = data(split)
        x, y = ask["summary"], multi["summary"]
        totals = []
        for name, summary, arm in [
            ("Recorded Codex", x, "codex"),
            ("File and symbol search", y, "mcp"),
            ("Single ask", x, "mcp"),
        ]:
            reduction = "Baseline" if arm == "codex" else f"{summary['reduction']:.1%}"
            totals.append(
                [
                    name,
                    summary[arm + "_reads"],
                    f"{summary[arm + '_tokens']:,}",
                    reduction,
                    f"{summary[arm + '_files']}/{summary['gold_files']}",
                ]
            )
        html += f'<h2 id="{split}">{title}</h2>\n' + table(
            ["Policy", "Calls", "Tokens", "Reduction", "Files"], totals
        )
        html += """<p>Each cell shows the number of edited paths found, followed by tool-output tokens. Expand a trace for its SWE-bench Pro identifier and base revision. The <a href="methods.html#recorded-codex-retrieval">sampling method</a> uses ten tasks per repository in each set.</p>\n"""
        for project in (
            "flipt-io/flipt",
            "navidrome/navidrome",
            "qutebrowser/qutebrowser",
        ):
            rows = []
            for a, m in zip(ask["cases"], multi["cases"], strict=True):
                if any(
                    a[k] != m[k]
                    for k in (
                        "task",
                        "trace",
                        "base",
                        "gold",
                        "codex_tokens",
                        "codex_hits",
                    )
                ):
                    raise ValueError("unpaired retrieval cases")
                if a["repo"] != project:
                    continue
                row = [issue(f"Trace {a['trace']}", a)]
                for c, arm in [(a, "codex"), (m, "mcp"), (a, "mcp")]:
                    row.append(
                        f"{len(c[arm + '_hits'])}/{len(c['gold'])}<small>{c[arm + '_tokens']:,} tokens</small>"
                    )
                rows.append(row)
            html += f"<h3>{escape(project)}</h3>\n" + table(
                ["Task", "Codex", "Files + search", "Single ask"], rows
            )
    return html


def layout(page, content):
    label = PAGES[page]
    nav = []
    for link, title in PAGES.items():
        active = ' aria-current="page"' if link == page else ""
        nav.append(f'<a href="{link}"{active}>{title}</a>')
    toc = "".join(
        f'<a href="#{anchor}">{title}</a>'
        for anchor, title in re.findall(r'<h2 id="([^"]+)">(.*?)</h2>', content)
    )
    group = (
        "Benchmarks"
        if page in ("repairs.html", "exploration.html", "methods.html")
        else "Documentation"
    )
    content = content.replace(
        "<table",
        '<div class="scroller" tabindex="0" role="region" aria-label="Scrollable table"><table',
    ).replace("</table>", "</table></div>")
    return f"""<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <meta name="theme-color" content="#080e10">
  <title>{label} · Memento</title>
  <link rel="icon" href="mark.svg" type="image/svg+xml">
  <link rel="stylesheet" href="fonts.css">
  <link rel="stylesheet" href="site.css">
  <link rel="stylesheet" href="guide.css">
</head>
<body id="top">
  <a class="skip" href="#article">Skip to content</a>
  <header class="frame">
    <a class="wordmark" href="index.html"><img width="37" height="37" src="mark.svg" alt="">memento</a>
    <nav aria-label="Main"><a href="index.html#overview">How it works</a><a href="index.html#compare">Compare</a><a href="index.html#benchmarks">Results</a><a href="docs.html">Docs</a></nav>
    <a class="github" href="{GITHUB}">GitHub</a>
  </header>
  <main class="frame guide">
    <aside aria-label="Guide navigation">
      <p>Explore</p>
      {"".join(nav)}
      <div class="onpage"><p>On this page</p>{toc}</div>
    </aside>
    <article id="article">
      <p class="eyebrow">{group}</p>
      <h1>{label}</h1>
{content.strip()}
    </article>
  </main>
  <footer class="frame">
    <a class="wordmark" href="index.html"><img src="mark.svg" width="30" height="30" alt="">memento</a>
    <span>v0.3.0</span><a href="#top">Back to top</a><a href="index.html#install">Get started</a>
  </footer>
</body>
</html>
"""


class Links(HTMLParser):
    def __init__(self, html):
        super().__init__()
        self.ids = set()
        self.links = []
        self.feed(html)
        self.close()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if "id" in attrs:
            if attrs["id"] in self.ids:
                raise ValueError("duplicate id " + attrs["id"])
            self.ids.add(attrs["id"])
        if tag == "a":
            self.links.append(attrs["href"])
        elif tag in ("img", "script", "link"):
            asset = attrs.get("src", attrs.get("href"))
            if not (SITE / asset).is_file():
                raise ValueError("missing asset " + asset)


def verify(pages):
    parsed = {page: Links(html) for page, html in pages.items()}
    js = (SITE / "site.js").read_text()
    destinations = re.findall(r"page:\s*'([^']+)'", js)
    controls = re.findall(r'<button [^>]*data-show="([^"]+)"', pages["index.html"])
    if len(controls) != len(destinations) or not all(
        re.search(r"\b" + name + r":\s*\{", js) for name in controls
    ):
        raise ValueError("every tab needs an HTML result")
    # A new result must trigger a review of the hand-written headlines.
    original, *runs = data("locomo")["summary"]["macro"]
    cited = data("locomo_sources")["summary"]
    for page, start in (
        ("index.html", '<div id="answers">'),
        ("methods.html", "LoCoMo answer quality"),
    ):
        section = pages[page].split(start)[-1]
        for value in (original, *runs, cited["macro"]):
            if f"{value:.1%}" not in section:
                raise ValueError(f"stale LoCoMo answer score in {page}")
    fresh = data("repair-fresh")["summary"]
    timing = data("indexer")
    targets = data("targets")
    if any(
        r["tree"] != targets["tree"] for runs in timing["trials"].values() for r in runs
    ):
        raise ValueError("checkout mismatch in SpannerCG comparison")
    if (
        "https://github.com/cloudspannerecosystem/spannercg"
        not in parsed["index.html"].links
    ):
        raise ValueError("missing SpannerCG project link")
    if "sqlitecg" in (js + pages["index.html"]).lower():
        raise ValueError("stale index comparison")
    for figures in timing["median"].values():
        if f"{figures['edit_ms']:.2f} ms" not in js:
            raise ValueError("stale refresh time")
    for profile in targets["profiles"].values():
        if f"{profile['recall']:.2%}" not in js:
            raise ValueError("stale recall")
    for expected in ("45 / 60", "47 / 60"):
        if expected not in js:
            raise ValueError("stale pilot result")
    for page in ("methods.html", "repairs.html"):
        if "−5.0 to +13.3" not in pages[page]:
            raise ValueError(f"stale pilot interval in {page}")
    ask = data("ask-holdout")["summary"]
    if fresh["both"] != 8 or fresh["neither"] != 2 or fresh["tasks"] != 10:
        raise ValueError("review patch-quality claims against the new pairs")
    if (ask["mcp_files"], ask["gold_files"], ask["tasks"]) != (99, 108, 30):
        raise ValueError("review file-coverage claims against the new replay")
    for expected in (
        f"{ask['mcp_tokens']:,}",
        f"{ask['codex_tokens']:,}",
        f"{ask['reduction']:.1%}",
    ):
        if expected not in js or expected not in pages["docs.html"]:
            raise ValueError("stale retrieval figure " + expected)
    parsed["index.html"].links.extend(destinations)
    for page, dom in parsed.items():
        for href in dom.links:
            url = urlsplit(href)
            target = "index.html" if url.path == "./" else url.path or page
            if (
                re.search(r"\.(md|json|txt|py|sql|cjs)$", target, re.IGNORECASE)
                or "/blob/" in target
            ):
                raise ValueError(f"raw destination {href}")
            if url.scheme == "https":
                continue
            if (
                url.netloc
                or url.scheme
                or target not in parsed
                or (url.fragment and url.fragment not in parsed[target].ids)
            ):
                raise ValueError(f"broken link in {page}: {href}")
    print(
        f"Verified {len(parsed)} HTML pages and {sum(len(d.links) for d in parsed.values())} links including {len(destinations)} benchmark tabs."
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    bodies = {page: guide(source) for source, page in GUIDES.items()}
    bodies["repairs.html"] = repair_page()
    bodies["exploration.html"] = retrieval_page()
    pages = {name: layout(name, content) for name, content in bodies.items()}
    verify(
        {
            **pages,
            "index.html": (SITE / "index.html").read_text(),
            "retrieval.html": (SITE / "retrieval.html").read_text(),
        }
    )
    for name, html in pages.items():
        path = SITE / name
        if args.check:
            if not path.exists() or path.read_text() != html:
                raise SystemExit(f"stale page {name}")
        else:
            path.write_text(html)


if __name__ == "__main__":
    main()
