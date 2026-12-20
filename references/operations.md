# Storage and performance

## Scope and lifetime

Run from a private POSIX environment. Use one trusted principal per storage root. A scope partitions indexes and object keys. It grants no access rights. Enforce permissions outside the process. The default object path is `$MEMORY_HOME/objects`, and the disposable SQLite cache is in `$MEMORY_HOME/index`. New installations default to `~/.local/share/memento`. An existing `~/.local/share/agent-memory` directory stays in use if the new directory is absent. Set `MEMORY_HOME` explicitly to select a store when both exist. Keep SQLite on a local disk. Store objects on a durable POSIX volume with working advisory locks, atomic renames and fsync, or in a private S3 bucket.

Use an existing, approved bucket with reliable read-after-write and conditional PUT support. Configure environment variables through a secrets manager. Never put credentials in a command, document or memory. Set these before opening the store.

| Variable | Meaning |
| --- | --- |
| MEMORY_OBJECTS | Absolute directory or s3://bucket/simple-prefix |
| MEMORY_REGION | Signing region, defaults to AWS_REGION or us-east-1. Use auto with compatible R2 endpoints. |
| MEMORY_ENDPOINT_URL | Optional HTTPS origin for path-style S3. AWS defaults to https://s3.REGION.amazonaws.com |
| AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_SESSION_TOKEN | Standard environment credentials, session token for temporary credentials |

Allow GetObject and PutObject under the designated prefix. An absent HEAD must return 404. AWS can return 403 instead without appropriate ListBucket rights. The client requires ETags, conditional creation via If-None-Match and updates via If-Match. It does not follow redirects. Test in an empty private prefix before adopting a compatible service. Use the correct region. Use encryption and retention controls appropriate for the data. Stored records and indexes contain plaintext.

## Record contract

`write` accepts a JSON document, array or JSONL. Use up to 10,000 rows and less than 31 MiB per batch. IDs default to a digest of batch ID and position. Assign explicit IDs for references. Use `text` and an optional `source`, `session`, `id`, `at`, `expires`, and `refs` array. Timestamps are integer Unix seconds. Use one assertion per key. Kinds are episode (default), code, check, decision, fact, goal, preference, procedure. The final five require a key. A procedure needs a verification description and at least one active check ID in refs. The operator must verify the result before writing the check. The program verifies linkage only.

References must point to existing active records or earlier records in the batch. The earliest source expiry also limits the dependent. An update uses a new immutable ID and the current ID in `expect`. Omit expect for creation. If a record has expired or been retracted, recreate its key with a new ID. No earlier value is reactivated. Choose a unique batch ID per logical operation. If a write response is lost, retry with the identical batch and body. Stale expectations fail. Re-read before resolving them.

## Read paths

Use `search` for ranked evidence, `get` for exact keys and IDs, and `recent --before CURSOR` for earlier pages in ingestion order. Search scores are local ranking signals. Inspect text before citing it. Each CLI invocation refreshes from object storage. A long-lived connection sees local committed writes and refreshes remote changes at open, on `sync`, or before writing. Issue sync before critical decisions. Never answer from a failed refresh.

- SQLite FTS5 with English stemming and identifier splitting works with the standard library on untrained stores.
- Run `train` on a representative collection to fit a local latent semantic model. Training needs NumPy and scikit-learn. Use OPENBLAS_NUM_THREADS=1 and OMP_NUM_THREADS=1 for small indexes. Training uses local document text from this scope and runs without network calls. Refitting refreshes the vocabulary after substantial drift. Keep long discussions split into individual turns.
- For repeated searches keep a Python process running. The trained index uses NumPy, a sparse BM25 variant, document vectors, identifier weighting and adjacent dialogue evidence. Warm-up materializes a read-only copy of live records, postings and a float32 matrix in RAM. New items extend it incrementally. State changes that retire rows cause a reload. Dense similarity scans active vectors. Partition very large histories by project. Untrained `warm` uses only the sparse resident ranker.
- For a code collection, use `train --code-model DIR`, `mem.train(code_model=directory)` or `{"op":"train","code_model":"/absolute/path/to/potion"}`. The directory must hold `tokenizer.json` and `model.safetensors` from minishlab/potion-code-16M-v2 at revision `e9d2a44ca6a05ac6685f3b23709ea57eb7352d5b`. Memento verifies SHA-256 before using either file. No training or search command downloads weights or sends records to another service.
- At training time more than 90% of live, unexpired records must have kind `code` or start with a recognized declaration (`def`, `class`, `func`, `function`, `fn`). Other collections use LSA. The response includes the selected model when a directory is supplied. Retrain after substantial changes in the mix of code and dialogue.
- The code model projects 256-dimensional static token embeddings to 128 dimensions using documents from this scope. SQLite stores the projected table and tokenizer (about 17 MB), 512 bytes per document vector and precomputed keyword weights for code. The weights and vector are removed together when a document is retired. Search needs NumPy and `tokenizers==0.22.2` in the serving environment. Training also needs `safetensors==0.8.0`. The original files are only needed for retraining. The token table occupies about 33 MB in RAM. The warm code index can use up to another 32 MiB for common-term weights. Use one BLAS thread for low latency. The optional model is local to this cache and must be trained again after restoring to a new machine.

Run `serve` with one JSON request per line, on stdin. Each response is one JSON object with result or error. A process serves one fixed scope. Reserve stderr for diagnostics.

```json
{"op":"sync"}
{"op":"warm"}
{"op":"get","key":"deploy.target"}
{"op":"search","query":"release staging","k":5}
{"op":"recent","kind":"goal","k":3}
{"op":"write","batch":"report-43","rows":[{"text":"CI completed successfully.","source":"CI 43","id":"ci43","kind":"check"}]}
{"op":"verify"}
```

Python can add the bundled scripts directory to sys.path, then use `from memory import Memory` and `with Memory("principal/project") as mem:`. Use one instance per thread. The Python methods accept the same keyword arguments. Python get uses uid for an ID. The JSONL API accepts id or uid. A trained index needs NumPy. Use a fresh local cache and the same object path for a standard-library-only recovery.

## MCP tools

Run `setup.sh --mcp` and configure your MCP client with the launch command it prints. For a manual install, run `python -m pip install 'mcp>=1.28,<2'` in your own virtual environment and have the client run that interpreter with `/absolute/path/to/scripts/memory.py --scope principal/project mcp`. The server opens one store on the first tool call. It uses the same local or S3 settings as the CLI. Append `--read-only` to omit `write` and `forget`.

| Tool | Arguments and result |
| --- | --- |
| `search` | `query`, optional `k` and `kind`. Returns ranked `records`. |
| `get` | Exactly one of `key` and `id`. Returns `record`, which is null when absent or inactive. |
| `recent` | Optional `k`, `kind` and `before`. Returns `records` in reverse ingestion order, each with a cursor for pagination. |
| `stats` | Returns the scope, local revision, head and record counts. |
| `sync` | Refreshes the local index and returns the synced revision and head. |
| `write` | `batch` and `rows`, an array of records. Returns a write receipt. |
| `forget` | `id` and `batch`. Logically retires the record and its dependents and returns a write receipt. |

Use the same [record contract](#record-contract) for writes. Retry with the original batch ID and identical arguments. Sync before relying on changes made from another machine. Tool results contain structured JSON and a JSON text copy for client compatibility.

## Checkpoints

Run `checkpoint` for stores that are frequently restored to fresh machines. The first run reads the existing blocks and packs groups of 16 to 64 compressed batches into immutable objects up to 32 MiB each. Large groups stay unbundled. New readers validate each packed frame against the same authoritative hash chain. A missing or damaged pack falls back to original blocks. The index and HEAD are unchanged. Never remove the original objects.

Allow space for roughly another compressed copy. Avoid repeatedly checkpointing a partial group as the history grows, since the next write changes that group’s tip. Prefer checkpoints at multiples of 64 batches or immediately before migration. Verification still checks the original objects one by one.

## Durability

A batch writes an immutable, compressed, SHA-256 addressed block and conditionally advances HEAD. SQLite applies only committed history. A crash after publishing HEAD is repaired on the next sync. Interrupted writers can leave unreferenced blocks. Never expire individual blocks from a live chain. Protect HEAD from rollback and protect the whole prefix from untrusted writers. Hashes detect accidental corruption. A malicious storage administrator can replace history.

To recover a damaged cache, choose a new empty MEMORY_HOME and point MEMORY_OBJECTS at the original absolute object directory or S3 prefix. Use the identical scope, run `verify`, compare the revision and head against a known write receipt (revision and block) or backup, and rerun `train` if desired. Verify checks reachable blocks, the batch ledger, SQLite integrity and FTS structure. It does not authenticate the source. The local model is derived and can be rebuilt. Logical retirement leaves bytes in the original blocks, backups, indexes and potentially model statistics. For removal, migrate only authorized live records to a fresh store, refit there, and follow the owner's retention and deletion policy for prior stores and caches.
