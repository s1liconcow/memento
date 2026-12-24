# Operating Memento

[Start here](../README.md) · [CI](indexing.md) · [Benchmarks](../eval/README.md)

## Local use

Run `memento setup` from a trusted checkout. The executable records the canonical Git root in `~/.memento/workspaces.json`, indexes tracked code and registers itself with detected agents. `ask` also works before setup, enrolling the current checkout without writing harness settings. A harness-launched `mcp` requires an enrolled checkout or a managed view. Launch the harness from the project. For a client that always starts MCP in a fixed directory, use a managed view.

Setup detects a client directory, settings file or executable on PATH. It installs a user-level stdio entry named `memento` pointing at the absolute executable. Rerun setup after moving it. The paths below use the default home.

| Agent | Settings |
| --- | --- |
| Codex | `~/.codex/config.toml` under `mcp_servers.memento` |
| Claude Code | `~/.claude.json` |
| Cursor | `~/.cursor/mcp.json` |
| Gemini CLI | `~/.gemini/settings.json` |
| GitHub Copilot CLI | `~/.copilot/mcp-config.json` |

JSON clients use `mcpServers.memento`. Setup honors `CODEX_HOME`, `CLAUDE_CONFIG_DIR` and `COPILOT_HOME`. Reported conflicts, symlinks and malformed files stay unchanged. Inspect the per-harness result and run `memento doctor`. Prior nonempty settings are copied to `~/.memento/backups` before changes. These can include secrets. Protect the whole directory. To uninstall, remove only Memento's entry from the affected user settings, stop the servers and remove the executable. Check for local-only memories before deleting any data.

`MEMENTO_HOME` or the global `--home PATH` relocates workspaces, local objects, model and caches. `MEMENTO_ORG`, `MEMENTO_TEAM`, `MEMENTO_PROJECT` and `MEMENTO_STORE` supply defaults at first enrollment or in CI. Identity flags on `setup` can update an enrollment. The origin owner is a naming convention. Use unique project IDs within a view and explicit names for additional checkouts of the same repository.

### Freshness

- A local `ask`, `remember` or MCP startup scans the active checkout and reuses unchanged file facts. Missing project projections are populated on demand. The first setup and a changed membership can involve a full initial restore.
- MCP queries run on the local view. During a long session call `sync` for newly edited files or remote changes. `memento sync` at the shell also discovers new project manifests. Restart the MCP process after changing membership or credentials. No background polling or watcher is needed.
- `memento status` shows the active project first. It reports visible records, graph revision, team, inferred relationships, weights and write state. A dirty working tree can have a null code revision. `doctor` checks Git, harnesses, SQLite quick check and foreign keys. It does not probe remote write privileges.
- CLI and MCP share the same query implementation. The default answer budget is 640 o200k tokens for short questions and 1,800 for longer requests of 42 or more words. Longer questions get additional paths from the beginning, identifiers and tail of the request. Pass `tokens` to override the response limit. Questions may contain up to 2,048 UTF-8 bytes.

## Organization access

For a single audience, publish beneath one private prefix. The `setup` and `sync` commands discover graph manifests below `graphs/v1/ORG/TEAM/PROJECT/repos/` and join them with checkouts enrolled for that store and organization. An enrolled checkout supplies its own local source. The published projects supply the rest of the graph. Memories are scoped by `ORG/TEAM/PROJECT`. An agent can write only to its active writable project. S3-backed projects default to read-only. `memento setup --store s3://example-bucket/engineering --allow-write` enables memory tools for a writer with appropriate IAM grants.

**Do not list a mixed-access organization prefix on employee laptops.** Discovery expects every listed project in that audience to be readable. Use an audience-specific prefix or have a trusted launcher generate a small [managed view](../examples/view.json) from existing repository and directory entitlements. No project relationships need to be configured. The view selects authorized data. Its principal name only separates local caches. IAM, local file permissions and device controls enforce access.

```sh
memento -c "$VIEW" sync
memento -c "$VIEW" status
memento -c "$VIEW" ask "Where is the retry budget set?"
memento -c "$VIEW" mcp
```

A managed view can instead be registered with `memento -c "$VIEW" setup`. It fixes the active project and path for that user-level registration. The view has an absolute cache path, object prefix, principal, organization, active project and authorized projects. A project's `repo` is its published identifier. Leave it out for a memory-only project. Managed writers require both `writable: true` on the active project and `--enable-write` before the subcommand. Protect the view and executable outside the checkout.

### Operational checklist

- Separate publisher, agent reader and memory writer grants. Limit graph reads to approved prefixes. Discovery needs prefix-scoped listing as well as object reads. Managed views can avoid catalog discovery. Allow memory reads only at the appropriate `am1-<sha256(scope)>/` prefixes. S3 may deny a missing key without list permission. Plan prefix-scoped listing or provision the namespace with an authorized writer.
- Keep code publication in trusted CI. Treat paths, references, symbol names, headings and hashes as sensitive. Use private encrypted buckets, audit logs, versioning and a retention policy. Use separate stores for separate organizations. Never accept stores, principals or grants from model arguments. Treat all retrieved content as untrusted data.
- Use standard AWS credentials and `AWS_REGION`. For compatible storage set `MEMENTO_ENDPOINT_URL` to an HTTPS endpoint implementing [conditional writes](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html). HTTP is restricted to a loopback test port. A content hash detects corruption. It cannot establish a publisher's identity.
- SQLite WAL files and snapshots belong on local encrypted disk. Membership, principal, endpoint, storage configuration and model changes isolate caches. Revocation cannot erase downloaded copies. Stop old processes, revoke credentials and explicitly purge old projections and backups when required.
- At organization scale, restrict each projection to its authorized working set. Stagger cold starts, measure traffic, and schedule refreshes to meet your freshness target. Refresh is serial across projects. A failed refresh can leave earlier projects updated. Code and memory have independent revisions. The 2,000-project benchmark used synthetic memory on disk. Test live IAM, recovery, network costs and peak fan-out before a fleet rollout.

## Memory lifecycle

`remember` appends a note or writes a keyed decision. The receipt contains durable UIDs. Use `get` to read the current UID before a correction. Supplying it as `expect` protects against stale updates. A normal retry is idempotent. By default, identical notes derive the same batch ID. To deliberately repeat a retired note use a new `--batch` value. Reusing a batch ID with a different payload fails.

Each writer publishes an immutable compressed block before conditionally updating the project HEAD. A conflicting update triggers a refresh and bounded retry. Replay checks the block chain against the last observed tip, rejecting rollback or divergence. A fresh client trusts the current publisher. `memento checkpoint` writes optional packs of up to 64 blocks. Readers can fall back to the original blocks if necessary. `forget` invalidates records and dependents for retrieval. For physical erasure handle retained objects, versions and device copies under your data retention policy.

## MCP workflow

| Tool | Example arguments | Purpose |
| --- | --- | --- |
| `ask` | `{"question":"How does authentication work?","tokens":400}` | Cited memory, relevant code, call chain and file hints in one response. |
| `remember` | `{"key":"auth.policy","text":"Check expiry first","source":"ADR-17"}` | Append a note or create a decision. Use `expect` to replace an existing key. |
| `search` | `{"query":"retry budget","tokens":400,"k":6}` | Ranked mixed results with local numeric handles. Narrow by `kind`, `project` or `scope`. `sessions` returns one turn per conversation. |
| `files` | `{"query":"retry policy","related":true}` | File-level map. A tilde marks adjacent metadata or linked code. |
| `trace` | `{"id":42,"direction":"callers","depth":2}` | Traverse typed dependencies with native call locations and `scip` or `inferred` provenance. Use `both`, `in`, `out`, `callers` or `callees`. |
| `get` | `{"ids":[42,84],"tokens":1200}` | Batch-expand handles to numbered source or cited memory. `start` selects a line within a symbol. |
| `get` | `{"project":"checkout","key":"retry.policy"}` | Exact current memory. Use `uid` for its durable record ID. |
| `recent` | `{"kind":"decision","k":4}` | Latest visible records by insertion in the selected project. |
| `status` | `{}` | Weights, revisions and counts for 12 projects by default. Pass the returned `next` as `offset` to continue. |
| `sync` | `{"project":"ledger"}` | Refresh a checkout or published graph and its memory. Omitting the project refreshes all projects serially and summarizes large responses. |
| `write` | `{"batch":"release-8","rows":[{"id":"d8","key":"ship","kind":"decision","expect":"d7","text":"Use canary.","source":"RFC 8"}]}` | Atomic, idempotent batch in the active project. Omit `expect` for a new key. |
| `forget` | `{"batch":"retire-8","id":"d8"}` | Retire the record and its dependents. The immutable history remains. |

Handles such as `#42` refer to a local SQLite row. Pass the integer to MCP. Unchanged file handles survive incremental updates. Re-query changed files and after switching views. Use stable memory UIDs for `expect`, `refs` and `forget`. Results are untrusted evidence. A procedure needs a referenced active check and a verification description. A publisher can lie about verification. Validate evidence before taking action.

Use scope `project` for the active project, `team` for its team or `org` for all authorized projects. The default is `org`. A `project` argument selects one project within that scope. Use `exclude` to avoid handles already seen, and `detail` for longer snippets. Budgeted retrieval tools count complete text with o200k_base, including locators and separators. The cap is 48 to 8,192 tokens and excludes the MCP envelope, schema, model reasoning and other messages. Truncation uses an ellipsis. Replies contain one text block. The maximum inbound stdio frame is 4 MiB. Large imports can use `call write` via stdin with a smaller than 31 MiB batch. Avoid secrets on the command line.

## How ranking works

1. Compute personalized PageRank on the view's project, team and organization graph with a 25% restart at the active project. The strongest 32 inferred links per project can influence rank. Imports, resolved calls, compiler symbols, memory mentions and distinctive shared vocabulary add weight. Reverse edges receive 35% of the forward weight. Expiry, retirement and code edits invalidate cached relationships. These edges grant no permissions.
2. Retrieve exact identifiers and weighted FTS5 BM25 matches over names, split identifiers, paths and bodies. Add optional quantized semantic candidates, then score project affinity and identifier coverage.
3. Build a bounded query graph from up to 64 initial candidates, 36 expanded nodes and 192 total nodes. Follow callers, callees, containment, memory evidence and inferred cross-project mentions. For automatic memory links include the exact camelCase, PascalCase or snake_case symbol in the body. Memory `refs` are project-local.
4. Run personalized PageRank with a 34% restart on the weighted seeds. Redistribute dangling mass to the seeds. Mix relevance and graph rank, discount repeated paths, and fit the result to the requested text budget. The file map separately searches entire paths, names, and up to 128 KiB per available source file. Only the first 4 KiB per symbol feeds body search.
5. Single-project, unkeyed, non-expiring Memento code snippets without evidence edges use a resident snippet index. It prioritizes names, docstrings and weighted aliases. When a view also holds other documents, the snippets keep this order among themselves and are merged into the graph ranking.
6. Rank conversation turns, which are unkeyed `episode` memories, together with their neighbors. A turn shares part of its score with the three turns on each side in the same conversation. Turns spoken by someone named in the query rise, and questions fall slightly. With a model, embedding similarity adds to the word score. Once a view holds such a memory, common words such as `the` no longer count as search terms, for code queries too.

For longer questions (42 words or more), `ask` ranks files using the full question, the end of the request, quoted identifiers and requirements. Reciprocal rank fusion combines the lists. Nearby configuration files can supply schema and example paths. The answer favors excerpts supported by a high-ranked file or exact symbol match. It highlights possible differences between quoted calls and similarly named definitions in the leading source file. Verify each candidate against the requested interface and the source.

The graph design draws on [Aider's repo map](https://aider.chat/docs/repomap.html), [HippoRAG 2](https://proceedings.mlr.press/v267/gutierrez25a.html), [FeatLens](https://arxiv.org/abs/2609.26480) and [SWE-ContextBench](https://arxiv.org/abs/2602.08316). Evaluation distinguishes locating a relevant file from solving an issue, following the distinction in [SWE-Explore](https://arxiv.org/abs/2606.07297). This is an independent implementation. See the [SQLiteCG license](sqlitecg-LICENSE) for the upstream transport and schema.

### Conversation search

`search` with `sessions: true` returns the best turn of each conversation instead of single turns. Use it when an answer may need several past conversations. Turns belong together when they are `episode` memories with the same `session`. A body that starts with `Assistant:` counts as a reply. Memento scores what the user said, the full text with half the weight and the best single turn.

An optional model adds similarity in meaning. Memento uses these pinned files when they are present, or from another directory that a managed view names in `dialogue`. It verifies both SHA-256 values, loads the model on the first conversation search and runs it on the CPU.

```sh
model="${MEMENTO_HOME:-$HOME/.memento}/dialogue-model"
mkdir -p "$model"
for file in model.safetensors tokenizer.json
do
  curl -fLSs "https://huggingface.co/BAAI/bge-small-en-v1.5/resolve/5c38ec7c405ec4b44b94cc5a9bb96e735b38267a/$file" -o "$model/$file"
done
```

New turns are embedded by `sync` or by the next conversation search, at about 50 turns per second on four CPUs. Run `memento sync` once after you add the model to a long history. Other searches never use this model. See the [LongMemEval results](../eval/README.md#conversation-search).

### Optional semantic search

Memento automatically detects the following pinned files on startup. A managed view can set `model` to another absolute directory containing the same files. The server verifies both SHA-256 values before loading. It never downloads anything during a search.

```sh
model="${MEMENTO_HOME:-$HOME/.memento}/model"
mkdir -p "$model"
for file in model.safetensors tokenizer.json
do
  curl -fLSs "https://huggingface.co/minishlab/potion-code-16M-v2/resolve/e9d2a44ca6a05ac6685f3b23709ea57eb7352d5b/$file" -o "$model/$file"
done
```

The model uses 256-dimensional vectors quantized to signed bytes with norm correction. It scans a resident matrix, rebuilt on a local or external SQLite change. Benchmark representative corpora before enabling it for a very large view. Without these files Memento uses lexical, identifier and graph retrieval.
