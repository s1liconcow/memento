# Memento

**Shared memory for teams that build with AI agents.** Memento gives your team's coding agents one place to look up your code and the decisions behind it. An agent can ask one question and get back the relevant code, even from another team's project, along with the note that explains it. The answers are short, so agents spend fewer tokens searching.

Memento is a single Rust program. It handles setup, indexing, shared memory and the MCP server that connects it to your AI tools.

[Website](https://memento-agent-memory.dchalloner.chatgpt.site) · [Benchmarks](https://memento-agent-memory.dchalloner.chatgpt.site/methods.html) · [CI and indexing](https://memento-agent-memory.dchalloner.chatgpt.site/indexing.html) · [MCP and organization setup](https://memento-agent-memory.dchalloner.chatgpt.site/architecture.html) · [Landing page source](site/)

## Start in a trusted Git checkout

Use current stable Rust, a C/C++ build toolchain and Git. Install once, then run `memento setup` in each checkout you want to enroll.

```sh
cargo install --locked --git https://github.com/s1liconcow/memento
memento setup
memento ask "How does authentication work?"
```

Setup indexes tracked files, creates a private local store and registers `memento mcp` with detected installations of **Codex, Claude Code, Cursor, Gemini CLI and GitHub Copilot CLI**. It preserves unrelated settings, backs up changed configuration and reports any configuration it could not safely merge. Restart your agent from the enrolled project. Run `memento doctor` to check registration and SQLite health.

No model key, dependency map or remote service is required. SQLite and the language parsers are bundled. A single query can combine source, file paths, call sites and memory. It returns excerpts with locations so your agent can verify the answer. It makes no hosted LLM call.

### Example

In the [two-project test](eval/product.py), the checkout service imports a function from identity. The identity team recorded a policy with `memento remember`. From checkout, `memento ask "How does authentication work?"` returns the following evidence, shortened for display.

```text
Checkout must reject expired sessions before checking account access. [#3 identity auth.policy ADR-17]
#1 checkout function authenticate gateway.ts:2-4 | … verifySession(request.cookies.session)
#1 >calls [inferred checkout:gateway.ts:3:10] #2 identity function verifySession session.ts:1-3 | … checkAudience(token) && !isExpired(token)
```

The MCP tool is `ask` with `{"question":"How does authentication work?"}`. Its text matches the CLI for the same view and budget. Ask the agent to follow a handle with `get` or `trace` when it needs the exact source. Inferred calls are hypotheses. Compiler-backed calls carry a `scip` label.

## Everyday use

| Command | What it does |
| --- | --- |
| `memento setup` | Enroll this project and configure detected agents. |
| `memento ask "Who calls verifySession?" --tokens 320` | Return compact evidence with an optional hard limit on reply text. |
| `memento remember "Reject expired sessions before checking access" --key auth.policy --source ADR-17` | Write a decision. Omit the key for an ordinary note. |
| `memento call get '{"key":"auth.policy"}'` | Read the current record and its persistent UID. |
| `memento remember "New decision" --key auth.policy --expect UID` | Replace the current decision only if it still has the given UID. |
| `memento forget UID` | Retire a memory and its dependent records from retrieval. Object history persists. |
| `memento status` | Inspect visible projects, teams, index revisions, PageRank weights and reasons for inferred links. |
| `memento doctor` | Check Git, harness configuration and local database integrity. |
| `memento index` | Incrementally reindex the current working tree. |
| `memento sync` | Rediscover published projects and refresh the enrolled view. |
| `memento mcp` | Serve the same tools via stdio. Setup registers this automatically. |
| `memento ci --store s3://example-bucket/engineering` | Index a pinned checkout and publish an incremental snapshot. |

For local use, enroll two repositories with the same Git owner. Memento discovers imports, distinctive calls, compiler references, project names in memories and uncommon shared terms. It recomputes relationships as evidence changes. `status` shows which evidence linked projects. Team and organization influence relevance through personalized PageRank.

## Share across teams

Use a private S3 prefix containing only projects readable by its intended audience, with separate publishing and engineer credentials. Standard AWS environment credentials work. Make the prefix available as `MEMENTO_STORE` or pass `--store`.

```sh
# In a trusted CI job in the identity checkout
memento ci --store s3://example-bucket/engineering --team foundation

# On a developer machine in another checkout under the same organization
memento setup --store s3://example-bucket/engineering --team orders
memento ask "Where is the session verified?"
```

The Git origin supplies the organization and project. Without a remote they default to `local` and the directory name. Use `--org`, `--team` and `--project` to override identity when needed. A published team is discovered by project name. Otherwise the team defaults to the organization. CI omits full source bodies by default. Treat metadata as sensitive. Shared memory is read-only by default, with `setup --allow-write` for authorized writers. Per-project writes never update a shared SQLite file.

For 2,000+ engineers, scope the readable catalog by audience or provision [managed views](https://memento-agent-memory.dchalloner.chatgpt.site/architecture.html#organization-access) from existing entitlements. IAM enforces access. Code and memories can influence rank only within that view. Plan a pilot to measure S3 traffic, cache size, access changes and concurrent refreshes on your own corpus.

## What we measured

- **Fewer tokens to find code.** One question per task returned 89.5% less text than Codex read in its recorded early searches. We haven't measured the saving on a whole session.
- **Ahead of two open-source leaderboard winners.** Memento found the right code or message more often than InsightMem and Resurface in [our own search tests](https://memento-agent-memory.dchalloner.chatgpt.site/retrieval.html).
- **Issues solved.** An AI model solved 47 of 60 coding issues with Memento and 45 without. That gap could be chance.

The details follow.

**GPT-6 Luna solved 47 of 60 SWE-bench Pro issues with Memento and 45 alone.** We ran 120 separate hosted Codex sessions, one attempt per condition on 30 Ansible and 30 qutebrowser issues. Memento supplied one optional `ask` answer. The assisted runs gained five fixes and lost three. Both conditions fixed 42 issues and missed ten.

The net change was **+3.3 percentage points**. The 95% paired bootstrap interval spans **−5.0 to +13.3 points**. The strict regression check failed, and this local pilot cannot establish an improvement or rule out a drop. The [issue report](https://memento-agent-memory.dchalloner.chatgpt.site/repairs.html) lists every pair, explains the three losses and keeps the earlier ten-issue pilots separate.

We also replayed **early retrieval** on 30 SWE-bench Pro tasks using published Codex command outputs and matching base revisions.

| Retrieval policy | Calls | Output tokens | Reduction | Edited paths surfaced |
| --- | ---: | ---: | ---: | ---: |
| Recorded Codex exploration | 120 | 294,711 | baseline | 97/108 |
| Memento file map and symbol search | 120 | 72,934 | **75.3%** | **102/108** |
| Memento single `ask` | 30 | 31,036 | **89.5%** | 99/108 |

All three surfaced at least one edited path on every task. The single answer kept all 94 path hits from the previous ranker and added five. These figures cover tool output only. Total model token savings remain unmeasured. See the [retrieval report](https://memento-agent-memory.dchalloner.chatgpt.site/exploration.html) and the separate [live localization experiment](https://memento-agent-memory.dchalloner.chatgpt.site/methods.html#live-codex-gate).

On the [SpannerCG](https://github.com/cloudspannerecosystem/spannercg) TypeScript repository, Memento refreshed one edit in **88.60 ms** versus **811.45 ms** for SpannerCG's local writer, a **9.2× speedup** across five paired runs. SpannerCG led on call target recall without compiler data (89.07% versus 85.41%). With the same SCIP index, Memento led (93.79% versus 89.94%). A separate local test restored 100,000 synthetic memories from 2,000 projects in 5.95 s. See [results and reproduction instructions](https://memento-agent-memory.dchalloner.chatgpt.site/methods.html#native-indexing).

## Development

```sh
cargo build --release --locked
cargo test --release --locked
python3 eval/product.py
python3 eval/integration.py
# For the paired-repair checks, install DuckDB as described in the methods.
python3 eval/test_repair.py
python3 eval/test_pilot60.py
python3 eval/pilot60.py audit
```

Build the static HTML guides and benchmark reports with Python 3.12 and Pandoc via `python3 scripts/build_site.py`. Use `--check` to verify generated pages and links. The application builds and runs entirely in Rust. The [indexing guide](https://memento-agent-memory.dchalloner.chatgpt.site/indexing.html#design) describes the file ownership and incremental derivation ideas adapted from [Glean](https://github.com/facebookincubator/Glean). See [SQLiteCG's license](references/sqlitecg-LICENSE) for the upstream format and transport.
