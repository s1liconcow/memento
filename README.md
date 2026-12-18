# Memento

Memento gives agents a durable history of project decisions, goals and verified procedures. The skill writes compressed, content-addressed objects to a directory or S3-compatible storage and maintains a local SQLite index for retrieval. Each project has a separate scope. When a decision changes, dependent procedures are retired until you verify them again.

Call the installed skill with `$memento`. For example, “Use $memento to recall the payments project’s release decisions and cite the evidence.”

Use [SKILL.md](SKILL.md) as the agent entry point. The CLI works independently on POSIX with Python 3.10+ and SQLite FTS5. Basic retrieval runs entirely on the standard library.

## Try it locally

Run from the repository root in a fresh shell. This example isolates the demo in a temporary directory.

```bash
export MEMORY_HOME="$(mktemp -d)"
export MEMORY_OBJECTS="$MEMORY_HOME/objects"
python3 scripts/memory.py --scope demo/payments write --batch release-27 <<'JSON'
{"id":"target27","kind":"decision","key":"deploy.target","text":"Use staging for release 27.","source":"Release meeting 27"}
JSON
python3 scripts/memory.py --scope demo/payments get --key deploy.target
python3 scripts/memory.py --scope demo/payments search 'release staging' -k 5
python3 scripts/memory.py --scope demo/payments verify
```

For frequent requests, run `serve`, send `{"op":"warm"}` once and send subsequent queries as JSON lines. Use `sync` to pick up writes from other machines. Optional `train` adds a local semantic model.

## Persistence

New stores use `~/.local/share/memento`. If that directory is absent, Memento reuses an existing `~/.local/share/agent-memory` directory in place. Set `MEMORY_HOME` to choose an explicit directory. For portable memory, point `MEMORY_OBJECTS` at a durable absolute directory or a private `s3://bucket/prefix` supporting conditional writes. Keep the local SQLite cache on disk outside this repository. Set access controls on the backing store. Scopes organize memory within a trust boundary. Retiring an entry preserves the original history.

See [Storage and performance](references/operations.md) for configuration, recovery, checkpointing, the JSONL API and limitations.

## Test and benchmark

Use Python 3.12 for the evaluation environment. The tests use temporary stores and a loopback S3 emulator. The optional benchmark downloads hash-verified public inputs and runs third-party reference code. Review the licenses and use an isolated environment.

```bash
python3 -m venv .venv
. .venv/bin/activate
python -m pip install numpy==2.3.5 scikit-learn==1.8.0 python-dotenv
export MEMENTO_SCRIPTS="$PWD/scripts"
python memento-eval.py tests
python memento-eval.py scale
# Optional reference comparison
python memento-eval.py fetch
python memento-eval.py bench
```

Download and open the [interactive benchmark report](memento-benchmark.html) locally to compare the retrieval engines, inspect first-pass and repeated searches, and export the 23,361 measurements. The evaluation measures local retrieval on LoCoMo and CoSQA. It excludes model reasoning, task completion and live cloud latency.
