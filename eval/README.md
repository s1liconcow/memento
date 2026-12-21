# Benchmark methods

We evaluate code repairs, retrieval costs and indexing separately. The repair pilot tests changes made by a model. The retrieval replay counts the text that tools return. Neither measures total model usage across an entire coding session.

## Patch quality

On ten new qutebrowser issues from the [SWE-bench Pro public dataset](https://huggingface.co/datasets/ScaleAI/SWE-bench_Pro), **GPT-6 Luna solved the same eight issues with and without Memento**. Both runs missed local file completion and one locale workaround. The ten examples come from a single Python project and include two closely related locale issues. This is a small local evaluation with substantial uncertainty. A tie cannot establish non-inferiority across tasks or models.

| Experiment | Luna alone | Luna with Memento | Lost baseline fixes | Added fixes |
| --- | ---: | ---: | ---: | ---: |
| New issues, three batches | 8/10 | 8/10 | 0 | 0 |
| Development, one issue per session | 8/10 | 7/10 | 1 | 0 |
| Development, batched repeat | 6/10 | 8/10 | 0 | 2 |
| Development, first candidate | 9/10 | 8/10 | 1 | 0 |
| Targeted retest, one issue repeated three times | 0/3 | 2/3 | 0 | 2 |

[Review the issue results](https://memento-agent-memory.dchalloner.chatgpt.site/repairs.html) for the outcome of every pair. The last four rows reuse tasks. Adding these rows would overstate the sample size.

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

[Side-by-side measurements](indexer.json) · [Runner](indexer.py) · [Call target results](targets.json) · [Scoring](targets.py) · [Compiler labels](call-targets.cjs)

The timed workload is the [SQLiteCG repository](https://github.com/s1liconcow/sqlitecg/tree/d7e7b779f4d0df9329c1d3ac814e193d597d1847) with 683 tracked paths. Each arm starts with a fresh Git checkout of tree `a42ab3fce37e415d3ffa591b92cb83ecd2592252`. Timings include process startup and local persistence. They exclude building the tools, S3, setup and optional compiler passes. Each number is the median of three runs on the same Linux x86-64 host with nine visible CPUs. Run order alternates. The filesystem cache was left warm.

| Local CLI workload | SQLiteCG 0.1.22 | Memento 0.3.0 | Speedup |
| --- | ---: | ---: | ---: |
| Cold index | 6,743.44 ms | 2,426.46 ms | 2.8× |
| No changes | 864.27 ms | 43.49 ms | 19.9× |
| Append one function to `src/utils.ts` | 832.96 ms | 85.71 ms | 9.7× |

The baseline uses `sqlitecg index` then `sqlitecg sync`. Rust uses `index` each time. Both must find the new function. The Rust job parsed 571 files cold, zero unchanged and one after the edit, replacing 33 node rows. Each run checked the incremental symbols, source, edges, resolved locations and foreign keys against a fresh rebuild. SQLiteCG processed 572 files. Its framework-specific edges and richer metadata differ from the Rust schema, so raw node and edge counts are not quality scores. Three samples on a single tree give directional evidence only.

### Call target accuracy

TypeScript 5.9.3 enumerated 24,691 calls and constructor expressions in the configured source tree. The scorer retained 4,617 source lines containing a single call whose resolved signature led to an in-project method, function or constructor declaration with a body. It compares unique predicted destination paths and starting lines to the checker's label. Precision counts correct targets divided by proposals on eligible lines. Recall divides correct targets by eligible lines. An abstention lowers recall. Extra proposals hurt precision.

| Indexer | Correct targets | Proposals | Precision | Recall |
| --- | ---: | ---: | ---: | ---: |
| SQLiteCG | 4,103 | 4,287 | 95.71% | 88.87% |
| Rust | 3,957 | 4,227 | 93.61% | 85.71% |
| SQLiteCG + SCIP | 4,160 | 4,173 | 99.69% | 90.10% |
| Rust + SCIP | 4,337 | 4,338 | 99.98% | 93.94% |

Both augmented arms read the same 227-document `scip-typescript` index. The checker generates labels independently from graph outputs, though both the labels and SCIP producer rely on TypeScript semantics. These are static navigation targets. Calls through runtime dispatch, several calls per line, libraries, ambiguous signatures and other languages need separate tests. Syntax-only Rust trails SQLiteCG here. File-local binding and module-level call extraction were refined on this repository, making it a development benchmark. Use your own representative projects before replacing an existing job. The results do not establish state-of-the-art performance.

### Reproduce indexing and target evaluation

Use Node 24 with npm, Git, Python and the release Rust binary. Keep build products outside the benchmark source. The two checkouts must have identical tracked source. The reference implementation and TypeScript dependencies are needed for this comparison only.

```sh
cargo build --release --locked
D="$(mktemp -d)"
git clone https://github.com/s1liconcow/sqlitecg "$D/input"
git -C "$D/input" checkout --detach d7e7b779f4d0df9329c1d3ac814e193d597d1847
git -C "$D/input" checkout-index --all --prefix="$D/tool/"
(cd "$D/tool" && npm ci --ignore-scripts && npm run build)
npm install --prefix "$D/compiler" --ignore-scripts @sourcegraph/scip-typescript@0.6.2
SCIP="$D/compiler/node_modules/.bin/scip-typescript"
BASE="$D/tool/dist/bin/sqlitecg.js"
"$SCIP" index --cwd "$D/tool" --output "$D/index.scip" --no-progress-bar
python3 eval/indexer.py "$D/input" --sqlitecg "$BASE" --output "$D/timings.json"
python3 eval/targets.py "$D/input" --typescript-root "$D/tool" --scip "$D/index.scip" \
  --sqlitecg "$BASE" --output "$D/calls.json"
TEST_SCIP_TYPESCRIPT="$SCIP" python3 eval/integration.py Graph.test_typescript_alias
```

Omit `--sqlitecg` for Rust-only runs. The optional integration test builds a two-target alias fixture with the real TypeScript indexer, publishes it without source and traverses from caller to callee and back through a separate reader.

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

## Scale and correctness

[Raw results](scale.json) · [Generator](scale.py) · [Regression tests](integration.py)

On a Linux x86-64 host with nine visible CPUs, 2,000 separate synthetic project logs across 100 teams and 100,000 total decisions restored from local disk in 5.95 seconds. The SQLite cache used 69,066,752 bytes. Warm single-process p95 was 0.231 ms for key reads, 0.297 ms for distinctive search terms and 31.478 ms for terms matching 10% of the collection. The eight-process burst ran 400 distinctive lookups after warmup. Treat this as a short concurrency smoke test. It does not estimate steady-state capacity, remote S3 throughput, semantic search latency at that scale or 2,000 simultaneous users.

The [product suite](product.py) checks fresh Git checkouts, five harness registrations in isolated homes, cross-team discovery using code and memory, CLI/MCP answer parity, retirement and read-only access to discovered S3 projects. The integration suite exercises memory round trips, typed graph traversal, scoped access, invalidation, idempotence, TTLs, independent writers, pack fallback, corrupt history and delta handling, publication and restart. Optional tests use the official MCP SDK, Moto on a loopback port and the upstream SQLiteCG fixture. The real snapshot restored 11,461 nodes and 34,963 distinct typed edges from a compressed base and three deltas. It transferred 10,709,690 bytes on cold load and 1,131 bytes on an unchanged refresh. Real AWS credentials are unnecessary.

```sh
cargo fmt --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
cargo build --release --locked
python3 -m pip install mcp==1.30.0 'moto[server]==5.2.7'
mkdir -p "$D/sqlitecg"
curl -fLSs https://codeload.github.com/s1liconcow/sqlitecg/tar.gz/d7e7b779f4d0df9329c1d3ac814e193d597d1847 -o "$D/sqlitecg.tar.gz"
tar -xzf "$D/sqlitecg.tar.gz" -C "$D/sqlitecg" --strip-components=1
TEST_SQLITECG="$D/sqlitecg" TEST_SDK=1 TEST_MOTO=1 python3 eval/integration.py
TEST_MOTO=1 python3 eval/product.py
python3 eval/scale.py --output "$D/scale.json"
```

Use `python3 eval/product.py` and `python3 eval/integration.py` with Python 3.12+ for a local subset after building. The optional integrations skip automatically unless their test variables are set.

## Memory system comparison

[Interactive results](https://memento-agent-memory.dchalloner.chatgpt.site/#compare) · [Scoring and limitations](https://memento-agent-memory.dchalloner.chatgpt.site/retrieval.html) · [Runner](compare.py)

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
