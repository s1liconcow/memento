# Benchmark methods

This page explains how we tested Memento and what each result does and doesn't show. Each section starts with the result in plain language. The details and commands after it are for anyone who wants to check or repeat the work.

We tested different things separately: whether an AI model solves more coding issues, how much text it has to read, how well Memento finds code and past conversations, and how fast it is. None of these tests measures the total tokens used in a whole coding session.

### Words used on this page

| Term | Meaning |
| --- | --- |
| Token | A small chunk of text. AI usage is measured in tokens. |
| Recall at 10, hit rate in 10 | How often a correct result appears in the first ten. When a question needs several results, the section says whether all of them must appear. |
| Precision | The share of a tool's answers that are correct. |
| MRR | A score from 0 to 1 that is higher when the first correct result appears nearer the top. |
| NDCG | A score that rewards putting all the correct results near the top. |
| p50, p95 | The time within which 50% or 95% of searches finish. |
| 95% interval | The range of values that fits the data. A wide range means the result is less certain. |
| Baseline | The result without Memento, or the starting point for a comparison. |
| Development set, test set | We adjust Memento on the first and measure it on the second. |
| Lexical | Search that matches words only, without a model that compares meaning. |

## Issues solved

We gave an AI model 60 real coding issues, once with an answer from Memento and once without. **GPT-6 Luna solved 47 of 60 issues with Memento and 45 without it.** It gained five fixes and lost three.

The net change was **+3.3 percentage points**, with a 95% interval of about **−5.0 to +13.3 points**. That range includes zero, so this test can't tell us whether Memento helps or hurts. It also failed our strict check, which allows no lost fixes.

| Project | Luna alone | With Memento | Solved by both | Gained | Lost | Solved by neither |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ansible | 23/30 | 24/30 | 22 | 2 | 1 | 5 |
| qutebrowser | 22/30 | 23/30 | 20 | 3 | 2 | 5 |
| **Total** | **45/60** | **47/60** | **42** | **5** | **3** | **10** |

[Inspect every patch outcome](https://s1liconcow.github.io/memento/site/repairs.html) including the three losses. We count issues, not individual tests. Grading ran 7,037 tests in all, and some of those are the same test on different versions of the code.

### Which issues qualified

We picked the issues by a fixed rule, so we couldn't choose ones that favored Memento. We also stopped changing Memento, at version `eb53d0a`, before running the 120 sessions.

The issues come from the [public SWE-bench Pro test set](https://huggingface.co/datasets/ScaleAI/SWE-bench_Pro). We used two Python projects whose tests run on an ordinary computer. After leaving out every issue from our earlier tests, 82 Ansible and 43 qutebrowser issues remained.

To put them in a random but repeatable order, we sorted by the SHA-256 of `memento-60-v1/` followed by the issue ID. We then removed near-duplicates: issues whose failing test names overlapped by at least 50% (Jaccard) with one already used or selected. We ignored test parameters when comparing names.

We took the first 30 issues per project that qualified, after going through 42 candidates in each list. Nine qutebrowser issues were near-duplicates. Twelve Ansible and three qutebrowser issues failed our setup checks on the computers we had. None of the 60 issues appeared in earlier runs, though some may involve similar code or problems.

### What the model received

Every attempt was a new hosted Codex session running `gpt-6-luna` at medium reasoning effort. Both versions received the same code, problem description, requirements and interface. Neither saw the Git history or the real solution. We used the last bit of the ordering hash to decide which version went in which session slot.

Each session could search files and had one attempt, with no feedback. The instructions said not to run tests, use the network, read other attempts or edit tests.

The only difference was one unedited answer from Memento's `ask`, added to the assisted prompt. The question was the start of the problem description and requirements, up to 2,048 bytes. Memento had indexed only that issue's code. The answers came to 79,999 tokens in total, counted with o200k_base.

So this test shows what happens when the model is handed an answer. It doesn't show how often a model would choose to ask, how much saved team notes help or what a full session costs.

### Scoring and uncertainty

**What counts as solved.** We graded each attempt with the benchmark's own tests, which the model never saw. To count as solved, an attempt had to fix every failing test, keep every passing test working and finish cleanly. Missing results, skipped tests, tests that couldn't load and newly expected failures all counted as a fail. A test marked as an expected failure was fine only if it already had that mark both in the original code and with the real fix.

**Checking the setup.** The real fix passed on every issue. The original code failed at least one target test on 51 issues, and the tests couldn't load on the other nine. We ran the tests on our own computers, which differ from the benchmark's official Docker setup. Only changes under `lib/ansible/` or `qutebrowser/` counted, for the real fixes too.

**Edits outside the code.** Two attempts also edited documentation, and a third edited tests. We dropped those edits before grading. Counting all three attempts as failures would give 44 solved alone and 46 with Memento. We didn't remove any issues.

**How certain is the result?** Only eight issues came out differently, so chance could easily explain the gap. An exact two-sided McNemar test gives **p = 0.727**. The 95% interval comes from resampling whole pairs within each project, 30 at a time. The script computes this exactly instead of simulating it.

The interval assumes the issues are independent. With one attempt each, we can't separate the effect of Memento from the model's natural variation. Two projects that run on our computers also don't represent the full benchmark.

**Did Memento break anything?** Before the run, we set a limit: fewer than 5% of issues should be solved alone but missed with Memento. That happened on three of 60. Given the small sample, the true rate could be as high as **12.4%** (one-sided 95% Clopper-Pearson bound), so the test didn't meet the limit. It also didn't meet our stricter rule of no losses at all, where gains can't make up for losses.

### Audit or repeat the 60 pairs

Run `python3 eval/pilot60.py audit` after installing the Python tools in [retrieval setup](#reproduce). Pass `--parquet "$D/issues.parquet"` to verify the queue, exclusions, assignments and prompts against the pinned input. Add `--gate` for a nonzero exit when a baseline fix is lost or the upper bound reaches 5%. A successful audit verifies the reported arithmetic even when the quality gate fails.

For a new run, build the release binary and use an isolated, disposable host without credentials. Stage the base archives before grading third-party code offline. The four environments use Linux, CPython 3.9.25 and 3.12.16 and the project-specific package pins. Offscreen Qt needs host libraries. The runner records the interpreter and Qt binding per issue. Use a workspace with space for 120 checkouts or process one pair at a time with `--case` and the key in the [issue table](https://s1liconcow.github.io/memento/site/repairs.html#ansible).

```sh
W="$D/pilot60"
for project in ansible qute; do
  for version in 3.9 3.12; do
    env_name="$project-py${version/./}"
    "python$version" -m venv "$W/$env_name"
    "$W/$env_name/bin/python" -m pip install -r "eval/$env_name.txt"
  done
done
"$W/qute-py39/bin/python" -c 'import pypeg2'
pilot_pair() {
  python3 eval/pilot60.py "$@" --parquet "$D/issues.parquet" --work "$W"
}
pilot_pair controls --execute
pilot_pair prepare
# Assign each jobs/*/TASK to a separate fresh session with its own checkout.
# Keep every submission and hold back the grading data.
pilot_pair grade --execute
pilot_pair report
```

The script does not launch or bill model sessions. It verifies the prompts and hints before a repeat. Results from new sessions can differ. The public record includes case IDs, revisions, prompt and hint digests, product file hashes, test counts and outcomes. Benchmark solutions and hidden tests stay out of the report.

## Earlier, smaller tests

Before the 60-issue test, we ran smaller ones. On ten new qutebrowser issues from [SWE-bench Pro](https://huggingface.co/datasets/ScaleAI/SWE-bench_Pro), **GPT-6 Luna solved the same eight issues with and without Memento**. Both versions missed local file completion and one language-setting workaround.

Ten issues from one project is a very small test, and two of them are closely related. A tie here doesn't prove that Memento is harmless on other tasks or models.

| Test | Luna alone | With Memento | Lost | Gained |
| --- | ---: | ---: | ---: | ---: |
| Ten new issues, in three groups | 8/10 | 8/10 | 0 | 0 |
| Development issues, one per session | 8/10 | 7/10 | 1 | 0 |
| Development issues, several per session | 6/10 | 8/10 | 0 | 2 |
| Development issues, first version of Memento | 9/10 | 8/10 | 1 | 0 |
| One issue tried three more times | 0/3 | 2/3 | 0 | 2 |

[Review the issue results](https://s1liconcow.github.io/memento/site/repairs.html) for the outcome of every pair. The last four rows reuse the same tasks, so don't add the rows together.

### How we ran the pairs

1. Take the ten qutebrowser tasks from the retrieval evaluation set for development. For the new set, exclude all 60 retrieval tasks, sort remaining qutebrowser instances by ID and take the first ten. The cases come from the pinned default test split. Distinct IDs may share code and failure modes.
2. Export each base revision twice without version history or the benchmark's solution and test patches. Both arms receive the problem, requirements and interface. The assisted prompt also includes one unedited MCP `ask` result. It uses a local index of that base alone, with the longest valid UTF-8 prefix of the problem and requirements up to 2,048 bytes. This tests supplied context. Agents did not decide whether to invoke MCP.
3. Use separate hosted Codex sessions with `gpt-6-luna` at medium reasoning effort. Each may read any file in its checkout, edit only product code and make one attempt without running tests, fetching history, using the network or receiving grader feedback. Session grouping follows the batch field in each report. The new set ran in groups of 4, 3 and 3, in the same order in each condition. Those sessions continued into the batched development repeat. The isolated run used 20 independent sessions. Sampling and session context can change results. Session costs and total token counts were unavailable.
4. Apply the held-back test patch to separate clean exports of each candidate, the unmodified base and the reference fix. Run pytest locally with the exact parameterized fail-to-pass and pass-to-pass IDs. The public benchmark's Docker grader was unavailable. All 20 base controls failed and all 20 reference fixes passed. Together the tasks specify 4,873 test case occurrences, including repeats across revisions.
5. Require every failing test to pass and every existing test to stay green. An existing expected failure is allowed only when the same test is marked that way on both controls. Missing results, ordinary skips, new expected failures and candidate collection errors fail the issue. Infrastructure errors stop grading. The report exits nonzero if a single baseline solve disappears, even if other issues improve. A baseline with zero solves cannot establish retention.

### What changed during development

These early tests led to two changes. First, an early version showed unrelated code on a JavaScript compatibility task. For long questions, Memento now shows excerpts only from top-ranked files or exact name matches, and it guesses less about what calls what.

When sessions handled several issues at once, a session without Memento mixed up two copies of the code. We kept that run on record and repeated the set with one issue per session.

Second, that repeat lost one fix with Memento. The model kept the old function names instead of using the ones the issue asked for. Memento now points out similar names in the main source file.

That change affected one of the 20 answers, and the ten answers for new tasks stayed exactly the same. We then tried the affected issue three more times with and without Memento, and list those attempts separately. Because we chose this issue after seeing it fail, the retest isn't independent proof. The original score is still in the table.

### Reproduce the repair pilot

Start with the Rust build, Python tools and pinned issues file in [retrieval setup](#reproduce). Use a disposable offline test host without secrets for grading third-party code. Install the two Python environments from the frozen dependency lists in the repository. This run used Linux, CPython 3.9.25 and 3.12.16 with Qt in offscreen mode. The runner selects PyQt5 or PyQt6 per snapshot and ignores one specific host network probe warning. Host Qt libraries are required.

```sh
python3.9 -m venv "$D/old"
python3.12 -m venv "$D/new"
"$D/old/bin/python" -m pip install -r eval/qute-py39.txt
"$D/new/bin/python" -m pip install -r eval/qute-py312.txt
run_repair() {
  python3 eval/repair.py "$1" "$D/work" "$D/issues.parquet" "$D/pairs" \
    --fresh --py39 "$D/old/bin/python" --py312 "$D/new/bin/python" \
    --model gpt-6-luna --execute
}
run_repair prepare
run_repair controls
```

Launch a separate model session for each arm and batch using the generated instructions and only the assigned task directories. Keep the manifest, grading files, dataset and other sessions inaccessible. After the one-shot edits run the following commands.

```sh
run_repair grade
run_repair report
python3 eval/test_repair.py
```

Use a new output directory and omit `--fresh` to evaluate the development cases. Add `--single` at preparation for one session per issue. Use `--case 1` for controls, grading and reporting to restrict a repeat to the resource-loading case. The model operator supplies sessions separately. The script prepares tasks, verifies prompt hashes, checks controls and grades edits. Historical runs record the inputs and outcomes of earlier rankers. A new run uses the current binary and will vary with model sampling.

## Token use and files found

Before an agent can fix something, it has to find the right files. This test compares how much text Memento returned with how much Codex read in published recordings of the same tasks.

With the same number of lookups, Memento returned **75.3%** less text across 30 tasks from three projects. Both found at least one of the files that the real fix changed on every task. The middle saving per task was 64.2%, and 22 of the 30 tasks saved more than half. We used a separate set of 30 tasks to develop the file search, shown in its own row.

| Set | Tasks | Codex tokens | Memento tokens | Reduction | Files found by Codex | Files found by Memento |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Development | 30 | 363,466 | 71,130 | 80.4% | 97/109 | 95/109 |
| Held-out Flipt | 10 | 109,116 | 22,967 | 79.0% | 37/38 | 36/38 |
| Held-out Navidrome | 10 | 62,387 | 23,883 | 61.7% | 46/50 | 47/50 |
| Held-out qutebrowser | 10 | 123,208 | 26,084 | 78.8% | 14/20 | 19/20 |
| **Held-out total** | **30** | **294,711** | **72,934** | **75.3%** | **97/108** | **102/108** |

[Development details](development.json) · [Held-out details](holdout.json) · [Source](traces.py)

### How well does a single ask work?

One `ask` per task found **99 of the 108** files and returned 31,036 tokens. That's 89.5% less than the 120 recorded Codex lookups. Every task had at least one correct file. Using four Memento lookups per task found three more files.

An earlier version returned 35,414 tokens and found 94 files. The current version still finds all 94.

The question was the start of the issue and its requirements, up to 2,048 bytes. Answers were limited to 640 tokens for short questions and 1,800 for questions of 42 words or more. No AI model was involved.

We set those limits using the development tasks, where 30 questions returned 32,060 tokens and found 98 of 109 files. We had already used the 30 test tasks to measure the four-lookup method, so treat these results as an internal check and not a completely fresh test.

[Single ask on held-out tasks](ask-holdout.json) · [Single ask on development tasks](ask-development.json)

### What this measures

This test measures finding files. It doesn't show whether the agent read the right line or fixed the issue, and it doesn't measure tokens for a whole session. The steps below give the exact method.

1. Join [Inferact's public Codex traces](https://huggingface.co/datasets/Inferact/codex_swebenchpro_traces/tree/0d52ae8c75738117be9e58c7071bd9a5b43ff78f) and [Scale AI's SWE-bench Pro default test set](https://huggingface.co/datasets/ScaleAI/SWE-bench_Pro/tree/2d52cb3df914a3fcf80c7f66738b3a88ae37fc50) by a unique match of the first 200 normalized issue characters. Filter to tasks with recognized read output. Sort by instance ID within each repo. Use positions 1-10 for development and 11-20 for evaluation. The holdout tests new issues within the same repositories, with potential overlap across revisions.
2. Take up to four nonempty command outputs starting at the first exploration step. Apply the edit/test stop heuristics in `reads` and strip detected synthetic padding. Exclude assistant text, prompts and command headers from token counts. These published traces contain masked model text. Model, environment, original tool truncation and client version are uncontrolled. Commands from traces never execute.
3. Fetch each matching base commit as an archive. Parse supported tracked files using the native Rust indexer. Feed only the issue description and requirements to deterministic query generation. Use up to the same number of retrieval calls, alternating the file map (1,000-token maximum) with symbol search (860-token maximum). The second file map includes adjacent files. This run uses lexical and graph search without a downloaded model. Count the returned text with o200k_base.
4. For each task, count distinct pre-existing old paths in the reference patch found as substrings of the recorded commands or their output, versus MCP response text. New files are excluded. A path can appear in a listing without the agent understanding it. This measure does not penalize irrelevant paths, prove the relevant line was read or establish patch quality. It measures file discovery only. The two sides use different search policies, so this cannot isolate the contribution of PageRank. The held-out results include 120 calls per arm.
5. Report one minus the ratio of summed output tokens. The replay excludes tool schemas, cumulative context, MCP envelopes, model outputs, retry decisions, token caching and additional work to finish a task. The replay has no LLM in its MCP arm. No end-to-end savings or state-of-the-art claim follows from these results.

### Reproduce

Run at repository root on Python 3.12+ with git, curl and Rust stable. Use a scratch directory outside the repository. The input archives, checkout copies and caches take several GiB. HTTPS access to GitHub, Hugging Face and the tiktoken vocabulary is needed for initial setup. The script checks both benchmark input hashes. Keep the licensed datasets local.

```sh
cargo build --release --locked
python3 -m venv .venv
. .venv/bin/activate
python3 -m pip install duckdb==2.0.1 tiktoken==0.14.0
D="$(mktemp -d)"
curl -fLSs https://huggingface.co/datasets/Inferact/codex_swebenchpro_traces/resolve/0d52ae8c75738117be9e58c7071bd9a5b43ff78f/codex_swebenchpro.json -o "$D/trace.json"
curl -fLSs https://huggingface.co/datasets/ScaleAI/SWE-bench_Pro/resolve/2d52cb3df914a3fcf80c7f66738b3a88ae37fc50/data/default/test-00000-of-00001.parquet -o "$D/issues.parquet"
python3 eval/traces.py "$D/holdout" --prepare --offset 10 --traces "$D/trace.json" --cases "$D/issues.parquet"
python3 eval/traces.py "$D/holdout" --output "$D/result.json"
python3 eval/traces.py "$D/holdout" --reuse --ask --output "$D/ask.json"
```

Use a separate work directory and `--offset 0` to reproduce development. `--reuse` skips indexing previously prepared and indexed data. Only the per-case references, counts and path labels are checked in.

## Test with a live agent

**This test has no result yet.** We wrote a [script](live.py) to measure total token use with a live agent, but Codex didn't run in our test environment.

The script asks Codex to name up to ten files relevant to an issue, with and without Memento, and alternates which goes first. Everything else stays the same: prompts, model, reasoning effort, code and read-only access. It records tokens, time, how often Memento was used, and how many of the right files were found.

To pass, Memento must actually be used, cut total tokens by at least 50% (including cached input) and find files at least as well as Codex alone. Finding files is only one kind of work, so try it on your own team's tasks, including real code changes, before a rollout.

What went wrong: Codex 0.179.0 stopped before its first turn because its sandbox, bubblewrap, couldn't create a NETLINK_ROUTE socket. Another version that uses Landlock started, but couldn't access the model. The 60-issue test above used hosted Codex sessions instead. The script stops if token counts are missing, so it can't report estimates by mistake.

To run it, you need a computer where Codex is signed in, has a clean profile and a supported model, and can start its sandbox. **One run can be billed for up to 60 model sessions.** Use only public or approved code.

```sh
python3 eval/live.py "$D/holdout" --model "$CODEX_MODEL" --execute --output "$D/paired.json"
```

## Update speed and code links

Memento updated its index 9.2× faster than SpannerCG after a one-function change. This section also compares how accurately each tool links calls to the right function.

We measured Memento against [SpannerCG](https://github.com/cloudspannerecosystem/spannercg) on [SpannerCG's TypeScript checkout](https://github.com/cloudspannerecosystem/spannercg/tree/b4f30132ff1c80596efc96154861bfd3c344b17d) at `b4f3013`. Both indexed fresh copies of the same 652 files. The table shows the middle time of five runs per tool on one Linux x86-64 computer with nine CPUs. We alternated which tool went first. The files had been read before, so they were already in memory.

| Task | SpannerCG 0.1.19 | Memento 0.3.0 | Speedup |
| --- | ---: | ---: | ---: |
| Index the project for the first time | 6,639.44 ms | 2,441.47 ms | 2.7× |
| Check a project with no changes | 929.65 ms | 39.38 ms | 23.6× |
| Add one function to `src/utils.ts` | 811.45 ms | 88.60 ms | 9.2× |

Each time includes starting the program and saving the result. Memento uses its `index` command. The Node driver uses SpannerCG's public local writer API, calling `CodeGraph.init` and `indexAll`, then `CodeGraph.open` and `sync`. It uses the project's WebAssembly runtime flag and default worker settings. The times leave out building the tools, preparing the project, compiler data, network access and publishing. They don't show how fast SpannerCG is with its cloud database.

Both tools found the new function every time. The update took 82.02 to 91.07 ms with Memento and 768.77 to 1,233.88 ms with SpannerCG.

Memento read 548 files the first time, none when nothing had changed and one after the edit. SpannerCG recorded 555 files the first time. The two tools don't collect exactly the same information. After each update, we checked that Memento's index matched one built from scratch.

### Accuracy of code links

When code calls a function, a good index knows which function it means. We checked both tools against TypeScript's own answer.

TypeScript 5.9.3 found 23,900 calls in the same project. We scored the 4,511 lines that contain a single call to a function, method or constructor inside the project. An answer is correct if it points to the right file and starting line. Precision is the share of a tool's answers that were right. Recall is the share of all 4,511 calls it got right, so leaving a call unanswered lowers recall.

| Index | Correct | Proposals | Precision | Recall |
| --- | ---: | ---: | ---: | ---: |
| SpannerCG | 4,018 | 4,201 | 95.64% | 89.07% |
| Memento | 3,853 | 4,118 | 93.56% | 85.41% |
| SpannerCG + SCIP | 4,057 | 4,070 | 99.68% | 89.94% |
| Memento + SCIP | 4,231 | 4,232 | 99.98% | 93.79% |

On their own, SpannerCG found 165 more correct targets. When both used the same compiler data (a SCIP file covering 218 source files), Memento found 174 more.

The correct answers don't come from either tool, but TypeScript produced both the answers and the compiler data. The test covers one TypeScript project. It leaves out library calls, lines with several calls and calls that are decided only while the program runs.

### Reproduce indexing and target evaluation

Use Git, Node 24.24.0, npm, Python 3.12 and a release build of Memento. Run from the repository root. Both tools receive only the tracked input files. The checker and SpannerCG loader use dependencies from the built checkout.

```sh
D="$(mktemp -d)"
git clone https://github.com/cloudspannerecosystem/spannercg "$D/input"
git -C "$D/input" checkout b4f30132ff1c80596efc96154861bfd3c344b17d
(cd "$D/input" && npm ci --ignore-scripts && npm run build)
npm install --prefix "$D/scip" @sourcegraph/scip-typescript@0.6.2
"$D/scip/node_modules/.bin/scip-typescript" index --cwd "$D/input" --output "$D/index.scip" --no-progress-bar
python3 eval/indexer.py "$D/input" --spannercg "$D/input" --repeats 5 --output "$D/timings.json"
python3 eval/targets.py "$D/input" --typescript-root "$D/input" --scip "$D/index.scip" \
  --spannercg "$D/input" --output "$D/calls.json"
```

Omit `--spannercg` to run Memento alone. The [evaluation code](https://github.com/s1liconcow/memento/tree/main/eval) includes the driver, all five timing pairs and the target counts.

## Code search

Can Memento find the right piece of code from a plain-language question? With the optional model, the right snippet was in the top ten for 75.2% of 500 questions. Matching words alone reached 64.0%.

The questions come from a public test called CoSQA. The [test script](cosqa.py) saves 6,267 code snippets in Memento and searches them with the same tools your agent uses. We adjusted the ranking on a separate set of 500 [development questions](cosqa-development.json) and measured it on the [test questions](cosqa-test.json).

| Search type | Recall at 1 | Recall at 10 | MRR at 10 | p50 | p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Words only | 29.6% | 64.0% | 0.4053 | 0.823 ms | 6.806 ms |
| Words and meaning (Potion Code v2) | 37.0% | 75.2% | 0.4848 | 0.975 ms | 1.321 ms |

These snippets stand alone, so the test doesn't cover links between projects. Times vary a little with whatever else the computer is doing. The public model may have seen some of this code during its training.

To repeat the test, [download the model](../references/graph.md#optional-semantic-search) and set `$model` to its folder. Leave out `--model` to match words only.

```sh
python3 eval/cosqa.py "$D/cosqa" --split test --model "$model" --output "$D/code.json"
```

## Conversation search

[Raw results](longmemeval.json) · [Evaluator](longmemeval.py)

Can Memento find the right past conversations? With the optional model, its top five results included every conversation needed for **94.5%** of the questions. That was the best published score we found for a system that runs entirely on your own computer, as of December 25, 2026.

The test is [LongMemEval-S](https://github.com/xiaowu0162/LongMemEval). Each question comes with about 48 conversations, and one to six of them hold the answer. We saved each history in Memento and searched for whole conversations with [`sessions`](../references/graph.md#conversation-search).

We scored the 470 questions that have an answer, using the test authors' own measures. Recall at 5 counts a question only when **every** needed conversation is in the top five. We chose the settings on half of the questions and scored the other half once.

| Questions | Search type | Recall at 3 | Recall at 5 | Recall at 10 | NDCG at 10 | p50 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Test half, 236 | Words only | 85.2% | 89.0% | 93.6% | 95.0% | 1.3 ms |
| Test half, 236 | Embedding model | 86.4% | **94.9%** | 97.9% | 96.7% | 36 ms |
| All 470 | Words only | 83.0% | 87.7% | 92.8% | 93.1% | 1.3 ms |
| All 470 | Embedding model | 86.0% | **94.5%** | 97.5% | 95.6% | 37 ms |

These are the strongest published scores that we found on December 25, 2026. Each comes from its authors, and we did not rerun the systems. A dash marks a score that they do not report.

| System | Runs locally | Recall at 3 | Recall at 5 | Recall at 10 | NDCG at 10 |
| --- | --- | ---: | ---: | ---: | ---: |
| **Memento with the embedding model** | yes | **86.0%** | 94.5% | **97.5%** | **95.6%** |
| [gbrain with a reranker](https://github.com/garrytan/gbrain-evals/blob/main/docs/benchmarks/2026-05-07-longmemeval-s.md) | no | — | **95.5%** | — | — |
| [gbrain without a reranker](https://github.com/garrytan/gbrain-evals/blob/main/docs/benchmarks/2026-05-07-longmemeval-s.md) | no | — | 93.4% | — | — |
| [MemHouse](https://memhouse.org/benchmarks/) | yes | — | 91.7% | 97.2% | 94.6% |
| [Mnemoteca](https://github.com/gandazgul/mnemoteca/tree/main/benchmarks/results) | yes | — | 93.4% | — | — |
| [Palace with a reranker](https://dev.to/icegaming/991-on-longmemeval-no-llm-no-re-ranker-no-gpu-beat-that-ok8) | yes | — | 92.6% | — | — |
| [Qenlo Memory](https://agihunt.info/en/p/1a28396eb5eaaf6ee0b09309f12) | yes | — | 92.3% | 97.2% | 93.8% |
| [Palace](https://dev.to/icegaming/991-on-longmemeval-no-llm-no-re-ranker-no-gpu-beat-that-ok8) | yes | — | 91.9% | — | — |
| [Cogito](https://github.com/meridian21lab/cogito-mem/pull/10) | yes | — | 91.3% | — | — |
| [EdgeMem](https://arxiv.org/abs/2609.05553) | yes | 81.5% | — | 93.8% | 92.8% |
| [MemGAS](https://arxiv.org/abs/2505.19549) | no | 78.5% | — | 94.5% | 90.0% |

**How close is it?** The 95% interval for Memento's 94.5% runs from 92.3% to 96.6%. Both gbrain scores and Mnemoteca's fall inside that range, so those systems may be equally good. We couldn't open gbrain's December 5 update, and its current scores may be higher.

**Scores measured differently.** Not every system reports the same thing:

- Mnemoteca publishes 93.6% for all 500 questions. We worked out its score for the same 470 from its published answers.
- Papers don't always say which version of NDCG they use.
- [HivemindOS](https://hivemindos.app/docs/for-users/features/shared-brain-benchmarks) reports the share of needed conversations found in the top five over all 500 questions: 95.1% without model calls and 98.4% with a hosted reranker. Memento finds 97.3% over the 470.
- Several systems publish 97% to 99% at five results for finding *any* needed conversation. Memento reaches 99.1% on that measure.
- MCP Memory Graph reports [92.8% with a local reranker](https://github.com/YonasValentin/mcp-memory-graph/blob/HEAD/docs/BENCHMARKS.md) on 419 of the questions.

[Alaya](https://pypi.org/project/alaya-mcp/0.6.4/) also runs locally and limits the answer to 4,000 tokens instead of a number of results. It returns every needed conversation for 97.9% of the questions. With the same limit and 20 results, Memento returns them for **99.1%**. The two systems choose different excerpts, so this compares which conversations were found and not how much of each was shown.

On [LoCoMo](#comparison-with-other-memory-systems), the same search finds every cited conversation in the top five for 79.6% of the questions in the last five histories, against 77.8% when single turns are searched.

A larger embedding model, dates in the question and more word scores gave no gain on the tuning half. A local reranker raised recall at 5 there from 94.0% to 95.7%, but lowered it from 94.9% to 94.1% on the test half, so we removed it.

```sh
curl -fLSs https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned/resolve/main/longmemeval_s_cleaned.json -o "$D/longmemeval.json"
python3 eval/longmemeval.py "$D/longmemeval.json" --jobs 4
# About 50 minutes on four CPUs, because every turn is embedded.
python3 eval/longmemeval.py "$D/longmemeval.json" --dialogue "$HOME/.memento/dialogue-model"
# Twenty results within 4,000 tokens.
python3 eval/longmemeval.py "$D/longmemeval.json" --dialogue "$HOME/.memento/dialogue-model" --results 20 --tokens 4000
```

## Large teams and reliability

[Raw results](scale.json) · [Generator](scale.py) · [Regression tests](integration.py)

Does Memento stay fast with a lot of notes? We loaded 100,000 made-up decisions from 2,000 projects and 100 teams on one Linux x86-64 computer with nine CPUs.

- **Loading everything** from the local disk took 5.95 seconds and used about 69 MB of storage.
- **Looking up a named decision** took 0.231 ms or less for 95% of lookups.
- **Searching for a rare term** took 0.297 ms or less for 95% of searches.
- **Searching for a term found in 10% of the notes** took 31.478 ms or less for 95% of searches.

We also ran 400 rare-term searches across eight programs at once as a quick check. We haven't tested 2,000 people at the same time, long periods of heavy use, shared S3 storage or search by meaning at this size.

Two sets of tests check that Memento behaves correctly. The [product tests](product.py) follow a user's path: setting up new projects, connecting five AI tools, finding code and notes across teams, getting the same answer on the command line and through MCP, retiring notes and reading shared projects without being able to change them.

The integration tests cover what happens underneath, such as access limits, repeated and expired notes, several people writing at once, damaged history, publishing and restarts. Some optional tests use the official MCP toolkit and Moto, which imitates Amazon S3 on your own computer. You don't need an AWS account.

```sh
cargo fmt --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
cargo build --release --locked
python3 -m pip install mcp==1.30.0 'moto[server]==5.2.7'
TEST_SDK=1 TEST_MOTO=1 python3 eval/integration.py
TEST_MOTO=1 python3 eval/product.py
python3 eval/scale.py --output "$D/scale.json"
```

Use `python3 eval/product.py` and `python3 eval/integration.py` with Python 3.12+ for a local subset after building. The optional integrations skip automatically unless their test variables are set. See the evaluation directory for the separate legacy transport fixture.

### Performance changes in December 2026

In December 2026 we made most operations faster. We compared [`e521c44`](https://github.com/s1liconcow/memento/tree/e521c44) with the version that followed it on a Linux x86-64 computer with four CPUs, switching between the two. Each row shows the average speedup over the listed number of paired runs.

| Workload | Speedup | Pairs |
| --- | ---: | ---: |
| One `ask` from the command line | 15.9× | 6 |
| Repeated `ask` over MCP | 2.4× | 6 |
| Index an unchanged checkout | 2.1× | 6 |
| Index one edit | 1.6× | 6 |
| Index a checkout for the first time | 1.6× | 6 |
| Restore 100,000 memories from 2,000 projects | 2.7× | 6 |
| Team search over 100,000 memories | 5.4× | 8 |
| Broad `ask` over 100,000 memories | 1.5× | 6 |

Searches for rare terms became about 10% faster, and searches with only a few matches didn't change. Searches for one topic found in 10% of the notes became about 2% slower (5.4 to 5.5 ms). We measured that by switching 1,000 searches between two running servers, three times over.

Memento now loads several projects at once. That raised peak memory use by about half when loading 20 projects with 5,000 notes each (from 60 to 89 MB), and cut it by a third when loading 64 projects.

## Comparison with other memory systems

[Interactive results](https://s1liconcow.github.io/memento/site/#compare) · [Scoring and limitations](https://s1liconcow.github.io/memento/site/retrieval.html) · [Runner](compare.py)

Memento found the right result more often than two award-winning open-source memory systems, both for code and for conversations. It led whether we counted the first result, the first five or the first ten.

We chose the two open-source [winners of the Agent Memory Leaderboard's Cycle 2](https://agentmemories.ai/blog?post=phase2-csig-finals-20261210) because their code is public. All systems used the same model to compare meaning. We ran these tests ourselves, and the official leaderboard uses different tasks. They measure search only, so they don't rank every memory system or show how well an agent would do with each one.

| System | CoSQA hits in 10 | Hit rate | LoCoMo hits in 10 | Hit rate |
| --- | ---: | ---: | ---: | ---: |
| Memento 0.3.0 | 376 / 500 | **75.2%** | 1,010 / 1,536 | **65.8%** |
| InsightMem | 282 / 500 | 56.4% | 945 / 1,536 | 61.5% |
| Resurface | 317 / 500 | 63.4% | 925 / 1,536 | 60.2% |
| Vector search (meaning only) | 341 / 500 | 68.2% | 810 / 1,536 | 52.7% |

We ran the [Memento source at ccb65c5](https://github.com/s1liconcow/memento/tree/ccb65c5162d766efdd8264e349fcf0a785a865bc) through MCP write and search with 1,800 output tokens. All systems used one search per question with a ten-result limit. Top 1 and 5 are prefixes of this ranking. The [encoder adapter](../examples/bench_embed.rs) shares the production tokenizer, model weights and quantization with the reference systems. Each system retains its own source handling and scoring. Timing and response lengths are outside this comparison.

- [InsightMem](https://github.com/Kline-song/InsightMem/tree/b34b7c00f1994ea042b83bee318d2a1b33f6cdec) uses its default coding service with tool messages for snippets and user messages for dialogue. Returned chunk and merged-span IDs map to the original record. Repeated sources consume slots.
- [Resurface](https://github.com/lilysttail/Resurface/tree/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a) uses its core keyword and dense paths with reciprocal rank fusion. We disable session reordering and use zero neighbors and no extra reranking. The evaluator checks vector coverage at ingestion and dense participation on every query.
- The control ranks full records by exhaustive cosine similarity. All three memory systems use optional [Potion Code v2](https://huggingface.co/minishlab/potion-code-16M-v2), which specializes in code. These settings can differ from the authors’ recommended configurations, especially for conversations.

For [CoSQA](https://aclanthology.org/2021.acl-long.442/) we use the same public retrieval test and 6,267 candidate IDs as the code search test above. For [LoCoMo](https://snap-research.github.io/locomo/) we index 5,882 speaker-prefixed text turns in ten isolated conversations. We keep categories 1–4, parse jointly listed IDs, normalize leading zeros and stray colons, discard nonexistent turn references and skip the four questions left without a usable reference. Category 5 asks adversarial questions and is excluded. A match on any cited turn suffices, even for multi-hop questions. These are retrieval tests on previously available data. The public pretrained encoder could have seen some examples.

Each rank array follows dataset order after filtering. Zero denotes a miss, and 1–10 give the first matching position. Hit@k is the fraction with a rank from 1 through k. MRR@10 averages reciprocal ranks with zero for misses. We pool questions across conversations. The report also counts hits unique to either system in paired comparisons with each track winner. The ten conversations are the independent histories, so drawing conclusions from small differences needs new data.

### Conversation ranking after the comparison

After that comparison, Memento got better at finding past messages. It now [looks at the messages around each one](../references/graph.md#how-ranking-works). We tuned this on the first five LoCoMo conversations and tested it on the last five. We didn't run the other systems again, so the table above still shows the older version.

| Questions | Search type | Hits in 10 before | Hits in 10 after | MRR at 10 before | MRR at 10 after |
| --- | --- | ---: | ---: | ---: | ---: |
| Last five conversations | Words only | 485 / 776 | 615 / 776 | 0.4034 | 0.5444 |
| Last five conversations | Potion Code v2 | 499 / 776 | 619 / 776 | 0.4136 | 0.5420 |
| All ten conversations | Words only | 987 / 1,536 | 1,226 / 1,536 | 0.4211 | 0.5507 |
| All ten conversations | Potion Code v2 | 1,010 / 1,536 | 1,229 / 1,536 | 0.4281 | 0.5490 |

The CoSQA code search results didn't change, and neither did the answers to the 60 coding tasks.

### Reproduce the comparison

From the repository root on Linux with Python 3.12, Rust, Git and curl, use an isolated environment. Review third-party code and dataset licenses before running it. LoCoMo is licensed CC BY-NC 4.0. The repository contains scores only. The commands below download pinned public inputs to a temporary directory. The runner verifies the Python source and dataset digests and the Rust encoder checks both model files.

```sh
cargo build --release --locked --bin memento --example bench_embed
D="$(mktemp -d)"
python3 -m venv "$D/env"
. "$D/env/bin/activate"
python -m pip install numpy==2.3.5 python-dotenv==1.2.2
mkdir -p "$D/model" "$D/insight" "$D/resurface"
curl -fLSs https://codeload.github.com/Kline-song/InsightMem/tar.gz/b34b7c00f1994ea042b83bee318d2a1b33f6cdec -o "$D/insight.tgz"
curl -fLSs https://codeload.github.com/lilysttail/Resurface/tar.gz/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a -o "$D/resurface.tgz"
tar -xzf "$D/insight.tgz" -C "$D/insight" --strip-components=1
tar -xzf "$D/resurface.tgz" -C "$D/resurface" --strip-components=1
curl -fLSs https://raw.githubusercontent.com/snap-research/locomo/3eb6f2c585f5e1699204e3c3bdf7adc5c28cb376/data/locomo10.json -o "$D/locomo10.json"
for file in model.safetensors tokenizer.json
do
  curl -fLSs "https://huggingface.co/minishlab/potion-code-16M-v2/resolve/e9d2a44ca6a05ac6685f3b23709ea57eb7352d5b/$file" -o "$D/model/$file"
done
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 PYTHONHASHSEED=42
python eval/compare.py "$D" "$D/model" --jobs 4 --output "$D/results.json"
diff -u eval/comparison.json "$D/results.json"
```

The runner fetches both CoSQA files on first use. Each worker indexes the entire corpus even when the code questions are split across workers. Use `--jobs 1` to reduce memory use. Use `--systems memento` to run just Memento. For a quick offline check against the committed ranks, run `python3 eval/comparison_site.py`. After reviewing new results, replace `eval/comparison.json` and run the same command with `--write` to regenerate the landing table and report. Review the prose and comparison scope before publishing.

## Answering questions about long chats

This test goes beyond search and checks the final answers to questions about long conversations. Honcho is another memory system.

**Memento with Codex scored 91.27% and Honcho scored 91.35%** when each system was graded separately and Memento's answers included dated quotes. That gap is too small to name a winner. Without the quotes, Honcho scored higher.

Those scores average the ten conversations equally. Counting every question equally instead gives Memento 1,406 correct answers and Honcho 1,403. Memento got 79 right that Honcho missed, and Honcho got 76 right that Memento missed.

[Honcho's own published score is 89.9%](https://honcho.dev/evals/), with GPT-4o-mini as the judge. We get 89.91% when we average the ten conversations in its [published results](https://github.com/plastic-labs/honcho-benchmarks/tree/20c497bff02ff8737268be6d91c197767dc7bac0/a1d689b), or 89.48% (1,378 of 1,540) when we count every question equally. Everywhere else in this section, each conversation has the same weight.

**We used [Clef Flash](https://developers.cloudflare.com/workers-ai/models/clef-flash/) to grade both systems.** It's an AI model that judges whether an answer is right. For Memento, Codex wrote the answers. For Honcho, we used its published answers, which Claude Haiku 4.5 wrote.

The two systems used different models and different amounts of text, so this doesn't show the effect of memory alone. Our scores also can't be compared directly with the published 89.9%, because the judge is different.

| How answers were graded | Memento + Codex | Honcho | Difference in points | 95% interval |
| --- | ---: | ---: | ---: | ---: |
| Side by side | 80.6% | 92.1% | −11.5 | −13.6 to −9.6 |
| Separately | 85.6% | 91.3% | −5.8 | −8.6 to −3.4 |
| Separately, with Memento quotes | 91.3% | 91.3% | −0.08 | −1.37 to +1.21 |

**Without quotes, Honcho led on every conversation.** When Clef saw both answers together, it accepted 1,246 from Memento and 1,417 from Honcho. When it saw one at a time, it accepted 1,323 and 1,403. In that second run, both systems passed on 1,250 questions, only Memento on 73, only Honcho on 153 and neither on 64.

We calculated the differences before rounding. The intervals come from resampling the ten conversations 20,000 times (seed 42). They show how much results vary between conversations, but not how much they would change with a different judge or model.

**The judge made mistakes.** Some answers contained the full correct answer word for word, which the instructions said to accept. Clef rejected some of them anyway:

| System | Answers with the full correct text | Rejected, both together | Rejected, one at a time |
| --- | ---: | ---: | ---: |
| Memento | 565 | 77 | 54 |
| Honcho | 654 | 32 | 35 |

We left every decision as it was. When it graded Honcho's answers one at a time, Clef agreed with the original judge on 1,427 of 1,540. That sounds high, but the original judge accepted most answers. Accepting everything would have matched it on 1,378.

### What the reader saw

We used all 1,540 questions in categories 1 through 4, including four without a usable evidence ID. We excluded the adversarial category. For every question we checked the ID, wording, category, reference and evidence list against the archive.

The [tested version of Memento](https://github.com/s1liconcow/memento/tree/6b7596872a4542f8df9a82c5f8b7e39c192b6b0d) wrote one episode per dated session to an isolated store for each conversation. Each episode included speakers, text, available image captions and date anchors for yesterday and the previous week. We searched through MCP with Potion Code v2 and retrieved eight session IDs per question. The reader saw those ranked hints and the union of retrieved sessions in time order. That union covered **all 272 sessions and 5,882 turns**, so Codex had the full conversations. This test therefore says nothing about saving tokens.

Of the 1,536 questions with usable citations, 1,434 had at least one cited session among the eight hints and 1,273 had every cited session. Session coverage is easier than [retrieving individual turns](#comparison-with-other-memory-systems). Neither number measures answer accuracy.

One Codex session wrote short answers in batches. Its prompts shuffled the questions and left out the categories, correct answers, evidence and Honcho's answers. The same session also ran the evaluation and could have opened the public files, so we relied on instructions to keep it from looking. We saved and fingerprinted all answers before checking the scores. This is our own test on public data, and the model may have seen some of that data during training.

### Grading and the follow-up experiment

Clef received up to five questions per request, each with its reference and messages matching its listed evidence IDs. The first run hid system names and used a hash of each question ID and conversation to choose A/B order. Both answers could pass or fail. The second run kept questions in the same groups and presented one system at a time. A score of at least 0.5 counted as a pass in both formats.

After reviewing the initial results, we tried adding dated quotes to the frozen Codex answers. Memento searched individual turns twice for each question, first with the question and then with the question and answer together. We combined the two rankings, favored statements from the named speaker and attached one or two excerpts. We used only the conversation, question and first answer to choose them. We checked every excerpt against its original speaker, text and date. At least one of the selected turns matched a benchmark citation on 972 of the 1,536 questions with usable citations.

We ran separate grading on all 1,540 augmented answers and reused the identical Honcho requests and verdicts. Clef accepted **113 previously rejected answers** and rejected 30 previously accepted ones. The change averaged **+5.7 points** across conversations, with a paired interval of +3.7 to +7.8 points. The largest increase in accepted answers came on time questions, from 242 to 278 out of 321. Quotes add evidence and also make the answer longer, and either could sway the judge. We tried this after seeing results on the same questions, so it still needs a test on new ones.

### Replay the answer evaluation

Run `python3 eval/locomo.py audit` to recompute the table, paired differences and intervals offline. In `eval/locomo.json`, each row follows the archive’s question order and holds the category, Honcho’s original boolean, then four Clef scores in the order shown in `columns`. The report includes checksums for the reader inputs and answers. It omits source dialogue and answer text.

To run the experiment, start with the release binary, LoCoMo data and Potion files from [the retrieval setup](#reproduce-the-comparison). Set `W` to a new run directory or the root of the extracted private replay. Both scripts check the public input digests.

```sh
W="${W:-$D/answers-run}"
python eval/locomo.py prepare "$D/locomo10.json" "$W" "$D/model"
# For a new run, give the reader only readers/conv-*.txt, one file at a time.
# Save answers/conv-*.tsv in the requested order and freeze them before grading.
curl -fLSs https://raw.githubusercontent.com/plastic-labs/honcho-benchmarks/20c497bff02ff8737268be6d91c197767dc7bac0/a1d689b/locomo_results_20251215_175728.json -o "$D/honcho.json"
python eval/locomo.py blind "$D/locomo10.json" "$W" "$D/honcho.json"
```

For each request in `$W/blind` and `$W/separate/blind`, save the Workers AI result object under the same filename in the adjacent `verdicts` directory. The optional commands below send data to Cloudflare and can incur charges. Skip this block when replaying saved responses.

```sh
set -eo pipefail
endpoint="https://api.cloudflare.com/client/v4/accounts/$CLOUDFLARE_ACCOUNT_ID/ai/run/@cf/cloudflare/clef-flash"
for run in "$W" "$W/separate"
do
  for request in "$run"/blind/*.json
  do
    out="$run/verdicts/${request##*/}"
    test ! -e "$out" || continue
    curl -fsS -H "Authorization: Bearer $CLOUDFLARE_API_TOKEN" \
      -H 'Content-Type: application/json' --data-binary "@$request" "$endpoint" \
      | jq -ce 'select(.success) | .result' > "$out.tmp"
    mv "$out.tmp" "$out"
  done
done
```

Score the saved responses with the same requests and answer set. A new reader or classifier run can vary.

```sh
python eval/locomo.py score "$D/locomo10.json" "$W" "$D/honcho.json" > "$W/scores.json"
python eval/locomo.py audit "$W/scores.json"
```

### Grade with Honcho’s original prompts

The [original evaluator](https://github.com/plastic-labs/honcho/tree/a1d689bdbb0e3d7786710625e7130e3db37f6108/tests/bench) grades one answer at a time with GPT-4o-mini. We verified that all 1,540 generated system and user messages matched its prompt builder, including captions and the handling of missing evidence. We have no GPT-4o-mini score for Memento. These commands export requests and parse completed results locally. Submission is separate. The parser rejects duplicate, missing, malformed or mismatched responses and ties each result to the answer’s digest.

```sh
curl -fLSs https://raw.githubusercontent.com/plastic-labs/honcho/a1d689bdbb0e3d7786710625e7130e3db37f6108/tests/bench/locomo_common.py -o "$D/locomo_common.py"
python eval/locomo_batch.py "$D/locomo10.json" "$W" --templates "$D/locomo_common.py" > "$W/requests.jsonl"
# After a completed OpenAI Batch run, save its output as results.jsonl.
python eval/locomo_batch.py "$D/locomo10.json" "$W" --results "$W/results.jsonl"
```

### Repeat the experiment with dated excerpts

Run this after the separate judgments are saved. The second command checks the archived answer requests byte for byte and reuses their existing verdicts. For new runs, repeat the Cloudflare loop above with only `"$W/cited/separate"` as the run directory. It skips the saved control responses.

```sh
python eval/locomo_sources.py prepare "$D/locomo10.json" "$W" "$D/model"
python eval/locomo_sources.py blind "$D/locomo10.json" "$W" "$D/honcho.json"
# Restore or collect the remaining verdicts before scoring.
python eval/locomo_sources.py score "$D/locomo10.json" "$W" "$D/honcho.json" "$W/scores.json" > "$W/cited-scores.json"
python eval/locomo_sources.py audit "$W/cited-scores.json" --original "$W/scores.json"
```

Run `python eval/locomo_sources.py audit` without arguments to check the committed results. To export grading requests for the answers with excerpts, use `"$W/cited"` as the working directory for `locomo_batch.py`.
