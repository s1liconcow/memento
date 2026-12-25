# Benchmark methods

We evaluate code repairs, retrieval costs and indexing separately. The repair pilot tests changes made by a model. The retrieval replay counts the text that tools return. Neither measures total model usage across an entire coding session.

## Patch quality

**GPT-6 Luna solved 47 of 60 issues with Memento and 45 without it.** It gained five fixes and lost three. The net change was **+3.3 percentage points**. The approximate 95% paired interval runs from **−5.0 to +13.3 points**. A drop remains plausible, and the strict check for lost fixes failed.

| SWE-bench Pro project | Luna | + Memento | Both | Gained | Lost | Neither |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ansible | 23/30 | 24/30 | 22 | 2 | 1 | 5 |
| qutebrowser | 22/30 | 23/30 | 20 | 3 | 2 | 5 |
| **Total** | **45/60** | **47/60** | **42** | **5** | **3** | **10** |

[Inspect every patch outcome](https://s1liconcow.github.io/memento/site/repairs.html) including the three losses. The unit of analysis is an issue. The 7,037 test occurrences include repeated tests across revisions.

### Which issues qualified

We froze Memento at `eb53d0a` before running the 120 sessions. We used the [public SWE-bench Pro test split](https://huggingface.co/datasets/ScaleAI/SWE-bench_Pro) and two Python projects with locally runnable tests. After excluding IDs in the retrieval and previous repair sets, 82 Ansible and 43 qutebrowser issues remained. Within each project we sorted by the SHA-256 of `memento-60-v1/` followed by the instance ID. To reduce duplicate problems, we removed cases whose failing test names had at least 50% Jaccard overlap with a previously used or earlier retained case. We stripped parameter suffixes before comparing test names.

We took the first 30 qualifying issues per project. Of the first 42 candidates in each list, nine qutebrowser issues overlapped. Twelve Ansible and three qutebrowser issues did not meet both control checks in the available environments. The 60 selected IDs are distinct from earlier runs. Similar code and related failure modes can still recur.

### What the model received

Each patch came from a fresh hosted Codex session running `gpt-6-luna` at medium reasoning effort. Both sides received the same base source, problem statement, requirements and interface, without Git history or benchmark patches. The last bit of the ordering hash assigned the two session slots. Each session could search files and make one attempt. Instructions prohibited running tests, using the network, reading other attempts or editing tests. No patch received feedback or a second try.

Only the assisted prompt included one unedited MCP `ask` result. We indexed the issue's base checkout alone and took up to 2,048 UTF-8 bytes of the problem plus a newline and the requirements. This tests a supplied answer. It leaves voluntary tool use, persistent team memories and full-session cost unmeasured. The 79,999 hint tokens use the o200k_base tokenizer.

### Scoring and uncertainty

For each issue we applied the held-back test patch in fresh checkouts and ran the exact parameterized pytest IDs. The local Python and Qt environments differ from the official Docker harness. Every reference fix passed. The unmodified base failed at least one target test on 51 issues and could not collect tests on nine. Only changes under `lib/ansible/` or `qutebrowser/` counted, including for the reference fix. A solve requires a clean exit, all failing tests fixed and all existing tests preserved. An expected failure counts only if present in both controls. Missing results, new expected failures, ordinary skips and collection errors fail the patch.

Two attempts also edited documentation. A third edited tests. We discarded those edits before grading against the original benchmark tests. Scoring each of those attempts as a failure would give Luna 44 solves alone and 46 with Memento. No issue was removed.

An exact two-sided McNemar test on the eight differing pairs gives **p = 0.727**. For the 95% percentile interval we resample whole pairs within each project, keeping 30 per project. The script calculates the bootstrap distribution by convolution, eliminating simulation noise. The interval describes variation across similar issues under an independence assumption. One attempt per condition cannot separate model randomness from the effect of a hint. Neither the project mix nor local test eligibility represents the full benchmark.

We also asked whether fewer than 5% of all issues lose a baseline solve. We set that practical threshold before the run. Three of 60 lost a solve, with a one-sided 95% Clopper-Pearson upper bound of **12.4%** under a common binomial loss model. The run clears neither that threshold nor the stricter rule requiring zero observed losses. Gains cannot cancel losses under the strict rule.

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

## Earlier qutebrowser pilots

On ten new qutebrowser issues from the [SWE-bench Pro public dataset](https://huggingface.co/datasets/ScaleAI/SWE-bench_Pro), **GPT-6 Luna solved the same eight issues with and without Memento**. Both runs missed local file completion and one locale workaround. The ten examples come from a single Python project and include two closely related locale issues. This is a small local evaluation with substantial uncertainty. A tie cannot establish non-inferiority across tasks or models.

| Experiment | Luna alone | Luna with Memento | Lost baseline fixes | Added fixes |
| --- | ---: | ---: | ---: | ---: |
| New issues, three batches | 8/10 | 8/10 | 0 | 0 |
| Development, one issue per session | 8/10 | 7/10 | 1 | 0 |
| Development, batched repeat | 6/10 | 8/10 | 0 | 2 |
| Development, first candidate | 9/10 | 8/10 | 1 | 0 |
| Targeted retest, one issue repeated three times | 0/3 | 2/3 | 0 | 2 |

[Review the issue results](https://s1liconcow.github.io/memento/site/repairs.html) for the outcome of every pair. The last four rows reuse tasks. Adding these rows would overstate the sample size.

### How we ran the pairs

1. Take the ten qutebrowser tasks from the retrieval evaluation set for development. For the new set, exclude all 60 retrieval tasks, sort remaining qutebrowser instances by ID and take the first ten. The cases come from the pinned default test split. Distinct IDs may share code and failure modes.
2. Export each base revision twice without version history or the benchmark's solution and test patches. Both arms receive the problem, requirements and interface. The assisted prompt also includes one unedited MCP `ask` result. It uses a local index of that base alone, with the longest valid UTF-8 prefix of the problem and requirements up to 2,048 bytes. This tests supplied context. Agents did not decide whether to invoke MCP.
3. Use separate hosted Codex sessions with `gpt-6-luna` at medium reasoning effort. Each may read any file in its checkout, edit only product code and make one attempt without running tests, fetching history, using the network or receiving grader feedback. Session grouping follows the batch field in each report. The new set ran in groups of 4, 3 and 3, in the same order in each condition. Those sessions continued into the batched development repeat. The isolated run used 20 independent sessions. Sampling and session context can change results. Session costs and total token counts were unavailable.
4. Apply the held-back test patch to separate clean exports of each candidate, the unmodified base and the reference fix. Run pytest locally with the exact parameterized fail-to-pass and pass-to-pass IDs. The public benchmark's Docker grader was unavailable. All 20 base controls failed and all 20 reference fixes passed. Together the tasks specify 4,873 test case occurrences, including repeats across revisions.
5. Require every failing test to pass and every existing test to stay green. An existing expected failure is allowed only when the same test is marked that way on both controls. Missing results, ordinary skips, new expected failures and candidate collection errors fail the issue. Infrastructure errors stop grading. The report exits nonzero if a single baseline solve disappears, even if other issues improve. A baseline with zero solves cannot establish retention.

### What changed during development

The initial candidate surfaced unrelated version code on a JavaScript compatibility task. We restricted long-question excerpts to high-ranked source paths or exact identifiers and reduced speculative call traces. During the batched repeat, an unaided session confused two different worktrees. We retained that run for inspection and repeated the development set one issue per session.

The isolated run lost a resource-loading fix. The candidate preserved old helper names instead of implementing the requested API. We added a check for similar function names in the leading source file. Replaying all 20 prompts changed one answer. The ten new-task hints were byte-identical. We repeated the affected issue three times per arm in fresh sessions and report all attempts separately. This targeted check informed by a failure cannot serve as independent validation. The earlier isolated score remains in the table.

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

## Recorded Codex retrieval

The original retrieval holdout consists of 30 SWE-bench Pro tasks across three repositories. Both systems surfaced at least one edited path for all 30. MCP reduced aggregate tool-output tokens by **75.3%**. The median per-task reduction was 64.2% and 22 of the 30 tasks cleared 50%. The first 30 development cases informed the file map and inclusion of neighboring files. They are reported separately.

| Set | Tasks | Recorded tokens | MCP tokens | Reduction | Recorded paths found | MCP paths found |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Development | 30 | 363,466 | 71,130 | 80.4% | 97/109 | 95/109 |
| Held-out Flipt | 10 | 109,116 | 22,967 | 79.0% | 37/38 | 36/38 |
| Held-out Navidrome | 10 | 62,387 | 23,883 | 61.7% | 46/50 | 47/50 |
| Held-out qutebrowser | 10 | 123,208 | 26,084 | 78.8% | 14/20 | 19/20 |
| **Held-out total** | **30** | **294,711** | **72,934** | **75.3%** | **97/108** | **102/108** |

[Development details](development.json) · [Held-out details](holdout.json) · [Source](traces.py)

### How well does a single ask work?

One default `ask` per evaluation issue returned 31,036 tokens and surfaced **99 of 108** pre-existing edited paths. All 30 tasks had at least one path hit. This used 89.5% fewer output tokens than the recorded 120 reads. The previous ranker returned 35,414 tokens and found 94 paths. All 94 reappeared with the revised ranker. The equal-call policy still found three more files overall.

This separate policy supplies the raw issue and requirements joined with a newline, taking the longest valid UTF-8 prefix up to 2,048 bytes. The default result budget is 640 tokens for short questions or 1,800 for requests of 42 words or more. The development set informed the adaptive file map and budget. It returned 32,060 tokens and found 98 of 109 files in 30 calls. All held-out tasks were previously used to measure the file and symbol policy, so these are internal regression results. Neither policy runs an LLM.

[Single ask on held-out tasks](ask-holdout.json) · [Single ask on development tasks](ask-development.json)

### What this measures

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

## Live Codex gate

[The live driver](live.py) alternates the order of stock and MCP-assisted runs using the same prompts, model, reasoning effort, base checkouts and read-only sandbox. It runs localization tasks, asking for up to ten paths. It enables a required MCP server only for the treatment. It checks for unexpected MCP calls, requires a single completed turn with usage per arm and records input, cached input, output, adoption, wall time, precision and recall. The gate requires at least 50% fewer summed input plus output tokens including cached input, actual MCP use, positive recall and no decrease in mean recall or precision. This is one localization workload. Before rollout, repeat on your team's own tasks including tested code changes.

The local launch of Codex 0.179.0 failed before the first turn because bubblewrap could not create a NETLINK_ROUTE socket. A read-only CLI supporting Landlock started but returned model access errors. The CLI localization experiment has no successful result. The repair pilot above used hosted Codex sessions. The driver fails on missing usage. It cannot substitute offline output counts.

On a host with working Codex authentication, a supported model, a clean profile and permission to run the sandbox, the following bills up to 60 model sessions for one repeat. Use only public or otherwise approved inputs.

```sh
python3 eval/live.py "$D/holdout" --model "$CODEX_MODEL" --execute --output "$D/paired.json"
```

## Native indexing

We measured Memento against [SpannerCG](https://github.com/cloudspannerecosystem/spannercg) on [SpannerCG's TypeScript checkout](https://github.com/cloudspannerecosystem/spannercg/tree/b4f30132ff1c80596efc96154861bfd3c344b17d) at `b4f3013`. Both indexed fresh copies of the same 652 tracked paths. The table gives medians from five runs per tool on one Linux x86-64 host with nine visible CPUs. We alternated tool order and left the filesystem cache warm.

| Local operation | SpannerCG 0.1.19 | Memento 0.3.0 | Speedup |
| --- | ---: | ---: | ---: |
| Build an empty index | 6,639.44 ms | 2,441.47 ms | 2.7× |
| Refresh an unchanged tree | 929.65 ms | 39.38 ms | 23.6× |
| Append a function to `src/utils.ts` | 811.45 ms | 88.60 ms | 9.2× |

Each operation starts a new process and includes local persistence. Memento uses its Rust `index` command. The Node driver uses SpannerCG's public local writer API, calling `CodeGraph.init` and `indexAll`, then `CodeGraph.open` and `sync`. It uses the project's WebAssembly runtime flag and default worker settings. Timings exclude compilation, checkout preparation, SCIP, network access, publishing and cloud serving. They do not estimate Cloud Spanner latency.

Both tools found the added function exactly once on every run. Memento parsed 548 files on a cold build, zero on refresh and one after the edit. SpannerCG recorded 555 files on the cold build. The two tools extract different graphs. We checked Memento's refreshed sources, documents, typed edges and call sites against a clean rebuild each time. Across the five trials one edit took 82.02 to 91.07 ms with Memento and 768.77 to 1,233.88 ms with SpannerCG.

### Call target accuracy

TypeScript 5.9.3 enumerated 23,900 calls and constructor expressions on that same revision. The scorer kept 4,511 source lines containing a single call with a resolved in-project method, function or constructor body. A correct prediction matches the declaration file and starting line. Precision divides correct predictions by unique proposed targets on eligible lines. Recall divides them by all 4,511 lines, so unanswered calls lower recall.

| Index | Correct | Proposals | Precision | Recall |
| --- | ---: | ---: | ---: | ---: |
| SpannerCG | 4,018 | 4,201 | 95.64% | 89.07% |
| Memento | 3,853 | 4,118 | 93.56% | 85.41% |
| SpannerCG + SCIP | 4,057 | 4,070 | 99.68% | 89.94% |
| Memento + SCIP | 4,231 | 4,232 | 99.98% | 93.79% |

SpannerCG found 165 more targets without compiler input. With the same 218-document SCIP compiler index, Memento found 174 more. The checker generates labels independently of the graphs, although the checker and SCIP producer both use TypeScript semantics. These results cover static navigation on one project. Dynamic dispatch, library calls, lines with multiple calls and other languages are outside this measurement.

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

The [CoSQA evaluator](cosqa.py) ingests 6,267 code snippets. It uses the actual write and search tools and scores the first 10 returned UIDs. A 500-question development split informed snippet ranking and identifier weighting. The [test split](cosqa-test.json) is separate from [development](cosqa-development.json).

| Test profile | Recall@1 | Recall@10 | MRR@10 | Warm p50 | Warm p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust lexical | 29.6% | 64.0% | 0.4053 | 0.823 ms | 6.806 ms |
| Rust + Potion Code v2 | 37.0% | 75.2% | 0.4848 | 0.975 ms | 1.321 ms |

The snippet collection has no graph links. Memento selects the snippet index automatically. Timing samples include host noise. The public pretrained model may have seen some of this code.

With the [pinned model files](../references/graph.md#optional-semantic-search) in `$model`, run the following. Omitting `--model` runs only the lexical baseline.

```sh
python3 eval/cosqa.py "$D/cosqa" --split test --model "$model" --output "$D/code.json"
```

## Conversation search

[Raw results](longmemeval.json) · [Evaluator](longmemeval.py)

[LongMemEval-S](https://github.com/xiaowu0162/LongMemEval) hides the one to six conversations that answer a question among about 48. We index each history through MCP and ask for whole conversations with [`sessions`](../references/graph.md#conversation-search). Scores use the authors' retrieval metrics on the 470 questions that have an answer. Recall at 5 counts a question only when **every** needed conversation is in the top five. We chose the settings on half of the questions and scored the other half once.

| Questions | Profile | Recall at 3 | Recall at 5 | Recall at 10 | NDCG at 10 | Warm p50 |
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

The 95% bootstrap interval of the 94.5% is 92.3% to 96.6%, so the two gbrain rows and Mnemoteca are within the uncertainty. Mnemoteca publishes 93.6% for all 500 questions. We recomputed its score for the same 470 from its published result for each question. Papers do not always say which NDCG variant they use. [HivemindOS](https://hivemindos.app/docs/for-users/features/shared-brain-benchmarks) reports the share of needed conversations found in the top five over all 500 questions: 95.1% without model calls and 98.4% with a hosted reranker. Memento finds 97.3% over the 470. Several systems publish 97% to 99% at five results for finding *any* needed conversation. Memento reaches 99.1% on that measure. MCP Memory Graph reports [92.8% with a local reranker](https://github.com/YonasValentin/mcp-memory-graph/blob/HEAD/docs/BENCHMARKS.md) on 419 of the questions. We could not open gbrain's December 5 update, so its current scores may be higher.

[Alaya](https://pypi.org/project/alaya-mcp/0.6.4/) also runs locally and limits the answer to 4,000 tokens instead of a number of results. It returns every needed conversation for 97.9% of the questions. With the same limit and 20 results, Memento returns them for **99.1%**. The two systems choose different excerpts, so this compares which conversations were found and not how much of each was shown.

On [LoCoMo](#memory-system-comparison), the same search finds every cited conversation in the top five for 79.6% of the questions in the last five histories, against 77.8% when single turns are searched.

A larger embedding model, dates in the question and more word scores gave no gain on the tuning half. A local reranker raised recall at 5 there from 94.0% to 95.7%, but lowered it from 94.9% to 94.1% on the test half, so we removed it.

```sh
curl -fLSs https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned/resolve/main/longmemeval_s_cleaned.json -o "$D/longmemeval.json"
python3 eval/longmemeval.py "$D/longmemeval.json" --jobs 4
# About 50 minutes on four CPUs, because every turn is embedded.
python3 eval/longmemeval.py "$D/longmemeval.json" --dialogue "$HOME/.memento/dialogue-model"
# Twenty results within 4,000 tokens.
python3 eval/longmemeval.py "$D/longmemeval.json" --dialogue "$HOME/.memento/dialogue-model" --results 20 --tokens 4000
```

## Scale and correctness

[Raw results](scale.json) · [Generator](scale.py) · [Regression tests](integration.py)

On a Linux x86-64 host with nine visible CPUs, 2,000 separate synthetic project logs across 100 teams and 100,000 total decisions restored from local disk in 5.95 seconds. The SQLite cache used 69,066,752 bytes. Warm single-process p95 was 0.231 ms for key reads, 0.297 ms for distinctive search terms and 31.478 ms for terms matching 10% of the collection. The eight-process burst ran 400 distinctive lookups after warmup. Treat this as a short concurrency smoke test. It does not estimate steady-state capacity, remote S3 throughput, semantic search latency at that scale or 2,000 simultaneous users.

The [product suite](product.py) checks fresh Git checkouts, five harness registrations in isolated homes, cross-team discovery using code and memory, CLI/MCP answer parity, retirement and read-only access to discovered S3 projects. The integration suite exercises memory round trips, typed graph traversal, scoped access, invalidation, idempotence, TTLs, independent writers, pack fallback, corrupt history and delta handling, publication and restart. Optional tests use the official MCP SDK and Moto on a loopback port. Real AWS credentials are unnecessary.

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

We compared [`e521c44`](https://github.com/s1liconcow/memento/tree/e521c44) with the version that followed it on a four-CPU Linux x86-64 host. Runs alternated between the two binaries. Each row gives the mean speedup over the listed pairs.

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

Distinctive searches became about 10% faster and searches for a handful of matches did not change. Searches for one topic that matches 10% of the collection became about 2% slower (5.4 to 5.5 ms), measured by alternating 1,000 queries between two running servers three times.

Restores now read projects in parallel. In our tests the peak memory of a small restore grew by about half (from 60 to 89 MB for 20 projects of 5,000 memories), while a restore of 64 projects used a third less.

## Memory system comparison

[Interactive results](https://s1liconcow.github.io/memento/site/#compare) · [Scoring and limitations](https://s1liconcow.github.io/memento/site/retrieval.html) · [Runner](compare.py)

Memento led this local comparison on both public datasets at cutoffs 1, 5 and 10. We selected the two open-source [Agent Memory Leaderboard Cycle 2 winners](https://agentmemories.ai/blog?post=phase2-csig-finals-20261210) for their published implementations. The scores below come from our own tests with a shared encoder. The official leaderboard evaluates different tasks. This experiment measures retrieval and gives no global ranking or end-to-end agent score.

| System | CoSQA hits in 10 | Hit rate | LoCoMo hits in 10 | Hit rate |
| --- | ---: | ---: | ---: | ---: |
| Memento 0.3.0 | 376 / 500 | **75.2%** | 1,010 / 1,536 | **65.8%** |
| InsightMem | 282 / 500 | 56.4% | 945 / 1,536 | 61.5% |
| Resurface | 317 / 500 | 63.4% | 925 / 1,536 | 60.2% |
| Cosine similarity | 341 / 500 | 68.2% | 810 / 1,536 | 52.7% |

We ran the [Memento source at ccb65c5](https://github.com/s1liconcow/memento/tree/ccb65c5162d766efdd8264e349fcf0a785a865bc) through MCP write and search with 1,800 output tokens. All systems used one search per question with a ten-result limit. Top 1 and 5 are prefixes of this ranking. The [encoder adapter](../examples/bench_embed.rs) shares the production tokenizer, model weights and quantization with the reference systems. Each system retains its own source handling and scoring. Timing and response lengths are outside this comparison.

- [InsightMem](https://github.com/Kline-song/InsightMem/tree/b34b7c00f1994ea042b83bee318d2a1b33f6cdec) uses its default coding service with tool messages for snippets and user messages for dialogue. Returned chunk and merged-span IDs map to the original record. Repeated sources consume slots.
- [Resurface](https://github.com/lilysttail/Resurface/tree/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a) uses its core keyword and dense paths with reciprocal rank fusion. We disable session reordering and use zero neighbors and no extra reranking. The evaluator checks vector coverage at ingestion and dense participation on every query.
- The control ranks full records by exhaustive cosine similarity. All three memory systems use optional [Potion Code v2](https://huggingface.co/minishlab/potion-code-16M-v2), which specializes in code. These settings can differ from the authors’ recommended configurations, especially for conversations.

For [CoSQA](https://aclanthology.org/2021.acl-long.442/) we use the same public retrieval test and 6,267 candidate IDs as the code search test above. For [LoCoMo](https://snap-research.github.io/locomo/) we index 5,882 speaker-prefixed text turns in ten isolated conversations. We keep categories 1–4, parse jointly listed IDs, normalize leading zeros and stray colons, discard nonexistent turn references and skip the four questions left without a usable reference. Category 5 asks adversarial questions and is excluded. A match on any cited turn suffices, even for multi-hop questions. These are retrieval tests on previously available data. The public pretrained encoder could have seen some examples.

Each rank array follows dataset order after filtering. Zero denotes a miss, and 1–10 give the first matching position. Hit@k is the fraction with a rank from 1 through k. MRR@10 averages reciprocal ranks with zero for misses. We pool questions across conversations. The report also counts hits unique to either system in paired comparisons with each track winner. The ten conversations are the independent histories, so drawing conclusions from small differences needs new data.

### Conversation ranking after the comparison

The table above describes the pinned version. Memento later learned to [rank conversation turns with their neighbors](../references/graph.md#how-ranking-works). We chose the weights on the first five LoCoMo conversations and kept the last five for testing. The other systems were not run again.

| Questions | Profile | Hits in 10 before | Hits in 10 after | MRR@10 before | MRR@10 after |
| --- | --- | ---: | ---: | ---: | ---: |
| Last five conversations | Lexical | 485 / 776 | 615 / 776 | 0.4034 | 0.5444 |
| Last five conversations | Potion Code v2 | 499 / 776 | 619 / 776 | 0.4136 | 0.5420 |
| All ten conversations | Lexical | 987 / 1,536 | 1,226 / 1,536 | 0.4211 | 0.5507 |
| All ten conversations | Potion Code v2 | 1,010 / 1,536 | 1,229 / 1,536 | 0.4281 | 0.5490 |

CoSQA results stayed the same. The 60 replayed coding answers are byte-identical.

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

## LoCoMo answer quality

**Memento with Codex scored 91.27% and Honcho scored 91.35%** when we graded each system separately and included dated quotes from Memento. The 0.08-point gap is smaller than the uncertainty across the ten conversations. Counting each question equally instead gives Memento 1,406 passes and Honcho 1,403. Each system passed dozens of questions the other missed, with 79 unique to Memento and 76 unique to Honcho. This exploratory result does not establish a winner.

[Honcho reports 89.9%](https://honcho.dev/evals/) on LoCoMo with GPT-4o-mini judging the answers. Recomputing the mean of its ten conversation scores from the [published results](https://github.com/plastic-labs/honcho-benchmarks/tree/20c497bff02ff8737268be6d91c197767dc7bac0/a1d689b) gives 89.91%. Pooling all questions gives 1,378 of 1,540, or 89.48%. We use the conversation mean throughout so each history carries the same weight.

**We used [Clef Flash](https://developers.cloudflare.com/workers-ai/models/clef-flash/) to grade both systems.** The table compares Memento with a Codex reader against Honcho’s archived answers. Honcho used Claude Haiku 4.5 for its answers. The readers, context budgets and memory systems all differ. We cannot isolate the effect of memory or compare our scores directly with the published 89.9%.

| How Clef saw the answers | Memento + Codex | Honcho | Difference in points | 95% interval |
| --- | ---: | ---: | ---: | ---: |
| Side by side | 80.6% | 92.1% | −11.5 | −13.6 to −9.6 |
| Separately | 85.6% | 91.3% | −5.8 | −8.6 to −3.4 |
| Separately, with Memento quotes | 91.3% | 91.3% | −0.08 | −1.37 to +1.21 |

Without the added quotes, the first run accepted 1,246 Memento answers and 1,417 Honcho answers. In a follow-up check, we removed the other system’s answers from each request. Clef accepted 1,323 Memento answers and 1,403 Honcho answers. It passed 1,250 for both, 73 for Memento alone and 153 for Honcho alone. It rejected the remaining 64 for both. Honcho led on every conversation in both runs without added quotes. We calculated differences before rounding and resampled ten paired conversations with replacement 20,000 times using seed 42. These percentile intervals describe variation across histories. They omit uncertainty from changing the judge or reader.

**The judge made mistakes.** On 565 questions, the Memento answer contained the entire reference text ignoring case. Clef still rejected 77 of those answers side by side and 54 separately. The corresponding figures for Honcho were 32 and 35 rejections among 654 matches. The instructions explicitly allowed these matches. We kept all decisions unchanged. Clef’s separate judgments agreed with Honcho’s archived judgments on 1,427 questions out of 1,540. The original judge accepted most answers, so even accepting every Honcho answer would agree on 1,378.

### What the reader saw

We used all 1,540 questions in categories 1 through 4, including four without a usable evidence ID. We excluded the adversarial category. For every question we checked the ID, wording, category, reference and evidence list against the archive.

The [tested version of Memento](https://github.com/s1liconcow/memento/tree/6b7596872a4542f8df9a82c5f8b7e39c192b6b0d) wrote one episode per dated session to an isolated store for each conversation. Each episode included speakers, text, available image captions and date anchors for yesterday and the previous week. We searched through MCP with Potion Code v2 and retrieved eight session IDs per question. The reader saw those ranked hints and the union of retrieved sessions in time order. That union covered **all 272 sessions and 5,882 turns**. This setup uses full history and makes no claim about token savings.

Of the 1,536 questions with usable citations, 1,434 had at least one cited session among the eight hints and 1,273 had every cited session. Session coverage is easier than [retrieving individual turns](#memory-system-comparison). Neither number measures answer accuracy.

One Codex session produced concise answers in batches. The reader prompts shuffled questions and omitted categories, references, evidence IDs and competitor answers. The reader also operated the evaluation and had access to the public files, so isolation relied on instructions. We saved and hashed all answers before inspecting the scores. This is an internal evaluation on public data. Training overlap is possible.

### Grading and the follow-up experiment

Clef received up to five questions per request, each with its reference and messages matching its listed evidence IDs. The first run hid system names and used a hash of each question ID and conversation to choose A/B order. Both answers could pass or fail. The second run kept questions in the same groups and presented one system at a time. A score of at least 0.5 counted as a pass in both formats.

After reviewing the initial results, we tried adding dated quotes to the frozen Codex answers. Memento searched individual turns twice for each question, first with the question and then with the question and answer together. We combined the two rankings, favored statements from the named speaker and attached one or two excerpts. Selection used only the conversation, question and initial answer. We checked every excerpt against its original speaker, text and date. At least one of the selected turns matched a benchmark citation on 972 of the 1,536 questions with usable citations.

We ran separate grading on all 1,540 augmented answers and reused the identical Honcho requests and verdicts. Clef accepted **113 previously rejected answers** and rejected 30 previously accepted ones. The change averaged **+5.7 points** across conversations, with a paired interval of +3.7 to +7.8 points. The largest increase in accepted answers came on time questions, from 242 to 278 out of 321. Adding quotes changes the supporting evidence and the length of the answer. Either could influence the judge. This follow-up used the same questions that motivated it and needs confirmation on fresh data.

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
