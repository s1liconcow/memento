mod artifact;
mod bert;
mod dialogue;
mod engine;
mod harness;
mod index;
mod live;
mod mcp;
mod memory;
mod model;
mod rank;
mod related;
mod scip;
mod sessions;
mod snapshot;
mod snippets;
mod store;
mod tokens;
mod vocab;
mod workspace;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use engine::Engine;
use serde_json::json;
use std::{
    env, fs,
    io::{self, Read},
    path::PathBuf,
};

#[derive(Parser)]
#[command(
    version,
    about,
    after_help = "Start inside a Git checkout with 'memento setup'. Then try 'memento ask \"How does authentication work?\"'."
)]
struct Args {
    /// Optional managed allowlist. Defaults to enrolled projects for this checkout.
    #[arg(long, short)]
    config: Option<PathBuf>,
    /// Override the local data directory.
    #[arg(long)]
    home: Option<PathBuf>,
    /// Permit memory writes for the active project of a writable managed view.
    #[arg(long)]
    enable_write: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Args)]
pub struct Setup {
    /// Shared S3 prefix or absolute directory. Defaults to private local storage.
    #[arg(long)]
    store: Option<String>,
    #[arg(long)]
    org: Option<String>,
    #[arg(long)]
    team: Option<String>,
    #[arg(long)]
    project: Option<String>,
    /// Allow agents to append memories to the active shared project.
    #[arg(long)]
    allow_write: bool,
}
#[derive(Subcommand)]
enum Command {
    /// Index this checkout and register Memento with installed coding agents.
    Setup(Setup),
    /// Ask about the codebase and project history. Returns cited local evidence.
    Ask {
        question: String,
        #[arg(long)]
        tokens: Option<usize>,
    },
    /// Store a project note or a keyed decision.
    Remember {
        text: String,
        #[arg(long)]
        key: Option<String>,
        #[arg(long)]
        expect: Option<String>,
        #[arg(long)]
        source: Option<String>,
        /// Idempotency key. Set a new value to deliberately repeat a retired note.
        #[arg(long)]
        batch: Option<String>,
    },
    /// Retire a memory and its dependents by UID.
    Forget { id: String },
    /// Run the MCP server over stdio.
    Mcp,
    /// Refresh the local checkout.
    Index {
        /// Managed project ID (defaults to the current checkout).
        project: Option<String>,
        root: Option<PathBuf>,
        /// Extra compiler index for non-standard paths.
        #[arg(long)]
        scip: Vec<PathBuf>,
    },
    /// Build the checkout and publish a resumable SQLite snapshot to S3.
    Ci {
        /// S3 URI or local directory. Alternatively set MEMENTO_STORE.
        #[arg(long)]
        store: Option<String>,
        #[arg(long)]
        org: Option<String>,
        #[arg(long)]
        team: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        root: Option<PathBuf>,
        /// Also publish full code bodies. Requires a source-authorized audience.
        #[arg(long)]
        include_source: bool,
        /// Extra compiler index for non-standard paths.
        #[arg(long)]
        scip: Vec<PathBuf>,
    },
    /// Refresh project membership, shared indexes and memories.
    Sync { project: Option<String> },
    /// Report counts, revisions and inferred project relationships.
    Status,
    /// Check harness registration and local database health.
    Doctor,
    /// Pack active project memory blocks to accelerate restores.
    Checkpoint,
    /// Reuse costly results, such as query extracts, across agent sessions.
    #[command(subcommand)]
    Artifact(Artifact),
    /// Read a SQLiteCG snapshot into a managed project.
    Import { project: String, database: PathBuf },
    /// Invoke a tool with JSON arguments from the command line or stdin.
    Call {
        tool: String,
        arguments: Option<String>,
    },
}
#[derive(Subcommand)]
enum Artifact {
    /// Save a file, or the address of a table or view, under a name.
    Save {
        name: String,
        file: Option<PathBuf>,
        /// What it holds and when to use it.
        #[arg(long, short)]
        description: String,
        /// Address of a result that is stored elsewhere, in place of a file.
        #[arg(long)]
        uri: Option<String>,
        /// Query or command that builds it.
        #[arg(long, conflicts_with = "recipe_file")]
        recipe: Option<String>,
        /// Read the recipe from a file.
        #[arg(long)]
        recipe_file: Option<PathBuf>,
        /// Outside data it was built from, as NAME=VERSION. Repeatable.
        #[arg(long = "input", value_parser = artifact::pair)]
        inputs: Vec<(String, String)>,
        /// Checkout file it was built from, relative to the project folder. Repeatable.
        #[arg(long = "depends-on")]
        files: Vec<String>,
        /// UID of a memory it relies on. Repeatable.
        #[arg(long = "ref")]
        refs: Vec<String>,
        /// Expire after this many days.
        #[arg(long)]
        days: Option<u32>,
    },
    /// Check an artifact and print where its local copy is.
    Get {
        name: String,
        #[arg(long)]
        project: Option<String>,
        /// Current version of an input, as NAME=VERSION. Repeatable.
        #[arg(long = "input", value_parser = artifact::pair)]
        inputs: Vec<(String, String)>,
        /// Fetch it even if something it was built from has changed.
        #[arg(long)]
        allow_stale: bool,
    },
    /// List a project's artifacts.
    List {
        #[arg(long)]
        project: Option<String>,
    },
    /// Delete stored files of replaced, expired and retired artifacts.
    Prune,
}
fn overlays(dir: &std::path::Path, extra: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let mut files = workspace::scip(dir)?;
    files.extend(extra);
    let mut files = files
        .iter()
        .map(fs::canonicalize)
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    files.dedup();
    Ok(files)
}
fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(path) = args.home {
        workspace::HOME.set(std::path::absolute(path)?).ok();
    }
    let config = args.config.as_deref();
    if let Command::Ci {
        store,
        org,
        team,
        project,
        root,
        include_source,
        scip,
    } = args.command
    {
        let root = root
            .map(Ok)
            .unwrap_or_else(workspace::root)?
            .canonicalize()?;
        let mut engine = if let Some(cfg) = config {
            ensure!(
                store.is_none() && org.is_none() && team.is_none(),
                "choose the destination in the managed view"
            );
            Engine::open(cfg, false)?
        } else {
            workspace::ci(
                &root,
                store
                    .or_else(|| env::var("MEMENTO_STORE").ok())
                    .context("provide --store s3://bucket/prefix or MEMENTO_STORE")?,
                org,
                team,
                project.clone(),
            )?
        };
        let p = engine
            .cfg
            .project(project.as_ref().unwrap_or(&engine.cfg.active))?
            .clone();
        let artifact = engine.index(
            &p,
            &root,
            true,
            include_source,
            &overlays(&root, scip)?,
            true,
        )?;
        println!("{artifact}");
        return Ok(());
    }
    let setup = if let Command::Setup(opts) = &args.command {
        Some(opts)
    } else {
        None
    };
    let discover = setup.is_some() || matches!(args.command, Command::Sync { .. });
    if matches!(args.command, Command::Doctor) && config.is_none() && workspace::root().is_err() {
        println!(
            "{}",
            json!({"version":env!("CARGO_PKG_VERSION"),"harnesses":harness::configure(false,None,false)?,"checkout":"Run memento setup inside a Git checkout"})
        );
        return Ok(());
    }
    let mut workspace = None;
    let mut engine = if let Some(path) = config {
        Engine::open(path, args.enable_write)?
    } else {
        let dir = workspace::root()?;
        if matches!(args.command, Command::Doctor)
            && !workspace::home()?.join("workspaces.json").exists()
        {
            println!(
                "{}",
                json!({"harnesses":harness::configure(false,None,false)?,"checkout":"Run memento setup"})
            );
            return Ok(());
        }
        let ws = workspace::Workspace::select(
            &dir,
            setup,
            discover,
            !matches!(
                args.command,
                Command::Mcp | Command::Doctor | Command::Status
            ),
        )?;
        let mut engine = Engine::with_config(ws.cfg.clone(), true)?;
        engine.roots = ws.locals.clone();
        workspace = Some(ws);
        engine
    };
    engine.go_live(!matches!(args.command, Command::Mcp));
    let active = engine.cfg.active.clone();
    if matches!(
        args.command,
        Command::Ask { .. } | Command::Remember { .. } | Command::Mcp
    ) && let Some(ws) = &workspace
    {
        ws.refresh(&mut engine, false)?;
    }
    let result = match args.command {
        Command::Ci { .. } => unreachable!(),
        Command::Setup(_) => {
            let indexed = if let Some(ws) = workspace {
                json!(ws.refresh(&mut engine, true)?)
            } else {
                engine.sync(None)?
            };
            let harnesses = harness::configure(true, config, engine.write)?;
            json!({"project":active,"harnesses":harnesses,"refreshed":indexed.as_array().map(Vec::len),"next":"memento ask \"How does authentication work?\""})
        }
        Command::Ask { question, tokens } => {
            println!(
                "{}",
                engine.call("ask", json!({"question":question,"tokens":tokens}))?
            );
            return Ok(());
        }
        Command::Remember {
            text,
            key,
            expect,
            source,
            batch,
        } => serde_json::from_str(&engine.call(
            "remember",
            json!({"text":text,"key":key,"source":source,"expect":expect,"batch":batch}),
        )?)?,
        Command::Forget { id } => serde_json::from_str(&engine.call("forget", json!({"id":id}))?)?,
        Command::Mcp => return mcp::serve(engine),
        Command::Sync { project } => {
            let synced = if let Some(ws) = workspace
                && project.is_none()
            {
                json!(ws.refresh(&mut engine, true)?)
            } else {
                engine.sync(project.as_deref())?
            };
            engine.embed_turns()?;
            synced
        }
        Command::Status => engine.stats()?,
        Command::Doctor => {
            let integrity: String = engine
                .db
                .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
            let fk: bool = engine.db.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |r| r.get(0),
            )?;
            let git = std::process::Command::new("git")
                .arg("--version")
                .output()
                .is_ok_and(|r| r.status.success());
            let active_count: i64 = engine.db.query_row(
                "SELECT count(*) FROM docs WHERE project=? AND mem=0",
                [&active],
                |r| r.get(0),
            )?;
            let settings = harness::configure(false, config, engine.write)?;
            let ok = integrity == "ok"
                && fk
                && git
                && settings.as_object().unwrap().values().all(|v| v == "ready");
            println!(
                "{}",
                json!({"ok":ok,"version":env!("CARGO_PKG_VERSION"),"git":git,"project":active,"nodes":active_count,"sqlite":integrity,"foreign_keys":fk,"harnesses":settings,"cache":engine.dir})
            );
            ensure!(ok, "review diagnostics above");
            return Ok(());
        }
        Command::Index {
            project,
            root,
            scip,
        } => {
            let p = engine
                .cfg
                .project(project.as_ref().unwrap_or(&active))?
                .clone();
            let dir = root
                .map(Ok)
                .unwrap_or_else(workspace::root)?
                .canonicalize()?;
            engine.index(&p, &dir, false, true, &overlays(&dir, scip)?, false)?
        }
        Command::Import { project, database } => {
            let p = engine.cfg.project(&project)?.clone();
            ensure!(database.is_file(), "expected a SQLite database");
            engine.import(&p, &database, "direct-import", None, false)?
        }
        Command::Checkpoint => {
            let p = engine.cfg.project(&active)?.clone();
            engine.checkpoint(&p)?
        }
        Command::Artifact(Artifact::Save {
            name,
            file,
            description,
            uri,
            recipe,
            recipe_file,
            inputs,
            files,
            refs,
            days,
        }) => {
            let recipe = match recipe_file {
                Some(path) => Some(fs::read_to_string(path)?),
                None => recipe,
            };
            engine.save_artifact(
                artifact::Save {
                    name,
                    description,
                    file,
                    uri,
                    recipe,
                    inputs: inputs.into_iter().collect(),
                    files,
                    refs,
                    days,
                },
                true,
            )?
        }
        Command::Artifact(Artifact::Get {
            name,
            project,
            inputs,
            allow_stale,
        }) => engine.artifact(artifact::Open {
            name: Some(name),
            project,
            inputs: inputs.into_iter().collect(),
            allow_stale,
        })?,
        Command::Artifact(Artifact::List { project }) => engine.artifact(artifact::Open {
            project,
            ..Default::default()
        })?,
        Command::Artifact(Artifact::Prune) => engine.prune_artifacts()?,
        Command::Call { tool, arguments } => {
            let data = if let Some(v) = arguments {
                v
            } else {
                let mut s = String::new();
                io::stdin().take(32 << 20).read_to_string(&mut s)?;
                ensure!(s.len() < 32 << 20, "input too large");
                s
            };
            println!("{}", engine.call(&tool, serde_json::from_str(&data)?)?);
            return Ok(());
        }
    };
    println!("{result}");
    Ok(())
}
