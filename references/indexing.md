# Publishing code from CI

[Start here](../README.md) · [Access and memory](graph.md) · [Indexer evaluation](../eval/README.md#native-indexing)

## One job per project

Build the Rust executable once with `cargo install --locked --path .` from a pinned Memento checkout. Run it in a trusted, pinned checkout of the code you want to publish. In CI provide scoped AWS credentials, `AWS_REGION` and a private prefix. Protect the publishing identity from untrusted pull requests.

```sh
export MEMENTO_STORE=s3://example-bucket/engineering
memento ci --team foundation
```

The publisher infers the organization and project from Git. If necessary, supply `--org acme --project identity`. The default team is the organization. The resulting index is addressable at `graphs/v1/acme/foundation/identity` beneath the object prefix. Do not put the Memento home or executable inside the indexed worktree. Keep the checkout stable and serialize publishers per project to avoid publishing a superseded commit.

On a workstation with the same organization and authorized prefix, run `memento setup --store s3://example-bucket/engineering` once. `memento sync` discovers new projects and refreshes local copies. Use `memento status` to inspect published revisions and inferred links. A local absolute path works as an object store for testing the same flow.

The publisher omits full source by default. Use `--include-source` only if all readers are authorized for full code. Even metadata can reveal identifiers, literals in signatures, import tokens, headings, paths, hashes and relationships. Review the Git index and use an appropriate audience. A local checkout keeps supported source for detailed evidence. Symlinks, non-UTF-8, NUL-containing files, files over 2 MiB and common build or vendor paths are excluded. For selected configuration and documentation formats, only key names or headings contribute to search.

## Automatic index selection

Tree-sitter grammars ship for Rust, Python, Go, C, C++, Java, JavaScript/JSX and TypeScript/TSX. Extraction covers common declarations and calls. The syntax walker limits recursion to 256 levels and syntactic calls to 8,192 per owner. On supported text files Memento uses outlines. An empty checkout can store memories before code is added.

Memento automatically consumes `index.scip` at the checkout root and `.scip/*.scip` files alongside the syntax facts. It uses global identifiers from the compiler where available and labels weaker name matches as inferred. Languages such as C#, Kotlin, Swift and Scala can contribute compiler definitions and references even without a syntax grammar. In that case references are attributed to the file. The runtime launches no language build or external dependency installer.

If the build already produces SCIP, put it in a standard location. For a TypeScript project with a trusted `scip-typescript` installed in the build environment, the following adds compiler attribution.

```sh
mkdir -p .scip
scip-typescript index --cwd "$PWD" --output "$PWD/.scip/typescript.scip" --no-progress-bar
memento ci --team foundation
```

Use `--scip PATH` to include a non-standard location. Inputs must cover disjoint tracked documents from the same revision. Removing an input retires its facts. Aggregate SCIP input is limited to 256 MiB. Range and path checks reject malformed documents, traversal and mismatched text when embedded. Without embedded text an old in-bounds range may still match, so generate the artifacts at the same revision.

| Evidence | What a reader can infer |
| --- | --- |
| `scip` | A provided global symbol identity matched a definition. A call also requires an AST call at that position. Generic reads, writes, imports and references remain distinct. |
| `inferred` | Tree-sitter found a call with a unique local, project or sufficiently distinctive cross-project name in the authorized view. Ambiguous names at a level with candidates remain unresolved. |
| `contains` | An AST declaration encloses the other declaration. |

`trace` reports up to three locations per visited edge as `[origin project:path:line:column]`. Lines and UTF-8 byte columns start at one. The SCIP reader handles compact and typed ranges, converts UTF-8, UTF-16 and UTF-32 positions and assumes UTF-16 for unspecified encodings. File-local SCIP IDs are excluded from global resolution. A matching compiler occurrence suppresses name fallback even if the external target is absent. Match quality depends on the index producer, consistent package versions and the indexed build configuration. Dynamic dispatch and runtime behavior require independent verification.

## Design

The design borrows [Glean's ownership model](https://glean.software/docs/implementation/incrementality/) and the separation of [symbols, definitions and use locations](https://github.com/facebookincubator/Glean/blob/f4523c7db1a23059fceedf1d0cfc4dcdcaf6d6da/glean/schema/source/scip.angle). Here each base fact has one file owner. SQLite tables and indexed joins implement the derivations. This is a smaller model than Glean's multi-owner derivations and Angle query engine. The [SCIP protocol](https://github.com/scip-code/scip/blob/main/scip.proto) supplies an optional interop layer.

1. Enumerate tracked working-tree paths and hash eligible contents on every run. A file fingerprint includes the extractor generation, source policy and the relevant SCIP document. Reuse matching facts. Parse changes in parallel batches of 64. This still incurs a scan and snapshot hashing on a warm run.
2. In a private [builder database](../src/native.sql), swap changed files and delete disappeared owners in one transaction. A symbol ID derives from path, kind, qualified name and duplicate ordinal. Inserting an unrelated function before it leaves its ID intact. Moving files, renaming or reordering same-name overloads can change identities.
3. Apply only changed owners to the serving database. Replace affected symbols, source, FTS postings, file maps and optional vectors together. Retain other handles and memory. The [change triggers](../src/affected.sql) mark names in the owning project and direct dependents. [Resolution](../src/resolve.sql) runs after additions and removals, so an unchanged caller can gain or lose a target. A filtered view can resolve only authorized projects. Search and trace read the result through indexed forward and inverse joins. PageRank gives SCIP edges 1.4 times the weight of syntactic edges of the same kind.
4. Compress changed 4 KiB pages into a bounded chain, or issue a new base when patches grow large. Capture the previous manifest before building. Use conditional publication against that version. On conflict, rerun from the current approved commit. Use ordered CI per project to avoid a late job publishing an obsolete checkout. If the manifest already names identical bytes, source policy, SCIP flag and revision, no upload is needed.
5. A persistent worker retains its native builder. On a fresh worker `memento ci` automatically verifies and reuses the current compatible feed as the builder base. A first publication, a source-policy change or a schema change starts a new builder. Use this only with a trusted publisher-controlled prefix. A fresh serving database still needs its initial full import. Snapshots are limited to 512 MiB decoded. Split larger repositories into project feeds.

The CLI reports file counts, parsed and reused units, deletions, changed node count and SCIP coverage. `edges` counts structural or imported edges. `occurrences` counts use sites including unresolved names. Dynamic call links live in the local `xref` view, so the two counts answer different questions.

For multi-team deployments review [organization access, refresh and recovery](graph.md#organization-access).
