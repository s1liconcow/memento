# Using and managing Memento

[Start here](../README.md) · [CI](indexing.md) · [Benchmarks](../eval/README.md)

Set up your AI tools, keep answers current, save and share notes, and control who can read what.

## Terms to know

| Term | Meaning |
| --- | --- |
| Checkout | A copy of a code project on your computer, managed by Git. |
| Index | Memento's searchable summary of a project's code. |
| Memory | A note or decision that someone saved with `remember`. |
| Key | A name for a decision, such as `auth.policy`. |
| Handle | A short number such as `#42` that points to one search result. |
| UID | The permanent ID of a memory. |
| Store | The place shared data lives, usually a private folder in Amazon S3. |
| View | The set of projects you're allowed to search. |
| MCP | Model Context Protocol, the standard way AI tools connect to other programs. |
| Artifact | A saved result, such as a query extract, that later sessions can reuse. |
| Token | A small chunk of text. AI usage is measured in tokens. |

## Local use

Run `memento setup` inside a project you trust. Memento indexes the code, remembers where the project lives and connects the AI tools it finds. It keeps the list of projects in `~/.memento/workspaces.json`.

You can also run `memento ask` before setup. That adds the current project without touching your AI tool settings.

Start your AI tool from inside the project, because Memento uses the folder to work out which project you mean. If your tool always starts somewhere else, use a [managed view](#organization-access).

### Which settings change

Setup adds one entry named `memento` to the settings of each AI tool it finds. The entry points to the Memento program, so run setup again if you move it.

| Agent | Settings |
| --- | --- |
| Codex | `~/.codex/config.toml` under `mcp_servers.memento` |
| Claude Code | `~/.claude.json` |
| Cursor | `~/.cursor/mcp.json` |
| Gemini CLI | `~/.gemini/settings.json` |
| GitHub Copilot CLI | `~/.copilot/mcp-config.json` |

In the JSON files, the entry is `mcpServers.memento`. Setup also follows `CODEX_HOME`, `CLAUDE_CONFIG_DIR` and `COPILOT_HOME` if you use them to move your settings.

Memento leaves a file alone if it's damaged, is a symbolic link or already has a conflicting entry, and setup reports it. Read the result for each tool, then run `memento doctor`.

**Protect the `~/.memento` folder.** Before changing a settings file, Memento saves a copy in `~/.memento/backups`. Those copies can contain passwords or keys.

### Moving or renaming things

- Set `MEMENTO_HOME`, or pass `--home PATH`, to keep Memento's data in another folder.
- Set `MEMENTO_ORG`, `MEMENTO_TEAM`, `MEMENTO_PROJECT` and `MEMENTO_STORE` to choose defaults when a project is first added or during an automated build.
- Pass `--org`, `--team` or `--project` to `setup` to change a project's names later.
- Give each project a unique name within a view. If you have two checkouts of the same repository, name them explicitly.

### Uninstalling

Check first for notes that exist only on your computer. Then remove the `memento` entry from each AI tool's settings, stop any running Memento servers and delete the program.

### Keeping answers up to date

- **Your current project updates itself.** Memento checks for changes whenever you run `ask` or `remember`, or start your AI tool. It rereads only the files that changed. The first setup takes longer, as does the first run after your set of projects changes.
- **A shared store syncs itself.** When your agent searches, Memento checks the store for new notes and newly published code, at most once a minute. It also picks up files you've just edited in the current project. A search waits up to two seconds for the check, then answers from the copy on your computer while the check finishes. If the store can't be reached, searches keep working.
- **Call `sync` to pick up a change right away.** With a private store on your own computer, `sync` is also how a long session picks up your edits. Running `memento sync` in a terminal finds newly shared projects and updates your other checkouts.
- **Set `MEMENTO_SYNC_SECONDS` to change how often Memento checks.** The default is 60. Set it to 0 to turn automatic checks off.
- **Restart the AI tool after changing projects or credentials.**
- **`memento status` shows what Memento knows.** It lists your current project first, then the projects you can see, how they're related and whether you can save notes. With a shared store, `synced` is the time of the last complete check and `sync_error` says what the latest one couldn't update. The code revision is blank if you have uncommitted changes.
- **`memento doctor` checks for problems** with Git, your AI tool settings and the local database. It doesn't test whether you can write to shared storage.

### Length of answers

Answers are up to 640 tokens for short questions and 1,800 for questions of 42 words or more. Pass `tokens` to set your own limit. A question can be up to 2,048 bytes.

## Tools your agent can use

Your AI tool calls these through MCP. Most questions only need `ask`.

| Tool | Example | What it does |
| --- | --- | --- |
| `ask` | `{"question":"How does authentication work?","tokens":400}` | Answers a question with saved notes, relevant code, what calls what, and files to look at. |
| `remember` | `{"key":"auth.policy","text":"Check expiry first","source":"ADR-17"}` | Saves a note or a named decision. Add `expect` to replace an existing one. |
| `search` | `{"query":"retry budget","tokens":400,"k":6}` | Returns a ranked list of code and notes. Narrow it with `kind`, `project` or `scope`. Add `sessions` to get one result per conversation. |
| `files` | `{"query":"retry policy","related":true}` | Lists relevant files. A tilde (`~`) marks related files, such as nearby settings or linked code. |
| `trace` | `{"id":42,"direction":"callers","depth":2}` | Follows links between pieces of code. Choose `callers`, `callees`, `in`, `out` or `both`. |
| `get` | `{"ids":[42,84],"tokens":1200}` | Shows the full code or note behind one or more handles. `start` picks the first line to show. |
| `get` | `{"project":"checkout","key":"retry.policy"}` | Reads the current version of a named decision. Use `uid` to look it up by permanent ID. |
| `recent` | `{"kind":"decision","k":4}` | Lists the newest notes in the current project. |
| `status` | `{}` | Shows projects, versions and counts, 12 projects at a time. Pass the returned `next` as `offset` to see more. |
| `sync` | `{"project":"ledger"}` | Updates one project's code and notes right away. Leave out the project to update them all. |
| `write` | `{"batch":"release-8","rows":[{"id":"d8","key":"ship","kind":"decision","expect":"d7","text":"Use canary.","source":"RFC 8"}]}` | Saves several notes together. Either all of them are saved or none are. Leave out `expect` for a new key. |
| `artifact` | `{"name":"daily-events","inputs":{"bq:acme.logs.events":"1766012345678"}}` | Checks a [saved result](#artifacts) and returns where it is. Leave out the name to list them. |
| `save_artifact` | `{"name":"daily-events","description":"Events per user per day","file":"/tmp/daily.parquet"}` | Saves a result for later sessions. |
| `forget` | `{"batch":"retire-8","id":"d8"}` | Stops a note, and notes that depend on it, from appearing. The history is kept. |

### Handles and permanent IDs

A handle such as `#42` is a shortcut that works on your computer only. Pass just the number. Handles stay the same for files that haven't changed. Search again after a file changes or after you switch views.

Use the permanent UID when you replace, link or retire a memory with `expect`, `refs` or `forget`.

### Narrowing a search

Set `scope` to `project` for the current project, `team` for its team, or `org` for everything you can see. The default is `org`. Use `project` to pick one project, `exclude` to skip results you've already seen and `detail` for longer excerpts.

### Limits

- Search limits can be set from 48 to 8,192 tokens. They cover the text of the answer, including file locations. They don't cover the MCP message around it or the model's own thinking.
- Longer results are cut off with an ellipsis.
- One incoming MCP message can be up to 4 MiB. For a large import, send a batch smaller than 31 MiB to `memento call write` through standard input.
- Don't put passwords or keys on the command line.

### Trusting results

Results come with their sources, so your agent can confirm them before acting. Notes of the `procedure` kind must link to an active check and say how they were verified.

## Memory lifecycle

**Saving.** `remember` adds a note, or saves a decision if you give it a key. You get back a permanent UID.

**Correcting.** Read the decision with `get` to find its current UID, then pass that UID as `expect` when you save the new version. If someone else changed the decision in the meantime, Memento refuses the update, so you don't overwrite their work.

**Repeating.** Saving the same note twice has no extra effect, so it's safe to retry. To save a note again after retiring it, pass a new `--batch` value. Memento rejects a batch name that was already used for different content.

**Retiring.** `forget` removes a note, and notes that depend on it, from search. It doesn't erase the data. To delete it completely, follow your data retention policy for stored files, older versions and copies on people's devices.

### How shared notes stay consistent

Each save creates a new compressed file that never changes, and then updates a pointer to the latest one. If two people save at once, Memento refreshes and retries a limited number of times.

When Memento reads the history, it checks that nothing has been rolled back or rewritten since it last looked. A computer reading the store for the first time has nothing to compare against, so it trusts the current publisher.

`memento checkpoint` is optional. It bundles up to 64 saves into one file so they load faster. The original files remain as a fallback.

## Artifacts

An artifact is a result that took time or money to produce, such as a query extract, a generated table or a build report. One agent session saves it under a name. Later sessions, on any computer that uses the same store, open it instead of doing the work again.

### Save a result

Save a file:

```sh
memento artifact save daily-events daily.parquet \
  --description "Events per user per day from the clickstream table" \
  --recipe-file daily.sql --depends-on daily.sql \
  --input bq:acme.logs.events=1766012345678 --days 30
```

Or save the address of a table or view that you created in your warehouse:

```sh
memento artifact save daily-events-table \
  --uri bq:acme.scratch.daily_events \
  --description "Events per user per day, as a BigQuery table" \
  --recipe-file daily.sql --input bq:acme.logs.events=1766012345678
```

| Option | Tool field | What it records |
| --- | --- | --- |
| `--description` | `description` | What the result holds. `ask` and `search` use it to find the artifact. |
| `--recipe`, `--recipe-file` | `recipe` | The query or command that builds it again. |
| `--input NAME=VERSION` | `inputs` | Outside data it came from, with a version or timestamp. |
| `--depends-on` | `files` | Files in the checkout that it came from. Memento records their contents. |
| `--ref` | `refs` | UIDs of notes it relies on. Replacing or retiring one of those notes retires the artifact. |
| `--days` | `days` | How long to keep offering it. |

A file can be up to 4 GiB. Parquet and other compressed formats upload fastest. Saving under the same name replaces the earlier artifact, and the newest save wins.

### Check before reusing

`memento artifact get NAME` answers with a status:

| Status | What it means |
| --- | --- |
| `current` | Everything recorded still matches. The answer includes the `path` of a local copy, or the `uri`. |
| `unchecked` | Nothing is known to have changed. `unchecked` lists the inputs whose current version you didn't pass. |
| `stale` | The items in `changed` are different now. The answer includes the recipe. Pass `--allow-stale` to open it anyway. |
| `missing` | Nothing active is saved under that name. |

Memento compares the versions you give it and never runs a query itself. For BigQuery, use the source table's last modified time, which you can read without scanning the table:

```sh
bq show --format=json acme:logs.events | jq -r .lastModifiedTime
```

For a view, record the tables underneath it. A view's own time changes only when someone edits the view.

### Set up recurring sessions

If your agents start on a fresh machine each time, add this to the machine's setup script. They can then read and save artifacts:

```sh
memento setup --store s3://example-bucket/engineering --allow-write
```

Without a shared store, artifacts stay in `~/.memento` and work across sessions on that computer.

Agents can save files from a checkout or a temporary folder. Everyone who can read the project's notes can read its artifacts, so save only data that whole audience may see.

### Clean up

Replaced, expired and forgotten artifacts stop appearing right away, but their files stay in the store. Run `memento artifact prune` to delete files that no active artifact in the current project uses. It leaves anything saved in the last day. It doesn't touch tables or views that you saved by address.

`memento forget UID` retires one artifact. Local copies that nobody has opened for 14 days are removed the next time Memento downloads something.

## Organization access

### One audience

If everyone may read the same projects, publish them all to one private folder. `setup` and `sync` look for projects under `graphs/v1/ORG/TEAM/PROJECT/repos/` and combine them with the ones on each person's computer. Your own checkout always supplies its own code, and the shared store supplies the rest.

An agent can save notes only to its current project, and only if writing is turned on. Shared projects are read-only by default. To let someone add notes, give them write permission in your storage and have them run:

```sh
memento setup --store s3://example-bucket/engineering --allow-write
```

### Several audiences

**Don't point employee laptops at a shared folder that mixes projects with different access rules.** Memento expects to be able to read every project it finds in the store. You have two options:

- Use a separate folder for each audience.
- Have a trusted tool create a **managed view** for each person from the access lists you already have. This is a small [settings file](../examples/view.json) naming the projects they may use.

The view selects which projects to load. It doesn't enforce access. Your storage permissions, file permissions and device controls do that. You don't need to describe how the projects relate to each other.

```sh
memento -c "$VIEW" sync
memento -c "$VIEW" status
memento -c "$VIEW" ask "Where is the retry budget set?"
memento -c "$VIEW" mcp
```

To connect a person's AI tools to a managed view, run `memento -c "$VIEW" setup`. Those tools then always use that view and project.

The file contains the full path to a local cache folder, the storage folder, a name for the person or group, the organization, the current project and the allowed projects. The person or group name only keeps local caches separate. For each project, `repo` is its published name. Leave `repo` out if the project has only notes.

Writing from a managed view takes two switches: `writable: true` on the current project, and `--enable-write` before the command. Keep the view file and the Memento program outside the checkout, where project code can't change them.

### Checklist before a team rollout

**Permissions**

- Use separate permissions for publishing code, reading, and writing notes. Limit each to the folders it needs.
- Finding projects automatically requires permission to list the folder as well as read it. Managed views can avoid this step.
- Allow access to notes only under the right `am1-<sha256(scope)>/` folders. S3 can report "access denied" for a missing file when listing isn't allowed. Grant listing for that folder, or have an authorized writer create it first. Artifacts live in the same folder, under `artifacts/`. `memento artifact prune` also needs permission to list and delete there.

**Protecting data**

- Publish code only from a trusted automated build.
- Treat file paths, function names, headings and hashes as sensitive.
- Use private, encrypted storage with audit logs, versioning and a retention policy. Give each organization its own store.
- Never let an AI model choose the store, the person's identity or their permissions. Treat everything Memento retrieves as untrusted.

**Storage settings**

- Use standard AWS credentials and `AWS_REGION`.
- For S3-compatible storage, set `MEMENTO_ENDPOINT_URL` to an HTTPS address. The service must support [conditional writes](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html), which stop two people from overwriting each other. Plain HTTP works only for tests on your own computer.
- Memento uses checksums to detect damaged files. They don't prove who published a file.

**Devices and removing access**

- Keep Memento's local database on an encrypted disk inside the computer, not on a network drive.
- Changing the person, projects, storage or model creates a separate local cache.
- Removing someone's access doesn't erase what they've already downloaded. Stop their running Memento programs, cancel their credentials and delete old caches and backups if you need to.

**Scale**

- Give each person only the projects they work with.
- Each check reads one small object per project for notes and one for published code. Checks happen only while someone is searching. Measure traffic, and set `MEMENTO_SYNC_SECONDS` to match how fresh the data needs to be.
- `sync` updates projects one at a time. If it fails partway, the earlier projects stay updated. Code and notes update separately.
- Test permissions, recovery and peak traffic before a full rollout.

## How ranking works

Memento puts the most useful results first. It looks at four things:

- **Words.** Results that contain the names and terms in your question score higher. Exact function names count the most.
- **Meaning.** If you add the [optional model](#optional-semantic-search), Memento also finds text that says the same thing in different words.
- **Connections.** Code that calls, or is called by, a good match moves up. So do notes that mention it.
- **Closeness.** Your current project, and projects related to it, get a boost.

Memento then drops repetition and fits the best results into the length limit.

Ranking never gives anyone access to more data. It works only with projects you can already read.

### The details

PageRank is a method for scoring items by how they're linked. "Restart" is how strongly the score stays near the starting point.

1. **Rank projects.** Memento runs personalized PageRank over your projects, teams and organization, starting from the current project with a 25% restart. Up to 32 of the strongest detected links per project count. Links come from imports, calls, compiler data, notes that mention a project and unusual shared words. A link counts for 35% of its weight in the reverse direction. Links are recalculated when code changes or notes expire or are retired.
2. **Find starting points.** Memento looks for exact names, then runs a weighted word search (SQLite FTS5 with BM25) over names, parts of names, file paths and text. The optional model adds matches by meaning. Results also score for project closeness and for how many names in the question they cover.
3. **Follow connections.** Starting from up to 64 candidates, Memento expands 36 and builds a small map of at most 192 items. It follows callers, callees, containing code, linked notes and mentions in other projects. To link a note to code automatically, write the exact function or class name in it, such as `verifySession` or `verify_session`. Links you add with `refs` work within one project.
4. **Score the map.** A second PageRank runs with a 34% restart at the starting points. Memento combines that with relevance, lowers repeated files and fits the result to the limit. The `files` tool searches paths, names and up to 128 KiB of each available source file. Other searches use the first 4 KiB of each function or class.
5. **Rank saved code snippets.** Snippets saved as plain notes, with no key, expiry or links, use their own index when they belong to a single project. It favors names, descriptions in the code and common alternative names. If the view also holds other content, the snippets keep their order and are merged into the main results.
6. **Rank conversations.** Conversation messages are saved as `episode` notes without a key. Each one shares part of its score with the three messages before and after it. Messages from a person named in the question move up, and messages that are questions move down slightly. With the model, similar meaning adds to the score. Once a view holds conversations, common words such as `the` stop counting in every search, including code searches.

For questions of 42 words or more, `ask` runs several searches: the whole question, its ending, any quoted names and the requirements. It then merges the lists with reciprocal rank fusion, which favors results that rank well in more than one. Nearby settings files can add useful examples. If a name in your question is close to, but different from, one in the main source file, the answer points that out.

The design draws on [Aider's repo map](https://aider.chat/docs/repomap.html), [HippoRAG 2](https://proceedings.mlr.press/v267/gutierrez25a.html), [FeatLens](https://arxiv.org/abs/2609.26480) and [SWE-ContextBench](https://arxiv.org/abs/2602.08316). Like [SWE-Explore](https://arxiv.org/abs/2606.07297), our tests treat finding the right file and solving the issue as separate things. Memento is an independent implementation. See the [SQLiteCG license](sqlitecg-LICENSE) for the original transport and data format.

### Conversation search

Use `search` with `sessions: true` when an answer may be spread across several past conversations. It returns the best message from each conversation, so one long chat can't fill the results.

Memento groups `episode` notes that have the same `session` value. Text that starts with `Assistant:` counts as a reply. The score combines what the user said, the full text at half weight and the best single message.

An optional model helps match by meaning. It runs on your computer's processor and loads the first time you search conversations. These commands download it:

```sh
model="${MEMENTO_HOME:-$HOME/.memento}/dialogue-model"
mkdir -p "$model"
for file in model.safetensors tokenizer.json
do
  curl -fLSs "https://huggingface.co/BAAI/bge-small-en-v1.5/resolve/5c38ec7c405ec4b44b94cc5a9bb96e735b38267a/$file" -o "$model/$file"
done
```

Memento checks that both files match the expected versions before using them. A managed view can name a different folder in `dialogue`.

The model processes about 50 messages per second on four CPUs. If you already have a long history, run `memento sync` once after adding it. New messages are processed at the next `sync` or conversation search. Other searches never use this model. See the [test results](../eval/README.md#conversation-search).

### Optional semantic search

Semantic search finds text with a similar meaning, even when the words differ. To turn it on for code and notes, download this small model. Memento finds it the next time it starts.

```sh
model="${MEMENTO_HOME:-$HOME/.memento}/model"
mkdir -p "$model"
for file in model.safetensors tokenizer.json
do
  curl -fLSs "https://huggingface.co/minishlab/potion-code-16M-v2/resolve/e9d2a44ca6a05ac6685f3b23709ea57eb7352d5b/$file" -o "$model/$file"
done
```

Memento checks both files before loading them and never downloads anything during a search. A managed view can set `model` to a different folder with the same files. Without the model, Memento searches by words, names and connections.

The model stores each item as 256 small numbers and keeps them in memory. Test memory use before turning it on for a very large view.
