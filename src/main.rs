mod engine;
mod index;
mod mcp;
mod memory;
mod model;
mod rank;
mod scip;
mod snapshot;
mod snippets;
mod store;
use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use engine::Engine;
use std::{
    fs,
    io::{self, Read},
    path::PathBuf,
};

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Trusted principal-specific view. Never select a config from MCP input.
    #[arg(long, short)]
    config: PathBuf,
    /// Also requires writable=true for the active project in the view.
    #[arg(long)]
    enable_write: bool,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Create a private single-project view and local store beside a new config.
    Init {
        project: String,
        #[arg(long, default_value = "local")]
        organization: String,
        #[arg(long, default_value = "local")]
        team: String,
        #[arg(long, default_value = "local")]
        principal: String,
        #[arg(long)]
        writable: bool,
    },
    /// Start an offline-first JSON-RPC stdio MCP server.
    Serve,
    /// Refresh published graphs and Memento history.
    Sync {
        project: Option<String>,
    },
    /// Build from supported git-tracked files. Publication omits source unless explicitly included.
    Index {
        project: String,
        root: PathBuf,
        #[arg(long)]
        publish: bool,
        #[arg(long, requires = "publish")]
        include_source: bool,
        /// Optional SCIP protobuf generated against this exact checkout.
        #[arg(long)]
        scip: Vec<PathBuf>,
        /// Bootstrap a fresh CI builder from the current native feed, if present.
        #[arg(long, requires = "publish")]
        resume: bool,
    },
    /// Import a local SQLiteCG .db including its committed WAL.
    Import {
        project: String,
        database: PathBuf,
    },
    /// Run an MCP tool directly. Supply a JSON argument object via stdin or the last argument.
    Call {
        tool: String,
        arguments: Option<String>,
    },
    /// Pack immutable memory history to accelerate cold restores.
    Checkpoint,
    Stats,
}
fn main() -> Result<()> {
    let args = Args::parse();
    if let Command::Init {
        project,
        organization,
        team,
        principal,
        writable,
    } = &args.command
    {
        let path = std::path::absolute(&args.config)?;
        let root = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("missing config parent"))?;
        store::private(root)?;
        let cfg = engine::Config {
            organization: organization.clone(),
            principal: principal.clone(),
            active: project.clone(),
            cache: root.join("cache"),
            objects: root.join("objects").to_string_lossy().into_owned(),
            model: None,
            projects: vec![engine::Project {
                id: project.clone(),
                team: team.clone(),
                scope: None,
                graph_store: None,
                repo: None,
                depends_on: vec![],
                writable: *writable,
            }],
        };
        cfg.validate()?;
        let mut out = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer_pretty(&mut out, &cfg)?;
        out.as_file().sync_all()?;
        out.persist_noclobber(&path)?;
        println!("{}", path.display());
        return Ok(());
    }
    let mut engine = Engine::open(&args.config, args.enable_write)?;
    let out = match args.command {
        Command::Init { .. } => unreachable!(),
        Command::Serve => return mcp::serve(engine),
        Command::Sync { project } => engine.sync(project.as_deref())?,
        Command::Checkpoint => {
            let p = engine.cfg.project(&engine.cfg.active)?.clone();
            engine.checkpoint(&p)?
        }
        Command::Stats => engine.stats()?,
        Command::Call { tool, arguments } => {
            let data = match arguments {
                Some(v) => v,
                None => {
                    let mut s = String::new();
                    io::stdin().take(32 << 20).read_to_string(&mut s)?;
                    ensure!(s.len() < 32 << 20, "input too large");
                    s
                }
            };
            println!("{}", engine.call(&tool, serde_json::from_str(&data)?)?);
            return Ok(());
        }
        Command::Index {
            project,
            root,
            publish,
            include_source,
            scip,
            resume,
        } => {
            let p = engine.cfg.project(&project)?.clone();
            engine.index(
                &p,
                &root,
                publish,
                !publish || include_source,
                &scip,
                resume,
            )?
        }
        Command::Import { project, database } => {
            let p = engine.cfg.project(&project)?.clone();
            ensure!(
                fs::metadata(&database)?.is_file(),
                "expected a SQLiteCG file"
            );
            engine.import(&p, &database, "direct-import", None)?
        }
    };
    println!("{out}");
    Ok(())
}
