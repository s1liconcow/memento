# Memento Graph evaluation

Retrieval benchmarks use the Rust release binary through stdio. Indexing benchmarks use the production CLI. The [live benchmark](#live-codex-gate) remains open. **The 50% goal for total Codex tokens is unverified.**

## Recorded Codex retrieval

The held-out set consists of 30 SWE-bench Pro tasks across three repositories. Both systems surfaced at least one edited path for all 30. MCP reduced aggregate tool-output tokens by **75.3%**. The median per-task reduction was 64.2% and 22 of the 30 tasks cleared 50%. The first 30 development cases informed the file map and inclusion of neighboring files. They are reported separately.

| Set | Tasks | Recorded tokens | MCP tokens | Reduction | Recorded paths found | MCP paths found |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Development | 30 | 363,466 | 71,130 | 80.4% | 97/109 | 95/109 |
| Held-out Flipt | 10 | 109,116 | 22,967 | 79.0% | 37/38 | 36/38 |
| Held-out Navidrome | 10 | 62,387 | 23,883 | 61.7% | 46/50 | 47/50 |
| Held-out qutebrowser | 10 | 123,208 | 26,084 | 78.8% | 14/20 | 19/20 |
| **Held-out total** | **30** | **294,711** | **72,934** | **75.3%** | **97/108** | **102/108** |

[Development details](development.json) · [Held-out details](holdout.json) · [Source](traces.py)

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
```

Use a separate work directory and `--offset 0` to reproduce development. `--reuse` skips indexing previously prepared and indexed data. Only the per-case references, counts and path labels are checked in.

## Live Codex gate

[The live driver](live.py) alternates the order of stock and MCP-assisted runs using the same prompts, model, reasoning effort, base checkouts and read-only sandbox. It runs localization tasks, asking for up to ten paths. It enables a required MCP server only for the treatment. It checks for unexpected MCP calls, requires a single completed turn with usage per arm and records input, cached input, output, adoption, wall time, precision and recall. The gate requires at least 50% fewer summed input plus output tokens including cached input, actual MCP use, positive recall and no decrease in mean recall or precision. This is one localization workload. Before rollout, repeat on your team's own tasks including tested code changes.

The local launch of Codex 0.179.0 failed before the first turn because bubblewrap could not create a NETLINK_ROUTE socket. A read-only CLI supporting Landlock started but returned model access errors. No successful live result is included. The driver fails on missing usage. It cannot substitute offline output counts.

On a host with working Codex authentication, a supported model, a clean profile and permission to run the sandbox, the following bills up to 60 model sessions for one repeat. Use only public or otherwise approved inputs.

```sh
python3 eval/live.py "$D/holdout" --model "$CODEX_MODEL" --execute --output "$D/paired.json"
```

## Native indexing

[Side-by-side measurements](indexer.json) · [Runner](indexer.py) · [Call target results](targets.json) · [Scoring](targets.py) · [Compiler labels](call-targets.cjs)

The timed workload is the [SQLiteCG repository](https://github.com/s1liconcow/sqlitecg/tree/d7e7b779f4d0df9329c1d3ac814e193d597d1847) with 683 tracked paths. Each arm starts with a fresh Git checkout of tree `a42ab3fce37e415d3ffa591b92cb83ecd2592252`. Timings include process startup and local persistence. They exclude building the tools, S3, setup and optional compiler passes. Each number is the median of three runs on the same Linux x86-64 host with nine visible CPUs. Run order alternates. The filesystem cache was left warm.

| Local CLI workload | SQLiteCG 0.1.22 | Rust 0.2.0 | Speedup |
| --- | ---: | ---: | ---: |
| Cold index | 6,340 ms | 2,533 ms | 2.5x |
| No changes | 916 ms | 42 ms | 21.6x |
| Append one function to `src/utils.ts` | 1,247 ms | 88 ms | 14.2x |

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

The snippet evaluation was run on [0.1.0](https://github.com/s1liconcow/memento/tree/92b35dccdbcb766d941498ca19ff492175aa90f2). The isolated snippet ranker is unchanged in 0.2.0. The [CoSQA evaluator](cosqa.py) ingests the same 6,267 code snippets used in the Python Memento benchmark. It uses the actual write and search tools and scores the first 10 returned UIDs. A 500-question development split informed snippet ranking and identifier weighting. The [test split](cosqa-test.json) is separate from [development](cosqa-development.json).

| Test profile | Recall@1 | Recall@10 | MRR@10 | Warm p50 | Warm p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust lexical | 29.6% | 64.0% | 0.4053 | 0.545 ms | 0.750 ms |
| Rust + Potion Code v2 | 37.0% | 75.2% | 0.4848 | 0.896 ms | 1.194 ms |
| [Prior Python report](../references/code-retrieval.md) | 37.2% | 74.4% | 0.482 | Different timing setup | Different timing setup |

The difference of four top-ten hits from the earlier report is small. This data does not establish statistical superiority. The snippet collection lacks graph links and exercises the isolated snippet retrieval profile. The public pretrained model may have seen some of this code.

With the [pinned model files](../references/graph.md#optional-semantic-search) in `$model`, run the following. Omitting `--model` runs only the lexical baseline.

```sh
python3 eval/cosqa.py "$D/cosqa" --split test --model "$model" --output "$D/code.json"
```

## Scale and correctness

[Raw results](scale.json) · [Generator](scale.py) · [Regression tests](integration.py)

On a Linux x86-64 host with nine visible CPUs, 2,000 separate synthetic project logs across 100 teams and 100,000 total decisions restored from local disk in 6.04 seconds. The SQLite cache used 48,586,752 bytes. Warm single-process p95 was 0.206 ms for key reads, 0.290 ms for distinctive search terms and 12.87 ms for terms matching 10% of the collection. The eight-process burst ran 400 distinctive lookups after warmup. Treat this as a short concurrency smoke test. It does not estimate steady-state capacity, remote S3 throughput, semantic search latency at that scale or 2,000 simultaneous users.

The integration suite exercises Memento interoperability in both directions, typed graph traversal, scoped access, invalidation, idempotence, TTLs, independent writers, pack fallback, corrupt history and delta handling, publication and restart. Optional tests use the official MCP SDK, Moto on a loopback port and the upstream SQLiteCG fixture. The real snapshot restored 11,461 nodes and 34,963 distinct typed edges from a compressed base and three deltas. It transferred 10,709,690 bytes on cold load and 1,131 bytes on an unchanged refresh. Real AWS credentials are unnecessary.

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
python3 eval/scale.py --output "$D/scale.json"
```

Use `python3 eval/integration.py` alone for a dependency-free local subset after building. Run the Python client's existing tests separately with `python3 -m unittest discover -s tests`.
