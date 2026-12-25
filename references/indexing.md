# Sharing code with your team

[Start here](../README.md) · [Access and memory](graph.md) · [Indexer evaluation](../eval/README.md#update-speed-and-code-links)

To let teammates search a project, publish its index to storage you all can reach. The usual way is an automated build, also called CI, that runs whenever the code changes. This guide shows how to set that up, what gets shared and how Memento reads code.

## Publish a project

Each project needs one build job. In that job:

1. Get a fixed version of the Memento source code and build it once with `cargo install --locked --path .`.
2. Check out the exact version of the project you want to publish.
3. Provide AWS credentials limited to this task, `AWS_REGION` and the address of a private storage folder.
4. Run Memento from the project folder:

```sh
export MEMENTO_STORE=s3://example-bucket/engineering
memento ci --team foundation
```

Memento takes the organization and project names from Git. To set them yourself, add `--org acme --project identity`. If you don't name a team, it uses the organization name. This example would be stored under `graphs/v1/acme/foundation/identity`.

**Keep the build safe and in order:**

- Don't let untrusted pull requests use the publishing credentials.
- Run one publishing job at a time for each project, so an older version can't replace a newer one.
- Don't change the code while Memento is reading it.
- Keep the Memento program and its data folder outside the project folder.

## Use shared projects

On each person's computer, run this once in a project from the same organization:

```sh
memento setup --store s3://example-bucket/engineering
```

After that, `memento sync` finds new projects and fetches updates. `memento status` shows which versions you have and how the projects are related.

To try this without cloud storage, use a full folder path on your computer in place of the `s3://` address.

## What gets shared

By default, Memento publishes a description of the code without the full source. Add `--include-source` only if everyone who can read the store may see all the code.

**The description can still reveal sensitive details.** It includes names, file paths, headings, function signatures and how parts of the code connect. A function signature can contain values written directly in the code. Check which files Git tracks, and choose the audience with that in mind.

Memento skips symbolic links, files over 2 MiB, files that aren't plain UTF-8 text and common build or third-party folders. For some settings and documentation files, only the setting names or headings are searchable.

On your own computer, Memento keeps the source of supported files so it can show more detail.

## Automatic index selection

Memento picks the best way to read each file, so there's nothing to configure.

- **Supported languages:** Rust, Python, Go, C, C++, Java, JavaScript/JSX and TypeScript/TSX. Memento finds functions, classes and the calls between them, using parsers called Tree-sitter grammars.
- **Other supported text files:** Memento reads their outline.
- **Empty projects:** You can save notes before adding any code.

There are limits for unusual files. Memento follows nested code up to 256 levels deep and records up to 8,192 calls for each function, class or file.

### Add compiler data for more accurate links

A parser can see that code calls something named `verify`. A compiler knows exactly which `verify` it means. If your build can save that information as a SCIP file, a common format for code links, Memento uses it automatically. It looks for `index.scip` in the main project folder and for any `.scip/*.scip` files.

This also lets Memento follow definitions and uses in languages without a built-in parser, such as C#, Kotlin, Swift and Scala. Those uses are linked to the whole file.

For a TypeScript project with a trusted copy of `scip-typescript` installed:

```sh
mkdir -p .scip
scip-typescript index --cwd "$PWD" --output "$PWD/.scip/typescript.scip" --no-progress-bar
memento ci --team foundation
```

Memento only reads SCIP files. It never runs your build or installs anything to create them.

- Use `--scip PATH` if the file is somewhere else.
- Create SCIP files from the same version of the code you're publishing. Memento rejects damaged files, unsafe paths and source text that doesn't match. If the SCIP file doesn't include the source text, Memento may not notice that it's out of date.
- If you have several SCIP files, each one must cover different source files. Together they can be up to 256 MiB.
- If you remove a SCIP file, its links disappear from the index.

### How sure is each link?

Every link shows where it came from.

| Label | What it means |
| --- | --- |
| `scip` | The compiler data identifies the exact target. For calls, Memento also checks that the code has a call at that spot. Reads, writes, imports and other references are kept separate. |
| `inferred` | Memento matched the call by name, and only one good match exists in the projects you can see. If several match equally well, it leaves the call unlinked. |
| `contains` | One piece of code sits inside another, such as a method inside a class. |

`trace` shows up to three places in the code for each link, as `[origin project:path:line:column]`. Line and column numbers start at one, and columns count UTF-8 bytes.

A link is only as good as the data behind it. Use compiler data from matching package versions and the same build settings. Some calls are decided only while a program runs, and those need a separate check.

<details><summary>How Memento reads SCIP positions</summary>

The reader accepts compact and typed ranges. It converts UTF-8, UTF-16 and UTF-32 positions, and assumes UTF-16 when the encoding isn't given. IDs that are local to one file aren't matched across files. When compiler data covers a spot in the code, Memento doesn't also guess by name there, even if the target is outside your projects.

</details>

## Design

Memento keeps updates fast by redoing only the work that a change affects. Every fact it stores belongs to one file. When that file changes, Memento replaces its facts and leaves the rest alone.

This idea comes from [Glean](https://glean.software/docs/implementation/incrementality/), which also inspired how Memento separates [names, definitions and uses](https://github.com/facebookincubator/Glean/blob/f4523c7db1a23059fceedf1d0cfc4dcdcaf6d6da/glean/schema/source/scip.angle). Memento's version is smaller. Facts have a single owner, and ordinary SQLite tables replace Glean's query engine. The [SCIP format](https://github.com/scip-code/scip/blob/main/scip.proto) is an optional way to bring in data from other tools.

### What happens when you publish

1. **Find what changed.** Memento checks every tracked file and calculates a fingerprint from its contents, the Memento version, your source setting and any compiler data. Files with the same fingerprint are reused. Changed files are read in parallel, 64 at a time. Even when nothing changed, Memento still has to scan the project.
2. **Update a private working copy.** All changes go into a [working database](../src/native.sql) in one step, so a failure can't leave it half updated. Adding a function doesn't change the identity of the ones around it. Moving or renaming code, or reordering functions with the same name, can.
3. **Update the search database.** Memento replaces only the entries for changed files. Other handles and all notes stay the same. It then [works out which names were affected](../src/affected.sql) and [reconnects the links](../src/resolve.sql), since a call in an unchanged file may now lead somewhere new. Links only reach projects you can read. In ranking, links from compiler data count 1.4 times as much as other links of the same kind.
4. **Upload the difference.** Memento compresses the changed parts and uploads those, or a fresh full copy when the changes add up. If someone else published in the meantime, the upload is refused. Run the job again from the current approved version. If nothing changed, nothing is uploaded.
5. **Reuse earlier work.** A build machine that keeps its files continues from its last run. A new machine checks the published index and starts from that, so the storage folder must be one that only trusted publishers can change. The first publish, a change to the source setting or a new data format means starting over.

A computer using a shared project for the first time still downloads the full index. One index can be up to 512 MiB uncompressed. Split larger repositories into several projects.

### Reading the publish report

When it finishes, `memento ci` shows how many files it read, reused and deleted, how much changed and how much compiler data it used. `edges` counts links stored in the index. `occurrences` counts every place a name is used, including ones Memento couldn't match. The two numbers measure different things, so they won't agree.

If several teams will share projects, read [organization access](graph.md#organization-access) next.
