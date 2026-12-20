# Replacing the SQLiteCG index job

Use `memento-graph index` for both a developer checkout and the CI publisher. The Rust executable includes the parsers, builds the SQLite graph and serves its projection over MCP. There is no SQLiteCG process, Glean service, remote vector store or required compiler invocation. For TypeScript CI I recommend supplying SCIP from the build. The [call target evaluation](../eval/README.md#native-indexing) shows why.

## Cut over a project

1. Give the publisher an isolated [view](graph.md#choose-a-view) with one project, its existing `repo` label, a private cache and the organization's object prefix. Omit `graph_store` on this project. The new default feed lives under `graphs/v1/{organization}/{team}/{id}`. Keep the previous SQLiteCG feed intact.
2. Build the Rust binary once with `cargo install --locked --path .`. Run the following on a trusted checkout. Keep the executable, configuration, credentials and output directory outside the worktree. Pin the checkout for the duration of the job.
3. Create a canary reader with the same organization, team, project ID, object prefix and repo label. Remove the migrated project's `graph_store` in the reader. Keep `scope` unchanged to retain existing memory. Include related, authorized projects and set `depends_on` on each consumer.
4. Sync, check the revision and compare sample paths, callers and relevant memories. Switch the remaining readers in batches. Roll back by restoring their previous view and syncing. Old and new feeds can coexist for different projects.

```sh
# Either build locally with source, or publish a metadata feed from CI.
memento-graph -c "$LOCAL_VIEW" index checkout "$CHECKOUT"
memento-graph -c "$PUBLISHER_VIEW" index checkout "$CHECKOUT" --publish --resume

# On a workstation
memento-graph -c "$VIEW" sync checkout
memento-graph -c "$VIEW" stats
memento-graph -c "$VIEW" call search '{"query":"calculateInvoice","k":4,"tokens":300}'
# Substitute a numeric handle returned above.
memento-graph -c "$VIEW" call trace '{"id":42,"direction":"callers","tokens":400}'
```

A plain `index` includes supported source locally. With `--publish` the builder omits source bodies by default. Add `--include-source` for private code search when every reader is authorized for the full checkout. Paths, identifiers, literals in signatures, hashes and relationships remain sensitive even in metadata mode. Review tracked inputs before publishing. Corpus filters skip symlinks, non-UTF-8, NUL bytes, files over 2 MiB and common vendor and build paths. Metadata files contribute selected key names and headings. The Rust publisher does not interpret SQLiteCG-specific exclusion rules.

## Optional language index

Run a trusted language indexer against the same checkout, after dependencies have been installed. For example, with `@sourcegraph/scip-typescript@0.6.2` on the CI path and a project-level `tsconfig.json`, use the following.

```sh
scip-typescript index --cwd "$CHECKOUT" --output "$RUNNER_TEMP/typescript.scip" --no-progress-bar
memento-graph -c "$PUBLISHER_VIEW" index checkout "$CHECKOUT" \
  --scip "$RUNNER_TEMP/typescript.scip" --publish --resume
```

Repeat `--scip PATH` for disjoint sets of documents. Supply the intended overlays on every run. Omitting one removes its contributions and reverts those files to syntax-only coverage where available. An input must contain tracked documents. Paths are matched to Git's list and never opened on the authority of the protobuf. The reader rejects malformed ranges, path traversal, duplicate tracked documents, and mismatched document text when present. Without embedded text, a stale but in-bounds range can still match. Pin SCIP input digests to the build commit in CI. Aggregate input size is limited to 256 MiB, with additional working memory needed to decode protobufs.

| Evidence | What a reader can infer |
| --- | --- |
| `scip` | A provided global symbol identity matched a definition. A call also requires an AST call at that position. Generic reads, writes, imports and references remain distinct. |
| `inferred` | Tree-sitter found a call with a unique same-file, project or direct dependency name at the preferred level. Ambiguous names at a level with candidates remain unresolved. |
| `contains` | An AST declaration encloses the other declaration. |
| Legacy edges | The upstream graph supplies the relation. Legacy snapshots lack native occurrence evidence. |

`trace` reports up to three locations per visited edge as `[origin project:path:line:column]`. Lines and UTF-8 byte columns start at one. The SCIP reader handles compact and typed ranges, converts UTF-8, UTF-16 and UTF-32 positions and assumes UTF-16 for unspecified encodings. File-local SCIP IDs are excluded from global resolution. A matching compiler occurrence suppresses name fallback even if the external target is absent. Match quality depends on the index producer, consistent package versions and the indexed build configuration. Dynamic dispatch and runtime behavior require independent verification.

## Facts, ownership and invalidation

The design borrows [Glean's ownership model](https://glean.software/docs/implementation/incrementality/) and the separation of [symbols, definitions and use locations](https://github.com/facebookincubator/Glean/blob/f4523c7db1a23059fceedf1d0cfc4dcdcaf6d6da/glean/schema/source/scip.angle). Here each base fact has one file owner. SQLite tables and indexed joins implement the derivations. This is a smaller model than Glean's multi-owner derivations and Angle query engine. The [SCIP protocol](https://github.com/scip-code/scip/blob/main/scip.proto) supplies an optional interop layer.

1. Enumerate tracked working-tree paths and hash eligible contents on every run. A file fingerprint includes the extractor generation, source policy and the relevant SCIP document. Reuse matching facts. Parse changes in parallel batches of 64. This still incurs a scan and snapshot hashing on a warm run.
2. In a private [builder database](../src/native.sql), swap changed files and delete disappeared owners in one transaction. A symbol ID derives from path, kind, qualified name and duplicate ordinal. Inserting an unrelated function before it leaves its ID intact. Moving files, renaming or reordering same-name overloads can change identities.
3. Apply only changed owners to the serving database. Replace affected symbols, source, FTS postings, file maps and optional vectors together. Retain other handles and memory. The [change triggers](../src/affected.sql) mark names in the owning project and direct dependents. [Resolution](../src/resolve.sql) runs after additions and removals, so an unchanged caller can gain or lose a target. A filtered view can resolve only authorized projects. Search and trace read the result through indexed forward and inverse joins. PageRank gives SCIP edges 1.4 times the weight of syntactic edges of the same kind.
4. Compress changed 4 KiB pages into a bounded chain, or issue a new base when patches grow large. Capture the previous manifest before building. Use conditional publication against that version. On conflict, rerun from the current approved commit. Use ordered CI per project to avoid a late job publishing an obsolete checkout. If the manifest already names identical bytes, source mode, SCIP flag and revision, no upload is needed.
5. A persistent worker retains its native builder. On a fresh worker `--resume` verifies and reuses the current compatible feed as the builder base. A first publication, a source-policy change or an incompatible older feed starts a new builder. Use this only with a trusted publisher-controlled prefix. A fresh serving database still needs its initial full import. Snapshots are limited to 512 MiB decoded. Split larger repositories into project feeds.

The CLI reports file counts, parsed and reused units, deletions, changed node count and SCIP coverage. `edges` counts structural or imported edges. `occurrences` counts use sites including unresolved names. Dynamic call links live in the local `xref` view, so the two counts answer different questions.

## Coverage and rollout limits

Tree-sitter is bundled for Rust, Python, Go, C, C++, Java, JavaScript/JSX and TypeScript/TSX. Extraction selects common declaration and call forms, with a recursion limit of 256 and 8,192 syntactic call sites per owner. Additional file types such as C#, Kotlin, Swift and Scala can contribute SCIP definitions and references. Without an AST their uses are attributed to the file. This release does not cover every SQLiteCG framework rule, language, UI or CLI command. Upstream SQLiteCG readers should stay on their existing feed. Upgrade native readers to 0.2 before switching publishers.

Operate the [local-first service](graph.md#deployment-and-failure-model) with project-specific credentials. Use a protected machine-generated allowlist for each engineer. Ranking weights never grant access. Keep SQLite and local builder caches private, purge revoked views and never distribute a shared writable SQLite file across workstations.
