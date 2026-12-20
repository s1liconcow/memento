# Memento Graph

One Rust MCP server searches code and project memory together. It reads [SQLiteCG](https://github.com/s1liconcow/sqlitecg) databases and published graphs, indexes Git checkouts itself, and shares Memento's compressed memory history with the Python client. Engineers query local SQLite. S3 distributes code and arbitrates shared memory updates.

**[Installation and organization setup](references/graph.md) · [Replace the SQLiteCG publisher](references/indexing.md) · [Evaluation results and replication](eval/README.md) · [Example view](examples/view.json)**

On 30 held-out SWE-bench Pro tasks, the server returned 72,934 tokens of retrieval text against 294,711 from published Codex tool outputs. It surfaced 102 of 108 edited paths, compared with 97 in the traces. The 75.3% saving measures early file discovery. Full-session Codex savings remain unverified.

## Run the Rust server

Use a current stable Rust toolchain, Git and a C/C++ build toolchain. Run these commands from a checkout of this repository. The example keeps data under your home directory and registers a read-only server in Codex.

```sh
cargo install --locked --path .
VIEW="$HOME/.config/memento-graph/view.json"
memento-graph -c "$VIEW" init demo --writable
memento-graph -c "$VIEW" index demo .
memento-graph -c "$VIEW" --enable-write call write \
  '{"batch":"demo-1","rows":[{"id":"rank-note","kind":"decision","key":"search.context","text":"Use project_rank to prioritize dependencies across teams.","source":"src/rank.rs"}]}'
memento-graph -c "$VIEW" call search '{"query":"project_rank","tokens":300}'
codex mcp add memento-graph -- memento-graph -c "$VIEW" serve
```

`init` refuses to overwrite a view. For an existing Memento project, [configure the original scope and store](references/graph.md#use-existing-data) before writing. To permit agent writes, add `--enable-write` immediately before `serve` and grant the active project write access. Keep trusted settings outside repositories the agent can edit. The server never auto-captures conversations.

## Publish a shared index

Use a trusted CI view with a project `repo` and a private object prefix. Set the project's `graph_store` only for legacy external feeds. The Rust publisher indexes tracked files in parallel, reuses unchanged file facts, and can resume from S3 on a fresh runner. The same binary handles indexing, publication, sync and MCP.

```sh
memento-graph -c "$PUBLISHER_VIEW" index checkout "$CHECKOUT" --publish --resume
memento-graph -c "$VIEW" sync checkout
```

For stronger call resolution, include a matching compiler index with `--scip path/to/index.scip` on each build. The [TypeScript evaluation](eval/README.md#native-indexing) measured 93.9% call-target recall with SCIP and 85.7% with syntax alone. Published indexes omit source bodies by default. Use `--include-source` only for an authorized audience. See the [migration and rollback steps](references/indexing.md).

## Python skill and hooks

The existing Python installer, hooks, CLI and standalone MCP server remain available. The rest of this page documents that client. Use the Rust setup above for a single unified MCP connection.


Memento gives agents a durable history of project decisions, goals and verified procedures. The skill writes compressed, content-addressed objects to a directory or S3-compatible storage and maintains a local SQLite index for retrieval. Each project has a separate scope. When a decision changes, dependent procedures are retired until you verify them again.

Call the installed skill with `$memento`. For example, “Use $memento to recall the payments project’s release decisions and cite the evidence.”

Use [SKILL.md](SKILL.md) as the agent entry point, or connect a client to the [MCP server](#install-and-connect-the-mcp-server). The CLI works independently on POSIX with Python 3.10+ and SQLite FTS5. Search combines keyword and semantic matches by default. Models run locally and refresh automatically.

## Install in a local agent

Run this **from the project directory** on macOS or Linux with Python 3.10+, SQLite FTS5 and curl. Setup installs the skill and search dependencies, verifies both models, and enables start and stop hooks for detected clients in that directory. In the default mode the hook can save up to 400 characters from a final answer. Use the explicit mode below for private work.

```sh
curl -fsSL https://raw.githubusercontent.com/s1liconcow/memento/main/setup.sh | sh
```

For a preview or a selective install, download the script to a fresh directory, inspect it, then run it from the project you want to enable.

```sh
installer="$(mktemp -d)/setup.sh"
curl -fsSL https://raw.githubusercontent.com/s1liconcow/memento/main/setup.sh -o "$installer"
cat "$installer"
sh "$installer" --dry-run
sh "$installer" --harness codex,claude --capture explicit
```

A standalone installer fetches the skill and installer files from GitHub. It checks each SHA-256 digest against the manifest in the script before running any downloaded Python. The script itself must come from a trusted source. To pin a revision, download `setup.sh` at a reviewed full commit ID in place of `main` and set `MEMENTO_REF` to that same ID when running it. From a trusted checkout, `./setup.sh --project /absolute/path/to/project` uses the local skill files.

Setup creates a private Python environment using `venv` and either `uv` or `ensurepip`. A fresh install downloads Python packages and about 34 MB of [Potion Code v2](https://huggingface.co/minishlab/potion-code-16M-v2) files. It checks the tokenizer and weights against pinned SHA-256 digests, then fits, reloads and queries both the code model and local latent semantic analysis (LSA) on synthetic examples. If verification fails, setup stops before registering changes. Rerun setup to repair damaged model files. A checkout preview with `--dry-run` skips package and model installation.

### Which clients are supported?

| Local client | Skill directory | Hook configuration | Start and completion events |
| --- | --- | --- | --- |
| [Codex](https://developers.openai.com/codex/hooks/) | `~/.agents/skills/memento` | `~/.codex/hooks.json` | `SessionStart`, `Stop` |
| [Claude Code](https://code.claude.com/docs/en/hooks) | `~/.claude/skills/memento` | `~/.claude/settings.json` | `SessionStart`, `Stop` |
| [Gemini CLI](https://geminicli.com/docs/hooks/reference/) | `~/.agents/skills/memento` | `~/.gemini/settings.json` | `SessionStart`, `AfterAgent` |
| [Cursor](https://cursor.com/docs/agent/hooks) | `~/.agents/skills/memento` | `~/.cursor/hooks.json` | `sessionStart`, `afterAgentResponse`, `stop` |
| [GitHub Copilot CLI](https://docs.github.com/en/copilot/reference/hooks-reference) | `~/.agents/skills/memento` | `~/.copilot/hooks/memento.json` | `sessionStart`, `agentStop` |

Open a new session after installation. **In Codex, use `/hooks` to review and trust both commands.** Honor any other client prompts or administrator restrictions. User-level hooks run in the local client. Hosted sessions require their own integration.

### What the hooks do

1. **At start**, Memento syncs the project's object history, then supplies up to 3,000 characters of current goals, decisions, recent episodes and facts. The agent gets the project scope, a reminder to check sources and instructions for leaving a handoff.
2. **During work**, the agent can use the skill to search for more evidence, update decisions and record verified procedures. The start hook asks it to stage a short outcome and next step on stdin before finishing meaningful work.
3. **At turn completion**, the hook saves the staged handoff as an unverified episode. In `summary` mode, if no note is staged, it can use the first short paragraph of the final answer. Cursor supplies that text separately, so the adapter waits for a completed stop. Copilot CLI omits response text from `agentStop` and needs a staged note. A missing note there produces no write.

Hooks never open transcript files or store prompts, tool logs or reasoning from the event. A final answer can repeat sensitive information. The filter skips some common credentials, addresses and URLs but cannot guarantee confidentiality. **Use `--capture explicit` to turn off automatic reply capture.** In that mode the agent is instructed to stage notes only on request. A staged note is still agent-generated data. Enforce permissions independently of memory. Stored episodes persist in history even after logical retirement.

### Manage installation

Use `--harness codex,claude,gemini,cursor,copilot` to choose clients or `--all` for all five. By default the installer checks commands on PATH and client configuration directories. It honors absolute `CODEX_HOME`, `CLAUDE_CONFIG_DIR` and `COPILOT_HOME` paths. Clients sharing the same skill directory can discover the skill even when only one has hooks.

```sh
./setup.sh --all --project /path/to/app --scope alice/app
./setup.sh --project /path/to/app --capture explicit
./setup.sh --harness claude --skill-only
./setup.sh --disable-project /path/to/app
./setup.sh --uninstall
```

- Run setup again to update files or enable another directory. Each directory gets a stable random scope unless you supply `--scope` on first setup. Supply the same scope and trusted object store on another machine to share a project.
- Project registrations live under `~/.config/memento`. Hooks also apply in subdirectories and stop at nested Git repositories. Cursor workspaces with multiple roots are skipped. Hook processes inherit storage settings. Use absolute paths or an S3 URI. Keep storage credentials out of project files.
- Set `MEMENTO_DISABLE_HOOKS=1` in the client's environment to pause both hooks. `--skill-only` installs without adding hooks. `--disable-project` disables an existing registration. `--uninstall` removes managed hooks, skill files, the private environment and downloaded models. It retains scope mappings and memories.
- Setup merges existing strict JSON settings, skips unchanged files and refuses conflicting edits or malformed JSON. Hooks leave sessions running on storage failures. Staged notes are private local files, consumed on completion or discarded after one hour on the next registered start.

## Install and connect the MCP server

Run setup with `--mcp` to add the SDK to the same private environment. Existing MCP installs keep their original launch path on upgrade.

```sh
./setup.sh --mcp
# Or run the standalone installer from your project
curl -fsSL https://raw.githubusercontent.com/s1liconcow/memento/main/setup.sh | sh -s -- --mcp
```

Use `--mcp --skill-only` to install the skill and MCP runtime without hooks. Add `--dry-run` to preview the install. Setup prints the MCP launch command for your client. For Codex, add the command and arguments to the trusted project's `.codex/config.toml`. [Codex MCP configuration](https://developers.openai.com/codex/mcp/)

```toml
[mcp_servers.memento]
command = "/home/alice/.config/memento/runtime/bin/python"
args = ["/home/alice/.agents/skills/memento/scripts/memory.py", "--scope", "alice/payments", "mcp"]
```

Each server serves the single scope you pass at launch. To share memory with an existing installation, use the scope printed by setup and pass the same storage settings through your client's environment. See [storage configuration](references/operations.md#scope-and-lifetime) for local and S3 settings.

MCP tools can search, look up records by key or ID, list recent records, report stats, sync with object storage, write batches, and retire records. Append `--read-only` to the argument list to expose retrieval, stats, and sync only. See the [MCP tool arguments](references/operations.md#mcp-tools).

`./setup.sh --uninstall` removes the managed MCP environment along with the skill and hooks. Remove the MCP entry you added to your client.

## Try it locally

After setup, run from the repository root in a fresh shell. This example isolates the demo in a temporary directory.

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

The first search in a populated scope builds a local hybrid index. Memento reuses it across restarts, indexes small additions immediately, and refits on the next search after substantial changes. For frequent requests, keep one `serve` or MCP process open. Use `sync` to pick up writes from other machines.

If a model or its dependencies fail, Memento warns on stderr, uses SQLite keyword search and retries hybrid automatically. An empty result is a valid hybrid answer. Search and training never download models or send text to an embedding service.

## Search source code

Store one function per record, including its signature and docstring. Use `kind: "code"` for snippets that do not start with a declaration. The index recognizes identifiers, weights function names and docstrings, and matches common abbreviations such as `dict` and `dictionary`.

When more than 90% of active records are code or recognized declarations, Memento uses Potion Code v2 (MIT). Conversation and mixed scopes use local LSA. Both combine semantic scores with keywords. Search works the same way through the CLI, JSONL, MCP and Python.

```sh
python3 scripts/memory.py --scope demo/source write --batch example <<'JSON'
{"id":"sqrt","kind":"code","text":"def sqrt(x): return x ** 0.5"}
JSON
python3 scripts/memory.py --scope demo/source search 'square root of a number'
```

See [model storage and refresh](references/operations.md#read-paths) and [retrieval benchmarks](references/code-retrieval.md).

## Persistence

New stores use `~/.local/share/memento`. If that directory is absent, Memento reuses an existing `~/.local/share/agent-memory` directory in place. Set `MEMORY_HOME` to choose an explicit directory. For portable memory, point `MEMORY_OBJECTS` at a durable absolute directory or a private `s3://bucket/prefix` supporting conditional writes. Keep the local SQLite cache on disk outside this repository. Set access controls on the backing store. Scopes organize memory within a trust boundary. Retiring an entry preserves the original history.

See [Storage and performance](references/operations.md) for configuration, recovery, checkpointing, the JSONL API and limitations.

## Test and benchmark

Run setup first, then use Python 3.12 for the evaluation environment. The tests use temporary stores and a loopback S3 emulator. The optional benchmark downloads hash-verified public inputs and runs third-party reference code. Review the licenses and use an isolated environment.

```bash
python3 -m venv .venv
. .venv/bin/activate
python -m pip install numpy==2.3.5 scikit-learn==1.8.0 tokenizers==0.22.2 safetensors==0.8.0 python-dotenv
export MEMENTO_SCRIPTS="$PWD/scripts"
python memento-eval.py tests
python tests/test_setup.py
python -m pip install 'mcp>=1.28,<2'
python tests/test_mcp.py
python memento-eval.py scale
# Optional reference comparison
python memento-eval.py fetch
python memento-eval.py bench
# Only the production retrieval path
python memento-eval.py bench --method hybrid
```

The [code retrieval comparison](references/code-retrieval.md) covers CoSQA, LoCoMo and LongMemEval-S. The [earlier interactive report](memento-benchmark.html) contains 23,361 measurements from before the code model was added. Both evaluations measure local retrieval and exclude model reasoning, task completion and live cloud latency.

The installer tests run the generated hook commands in temporary profiles, simulate the documented events and check the download manifest. After editing any distributed runtime file, run `python3 tests/pin_setup.py` before testing and committing.
