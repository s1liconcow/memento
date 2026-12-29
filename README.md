# Memento

**Shared memory for teams that build with AI agents.** Memento gives your team's coding agents one place to look up your code and the decisions behind it. An agent can ask one question and get back the relevant code, even from another team's project, along with the note that explains it. The answers are short, so agents spend fewer tokens searching.

Memento is a single Rust program. It reads your code, stores your team's notes and connects to your AI tools through MCP (Model Context Protocol), the standard way those tools talk to other programs.

[Website](https://s1liconcow.github.io/memento/site/) · [Benchmarks](https://s1liconcow.github.io/memento/site/methods.html) · [Sharing with your team](https://s1liconcow.github.io/memento/site/indexing.html) · [Using and managing Memento](https://s1liconcow.github.io/memento/site/architecture.html) · [Landing page source](site/)

## Install Memento

You need Git, the current stable version of Rust and a C/C++ compiler. Open a terminal in a code project you trust and run three commands.

```sh
cargo install --locked --git https://github.com/s1liconcow/memento
memento setup
memento ask "How does authentication work?"
```

The first command installs Memento. You only need it once. The second connects the project you're in, so repeat it in each project you want Memento to know about. The third asks your first question.

`memento setup` does three things:

- **Reads your code.** It builds a searchable index of the files that Git tracks.
- **Creates a private store.** The index and your notes stay on your computer.
- **Connects your AI tools.** It looks for **Codex, Claude Code, Cursor, Gemini CLI and GitHub Copilot CLI** and adds Memento to the ones it finds. Your other settings stay as they are. Memento backs up any settings file before changing it and tells you about any it couldn't update safely.

Restart your AI tool from inside the project when setup finishes. Run `memento doctor` to check the connection and the local database.

You don't need an API key, a cloud service or a map of how your projects fit together. Memento doesn't call a hosted AI model to answer a question. Each answer includes file names and line numbers, so your agent can check the source.

### Example

In our [two-project test](eval/product.py), the checkout project uses a function that belongs to the identity project. The identity team has also saved a rule about it with `memento remember`. Asking `memento ask "How does authentication work?"` from checkout returns this, shortened here:

```text
Checkout must reject expired sessions before checking account access. [#3 identity auth.policy ADR-17]
#1 checkout function authenticate gateway.ts:2-4 | … verifySession(request.cookies.session)
#1 >calls [inferred checkout:gateway.ts:3:10] #2 identity function verifySession session.ts:1-3 | … checkAudience(token) && !isExpired(token)
```

- **The first line** is the team's rule. The brackets show the project it came from, its name and its source document.
- **The second line** is the checkout code that handles sign-in, with its file and line numbers.
- **The third line** shows that this code calls a function in the identity project, and what that function does.

Numbers such as `#1` are handles. Your agent can pass one to `get` to read the full code, or to `trace` to follow what calls what. A link marked `inferred` is a match by name. A link marked `scip` comes from the code's compiler.

Your AI tool asks the same question through a tool called `ask`, with `{"question":"How does authentication work?"}`. The answer is the same as on the command line when the project and length limit are the same.

## Everyday use

| Command | What it does |
| --- | --- |
| `memento ask "Who calls verifySession?" --tokens 320` | Ask a question. `--tokens` is optional and limits the length of the answer. |
| `memento remember "Reject expired sessions before checking access" --key auth.policy --source ADR-17` | Save a decision under a name. Leave out `--key` for an ordinary note. |
| `memento call get '{"key":"auth.policy"}'` | Read a saved decision and its permanent ID (UID). |
| `memento remember "New decision" --key auth.policy --expect UID` | Replace a decision, but only if nobody has changed it since you read it. |
| `memento forget UID` | Stop a note, and any notes that depend on it, from appearing in answers. The history is kept. |
| `memento artifact list` | See the [saved results](#reuse-expensive-results) that later sessions can reuse. |
| `memento status` | See which projects you can search and why Memento thinks they're related. |
| `memento index` | Pick up your latest code changes. |
| `memento sync` | Fetch updates right away and find newly shared projects. |
| `memento doctor` | Check Git, your AI tool settings and the local database. |
| `memento setup` | Connect the current project and your AI tools. |
| `memento mcp` | Run the connection your AI tools use. Setup arranges this for you. |
| `memento ci --store s3://example-bucket/engineering` | Share a project's index with your team from an automated build. |

To search across two projects on your computer, run `memento setup` in both. They need to belong to the same owner on Git. Memento then works out how they're related from the code they share, the functions they call and the notes that mention them. It updates those links as things change, and results from closely related projects rank higher.

## Share across teams

Teams share through a private folder in Amazon S3 or compatible storage. An automated build publishes each project's index there, and everyone with access can search it.

```sh
# In the identity project's trusted build
memento ci --store s3://example-bucket/engineering --team foundation

# On a developer's computer, in another project from the same organization
memento setup --store s3://example-bucket/engineering --team orders
memento ask "Where is the session verified?"
```

**Set up access first.** Put only projects that the whole audience may read in one folder. Use separate credentials for publishing and for reading. Memento accepts the standard AWS environment variables, and you can set `MEMENTO_STORE` instead of typing `--store` each time.

**What gets shared.** The published index leaves out full source code by default. It includes file and function names, so keep the store private. Shared notes are read-only unless you run `setup --allow-write` for someone who is allowed to add them.

**Staying up to date.** Teammates' new notes and published code arrive by themselves while you search. Memento checks the shared store at most once a minute. Run `memento sync` to find newly shared projects.

**Names.** Memento takes the organization and project names from the project's Git address. Without one, it uses `local` and the folder name. You can choose your own with `--org`, `--team` and `--project`. If you don't name a team, Memento uses the team the project was published under, or else the organization name.

**Large organizations.** With 2,000 or more engineers, split storage by audience, or create [managed views](https://s1liconcow.github.io/memento/site/architecture.html#organization-access) from the access lists you already have. Your storage permissions decide what each person can read, and only those projects affect their results.

## Reuse expensive results

Agents that run on a schedule often repeat the same costly step, such as scanning a large BigQuery table. With Memento, one session saves the result as an **artifact** and the next session picks it up, even on another computer.

```sh
# The first session runs the query and saves the result
memento artifact save daily-events daily.parquet \
  --description "Events per user per day from the clickstream table" \
  --recipe-file daily.sql --depends-on daily.sql \
  --input bq:acme.logs.events=1766012345678

# A later session checks it against the table's current timestamp
memento artifact get daily-events --input bq:acme.logs.events=1766012345678
```

If nothing has changed, Memento returns the path of a local copy. If the table or `daily.sql` has changed, it answers `stale` and returns the saved query, so the agent knows to rebuild. Agents do the same through the `artifact` and `save_artifact` tools, and `ask` finds artifacts by their description.

Artifacts go to the same place as your notes: your shared store if you set one up, or your own computer if you didn't. The [artifact guide](https://s1liconcow.github.io/memento/site/architecture.html#artifacts) covers saving tables and views, expiry and clean-up.

## What we measured

- **Fewer tokens to find code.** One question per task returned 89.5% less text than Codex read in its recorded early searches.
- **Ahead of two open-source leaderboard winners.** Memento found the right code or message more often than InsightMem and Resurface in [our own search tests](https://s1liconcow.github.io/memento/site/retrieval.html).
- **State of the art for local conversation search.** Memento found every conversation a question needed in its top five results for 94.5% of LongMemEval-S questions. As of December 25, 2026, that is the [best published score](https://s1liconcow.github.io/memento/site/methods.html#conversation-search) for a system that searches entirely on your own machine.
- **Issues solved.** An AI model solved 47 of 60 coding issues with Memento and 45 without.

### Solving coding issues

**GPT-6 Luna solved 47 of 60 coding issues with Memento and 45 alone.** The issues come from SWE-bench Pro, a public set of real problems from open-source projects. We used 30 from Ansible and 30 from qutebrowser, and gave the model one attempt at each issue with Memento and one without. That made 120 separate sessions. With Memento, the model received one `ask` answer along with the issue.

Both versions solved the same 42 issues and missed the same ten. Memento gained five and lost three, a net change of **+3.3 percentage points**. The [issue report](https://s1liconcow.github.io/memento/site/repairs.html) lists every result and explains the three losses.

### Finding the right files

We also compared how much text an agent reads while looking for the right files. We took 30 more SWE-bench Pro tasks with published recordings of Codex at work, then ran Memento on the same versions of the code.

| Search method | Lookups | Tokens returned | Reduction | Files found |
| --- | ---: | ---: | ---: | ---: |
| Recorded Codex searches | 120 | 294,711 | baseline | 97/108 |
| Memento, same number of lookups | 120 | 72,934 | **75.3%** | **102/108** |
| Memento, one `ask` per task | 30 | 31,036 | **89.5%** | 99/108 |

"Files found" counts the files that the real fix changed. Every method found at least one of them on every task. See the [full results](https://s1liconcow.github.io/memento/site/exploration.html).

### Keeping up with code changes

Memento picked up a one-function change in **88.60 ms**. [SpannerCG](https://github.com/cloudspannerecosystem/spannercg), another code indexing tool, took **811.45 ms** on the same project, so Memento was **9.2× faster**.

We also checked how often each tool worked out which function a line of code calls. On their own, SpannerCG found 89.07% and Memento 85.41%. With data from the code's compiler, Memento found 93.79% and SpannerCG 89.94%.

In a separate test on one computer, Memento loaded 100,000 made-up notes from 2,000 projects in 5.95 seconds. See the [results and how to repeat them](https://s1liconcow.github.io/memento/site/methods.html#update-speed-and-code-links).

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

The website is built with Python 3.12 and Pandoc. Run `python3 scripts/build_site.py` to rebuild the guides and reports, and add `--check` to verify the pages and links. Memento itself is written entirely in Rust.

Memento's approach to updating only what changed is adapted from [Glean](https://github.com/facebookincubator/Glean), and the [sharing guide](https://s1liconcow.github.io/memento/site/indexing.html#design) explains how. See [SQLiteCG's license](references/sqlitecg-LICENSE) for the original data format and transport.
