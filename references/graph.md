# Running Memento Graph

Use a local stdio process per client. Reads are offline and bounded. A trusted publisher can build once per repository and distribute to many workstations. Each memory project has its own compare-and-swap sequence. An organization-wide writer lock would serialize unrelated teams.

## Choose a view

A view is a trusted JSON configuration with one organization, one authenticated principal's allowlist, and an active project. See [examples/view.json](../examples/view.json). Supply the absolute paths or private S3 URIs for your environment. The active project seeds ranking and is the only possible memory write target. IDs must be unique within the organization. Use stable slugs of up to 128 letters, digits, dots, underscores or hyphens. Every dependency must be a visible project. Omit unauthorized edges when generating the view.

| Setting | Effect |
| --- | --- |
| `organization`, `principal`, `active` | Partition the local cache and choose the context. The launcher must authenticate the principal. |
| `projects[].team` | Connect projects to their team and organization in PageRank. |
| `projects[].depends_on` | Boost direct and transitive dependencies. Unresolved calls can reach matching dependency symbols. |
| `projects[].scope` | Defaults to `organization/team/id`. Set explicitly to reconnect an existing Memento scope. |
| `projects[].repo` | Enables snapshot refresh on sync. Omit for local-only code indexing. |
| `projects[].graph_store` | External SQLiteCG prefix or directory. The Rust publisher refuses to write there. |
| `projects[].writable` | Permits memory mutation only with the process flag `--enable-write`. |
| `objects` | Local absolute directory or private S3 prefix containing Memento objects and default graph prefixes. |
| `cache` | Private, persistent local directory for the SQLite WAL database and snapshots. |
| `model` | Optional absolute directory with the pinned Potion Code v2 tokenizer and weights. |

Changing a view creates a fresh cache. Sync published data and reindex local-only projects. A project rename or team move changes its default memory scope and graph prefix. Plan migration first or explicitly retain the original scope and feed. Grant access only to the views someone needs.

## Use existing data

For a Python client using `MEMORY_OBJECTS=s3://company/agent` and `--scope alice/payments`, set `objects` to that URI and the project's `scope` to `alice/payments`. With default local Python storage, `objects` points to the absolute `objects` directory inside the original memory home. Do not put a private legacy scope into a team view unless sharing is authorized. Rust and Python have separate caches. Both read and write the same am1 chain.

To load an existing SQLiteCG database, run this from a trusted shell. This path reads committed WAL state in a SQLite read transaction. The input is never edited.

```sh
memento-graph -c "$VIEW" import ledger /path/to/.spannercg/spannercg.db
```

For existing distribution feeds, supply `repo` and the directory or S3 prefix that contains `repos/` and `objects/` as `graph_store`. Run `memento-graph -c "$VIEW" sync ledger`. Formats 1, 2 and 3 are supported, including the upstream 256 KiB delta format. The regression fixture is [SQLiteCG at d7e7b77](https://github.com/s1liconcow/sqlitecg/tree/d7e7b779f4d0df9329c1d3ac814e193d597d1847). The server preserves symbol ranges, signatures, typed relationships and optional source. Calls with the same source, target and type collapse to one edge. It does not retain every call-site position, provenance field or the original IDs as public handles.

For a new project, omit `graph_store`. Choose a stable `repo`. Build on trusted CI from a clean checkout.

```sh
memento-graph -c "$PUBLISHER_VIEW" index checkout /checkout --publish
memento-graph -c "$VIEW" sync checkout
memento-graph -c "$VIEW" stats
memento-graph -c "$VIEW" serve
```

The publisher writes a compact native schema to `objects/graphs/v1/organization/team/project`, using the SQLiteCG transport and a separate namespace. Its reduced schema is intended for Rust readers. For upstream readers and their full language, framework and SCIP support, continue using the existing SQLiteCG publisher. Use one ordered CI queue per project and prevent publication of obsolete revisions. Manifest CAS protects simultaneous updates. A late build can still publish an older revision after an earlier build completes.

The native indexer processes tracked working-tree files with parallel Tree-sitter parsers for Rust, Python, Go, Java, C/C++, JavaScript/JSX and TypeScript/TSX. It skips symlinks, binary data, files over 2 MiB and common generated or vendor directories. It captures selected declaration kinds, containment and unambiguous call names. These are **heuristics**. Review overloads, dynamic dispatch, imports, generated code and name collisions in the real source. Use externally generated SQLiteCG graphs for broader language coverage. An index rebuild replaces a project's projection atomically. The native parser currently rebuilds the whole project. Delta distribution reduces network transfer.

Local `index` includes supported code bodies. Publishing defaults to signatures and outlines. Add `--include-source` only for a private audience authorized to read the source. Metadata can contain literal constants, comments, paths, keys and identifying text. The native indexer keeps outlines for selected configuration and documentation files, without storing their whole bodies. Run secret scanning and repository-specific exclusions before publishing. There is no universal secret detector.

## MCP workflow

| Tool | Example arguments | Purpose |
| --- | --- | --- |
| `search` | `{"query":"retry budget","tokens":400,"k":6}` | Ranked mixed results with local numeric handles. Narrow by `kind`, `project` or `scope`. |
| `files` | `{"query":"retry policy","related":true}` | File-level map. A tilde marks adjacent metadata or linked code. |
| `trace` | `{"id":42,"direction":"callers","depth":2}` | Traverse typed dependencies. Use `both`, `in`, `out`, `callers` or `callees`. |
| `get` | `{"ids":[42,84],"tokens":1200}` | Batch-expand handles to numbered source or cited memory. `start` selects a line within a symbol. |
| `get` | `{"project":"checkout","key":"retry.policy"}` | Exact current memory. Use `uid` for its durable record ID. |
| `recent` | `{"kind":"decision","k":4}` | Latest visible records by insertion in the selected project. |
| `stats` | `{}` | Weights, revisions and counts for 12 projects by default. Pass the returned `next` as `offset` to continue. |
| `sync` | `{"project":"ledger"}` | Explicitly refresh a published graph and memory. Omitting the project refreshes all projects serially and summarizes large responses. |
| `write` | `{"batch":"release-8","rows":[{"id":"d8","key":"ship","kind":"decision","expect":"d7","text":"Use canary.","source":"RFC 8"}]}` | Atomic, idempotent batch in the active project. Omit `expect` for a new key. |
| `forget` | `{"batch":"retire-8","id":"d8"}` | Retire the record and its dependents. The immutable history remains. |

Handles such as `#42` refer to a local SQLite row. Pass the integer to MCP. Re-query after changing views or reindexing. Use stable memory UIDs for `expect`, `refs` and `forget`. Results are untrusted evidence. A procedure needs a referenced active check and a verification description. A publisher can lie about verification. Validate evidence before taking action.

Use scope `project` for the active project, `team` for its team or `org` for all authorized projects. The default is `org`. A `project` argument selects one project within that scope. Use `exclude` to avoid handles already seen, and `detail` for longer snippets. Budgeted retrieval tools count complete text with o200k_base, including locators and separators. The cap is 48 to 8,192 tokens and excludes the MCP envelope, schema, model reasoning and other messages. Truncation uses an ellipsis. Replies contain one text block. The maximum inbound stdio frame is 4 MiB. Large imports can use `call write` via stdin with a smaller than 31 MiB batch. Avoid secrets on the command line.

## How ranking works

1. Compute personalized PageRank on the view's project, team and organization graph with a 25% restart at the active project. A dependency is weighted more heavily than a reverse dependency.
2. Retrieve exact identifiers and weighted FTS5 BM25 matches over names, split identifiers, paths and bodies. Add optional quantized semantic candidates, then score project affinity and identifier coverage.
3. Build a bounded query graph from up to 64 initial candidates, 36 expanded nodes and 192 total nodes. Follow callers, callees, containment, memory evidence and inferred cross-project mentions. For automatic memory links include the exact camelCase, PascalCase or snake_case symbol in the body. Memory `refs` are project-local.
4. Run personalized PageRank with a 34% restart on the weighted seeds. Redistribute dangling mass to the seeds. Mix relevance and graph rank, discount repeated paths, and fit the result to the requested text budget. The file map separately searches entire paths, names, and up to 128 KiB per available source file. Only the first 4 KiB per symbol feeds body search.
5. Single-project, unkeyed, non-expiring Memento code snippets without evidence edges use the ported resident profile. It prioritizes names, docstrings and weighted aliases. Mixed views always use graph ranking.

The graph design draws on [Aider's repo map](https://aider.chat/docs/repomap.html), [HippoRAG 2](https://proceedings.mlr.press/v267/gutierrez25a.html), [FeatLens](https://arxiv.org/abs/2609.26480) and [SWE-ContextBench](https://arxiv.org/abs/2602.08316). Evaluation distinguishes locating a relevant file from solving an issue, following the distinction in [SWE-Explore](https://arxiv.org/abs/2606.07297). This is an independent implementation. See the [SQLiteCG license](sqlitecg-LICENSE) for the upstream transport and schema.

### Optional semantic search

Point `model` at an existing Memento `potion-code-16M-v2` directory or fetch the pinned files. The server verifies both SHA-256 values before loading. It never downloads anything during a search.

```sh
model="$HOME/.local/share/memento-models/potion-code-16M-v2"
mkdir -p "$model"
for file in model.safetensors tokenizer.json
do
  curl -fLSs "https://huggingface.co/minishlab/potion-code-16M-v2/resolve/e9d2a44ca6a05ac6685f3b23709ea57eb7352d5b/$file" -o "$model/$file"
done
```

The model uses 256-dimensional vectors quantized to signed bytes with norm correction. It scans a resident matrix, rebuilt on a local or external SQLite change. Benchmark representative corpora before enabling it for a very large view. The default lexical mode avoids model memory and vector scans. The Python conversation LSA model and automatic hooks remain available through the original Python client.

## Deployment and failure model

- Give the launcher a managed view generated from the engineer's existing repository access and team directory. Deliver it separately from any checkout. Never accept identity, permissions, object URIs, local roots or arbitrary SQL from model arguments. Treat the local user as trusted to read their own cached data. The view is a retrieval boundary within MCP. S3 IAM, endpoint permissions and device policy are the enforcement boundary against a user who can start their own process.
- Scope the reader's `s3:GetObject` grants to the corresponding `am1-<sha256(scope)>/` prefixes and authorized graph prefixes, and restrict `s3:PutObject` to the intended writer and project. Some S3 policies return 403 on a missing object. Where needed grant prefix-restricted listing or have an authorized provisioner seed the namespace. Keep graph publication separate from agent credentials. An authorized HEAD writer is trusted with the project's history. Use private buckets, encryption, versioning, retention controls and audit logs. See [AWS conditional writes](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html).
- Configure standard AWS credentials, `AWS_REGION` and optionally `MEMORY_ENDPOINT_URL` for a compatible HTTPS provider. A loopback port is supported for tests. Require conditional creates and ETag match updates. Hash verification catches damaged data. It cannot authenticate a malicious publisher. Restrict all writable prefixes and isolate different organizations in IAM.
- Never place the SQLite WAL cache on shared network filesystems. Use a private encrypted directory with per-user ownership. Restart on access changes, explicitly purge revoked local views and rotate credentials. Removing access to S3 does not erase copies already downloaded. Offline reads remain available until the local cache is removed.
- Refresh only relevant repositories at startup, with jitter and a local background schedule appropriate to your freshness requirements. `serve` does not perform network I/O on reads. `sync` is explicit. A failed multi-project refresh can leave earlier projects updated. A project memory commit and a graph publication have independent revision boundaries. There is no organization-wide transaction.
- Immutable memory blocks use Memento v1 framing. Publish the block before a conditional HEAD update. A lost acknowledgement can be retried with the identical batch ID and payload. The local index rejects rollback or divergence relative to its last observed tip. A fresh cache trusts the current publisher. Use `--enable-write checkpoint` to write optional AMP1 packs of up to 64 blocks. Readers verify every frame against the chain and can fall back to the original blocks.
- Graph restores check compressed and uncompressed identities and validate the SQLite schema, integrity and declared source flag. The last good serving projection stays available if a refresh fails. There is a 512 MiB per-object and decoded-snapshot cap. Rebuilding a delta can occupy several times the snapshot size in RAM. Split monorepos into project-level feeds, budget local disk and measure refresh fan-out. The 2,000-project test uses synthetic memory and eight local readers. Production S3, IAM revocation and 2,000 simultaneous clients require separate qualification.
