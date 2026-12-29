//! The only inputs granting access are a user's enrolled roots, a trusted
//! catalog prefix, or an administrator-issued view. Code cannot grant access.
use crate::{
    engine::{Config, Engine, Project},
    store::{self, Store, label},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default, Clone, Serialize, Deserialize)]
struct Registry {
    roots: BTreeMap<PathBuf, Entry>,
    feeds: BTreeMap<String, Vec<(String, String)>>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub org: String,
    pub id: String,
    pub team: String,
    pub store: String,
    pub write: bool,
}

pub static HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
pub fn home() -> Result<PathBuf> {
    if let Some(home) = HOME.get() {
        return Ok(home.clone());
    }
    let path = env::var_os("MEMENTO_HOME")
        .map(PathBuf::from)
        .unwrap_or(user_home()?.join(".memento"));
    Ok(std::path::absolute(path)?)
}
pub fn user_home() -> Result<PathBuf> {
    Ok(PathBuf::from(
        env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .context("no home directory")?,
    ))
}
fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
pub fn root() -> Result<PathBuf> {
    Ok(PathBuf::from(
        git(Path::new("."), &["rev-parse", "--show-toplevel"])
            .context("run from a Git checkout or pass --config")?,
    )
    .canonicalize()?)
}
fn slug(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_-.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .take(78)
        .collect()
}
impl Entry {
    pub fn detect(path: &Path, store: String, write: bool) -> Result<Self> {
        let remote = git(path, &["remote", "get-url", "origin"]).unwrap_or_default();
        let fallback = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("checkout needs a name")?;
        let (project, owner) = if remote.contains("://") || remote.contains('@') {
            let clean = remote.trim_end_matches('/').trim_end_matches(".git");
            let mut parts = clean.rsplit(['/', ':']);
            (
                parts.next().unwrap_or(fallback),
                parts.next().unwrap_or("local"),
            )
        } else {
            (fallback, "local")
        };
        let org_slug = env::var("MEMENTO_ORG").unwrap_or_else(|_| slug(owner));
        Ok(Self {
            team: env::var("MEMENTO_TEAM").unwrap_or_else(|_| org_slug.clone()),
            org: org_slug,
            id: env::var("MEMENTO_PROJECT").unwrap_or_else(|_| slug(project)),
            store,
            write,
        })
    }
    pub fn project(&self, local: bool) -> Project {
        Project {
            id: self.id.clone(),
            team: self.team.clone(),
            repo: (!local).then(|| self.id.clone()),
            writable: self.write,
            scope: None,
            graph_store: None,
        }
    }
}

fn make(entry: &Entry, projects: Vec<Project>, home: &Path) -> Config {
    let find = |name: &str| {
        let model = home.join(name);
        let found = ["model.safetensors", "tokenizer.json"].map(|file| model.join(file).is_file());
        (found == [true; 2]).then_some(model)
    };
    Config {
        organization: entry.org.clone(),
        active: entry.id.clone(),
        objects: entry.store.clone(),
        cache: home.join("cache"),
        principal: "local".into(),
        projects,
        model: find("model"),
        dialogue: find("dialogue-model"),
    }
}
pub fn ci(
    root: &Path,
    store: String,
    org: Option<String>,
    team: Option<String>,
    project: Option<String>,
) -> Result<Engine> {
    let mut job = Entry::detect(root, store, false)?;
    if let Some(o) = org {
        if team.is_none() && env::var_os("MEMENTO_TEAM").is_none() {
            job.team = o.clone();
        }
        job.org = o;
    }
    if let Some(t) = team {
        job.team = t;
    }
    if let Some(p) = project {
        job.id = p;
    }
    Engine::with_config(make(&job, vec![job.project(false)], &home()?), false)
}

pub struct Workspace {
    pub cfg: Config,
    pub locals: BTreeMap<String, PathBuf>,
}
impl Workspace {
    pub fn select(
        root: &Path,
        setup: Option<&crate::Setup>,
        discover: bool,
        allow_new: bool,
    ) -> Result<Self> {
        let home = home()?;
        store::private(&home)?;
        let path = home.join("workspaces.json");
        let lock = fs::File::options()
            .create(true)
            .append(true)
            .open(home.join("registry.lock"))?;
        lock.lock()?;
        let mut reg = if path.try_exists()? {
            serde_json::from_slice::<Registry>(&fs::read(&path)?)?
        } else {
            Registry::default()
        };
        let new = !reg.roots.contains_key(root);
        ensure!(
            !new || allow_new,
            "checkout not enrolled. Run memento setup in the project first"
        );
        let defaults = home.join("objects").to_string_lossy().into_owned();
        let mut chosen = if let Some(e) = reg.roots.get(root) {
            e.clone()
        } else {
            let store = setup
                .and_then(|s| s.store.clone())
                .or_else(|| env::var("MEMENTO_STORE").ok());
            let local = store.is_none();
            Entry::detect(root, store.unwrap_or(defaults), local)?
        };
        if let Some(opts) = setup {
            if let Some(o) = &opts.org {
                if opts.team.is_none()
                    && chosen.team == chosen.org
                    && env::var_os("MEMENTO_TEAM").is_none()
                {
                    chosen.team = o.clone()
                }
                chosen.org = o.clone()
            }
            if let Some(p) = &opts.project {
                chosen.id = p.clone()
            }
            if let Some(t) = &opts.team {
                chosen.team = t.clone()
            }
            if let Some(s) = opts
                .store
                .clone()
                .or_else(|| env::var("MEMENTO_STORE").ok())
                && s != chosen.store
            {
                chosen.store = s;
                chosen.write = false;
            }
            if opts.allow_write {
                chosen.write = true;
            }
        }
        ensure!(
            label(&chosen.id) && label(&chosen.org) && label(&chosen.team),
            "invalid project, team or org"
        );
        let key = store::sha(format!("{}\0{}", chosen.store, chosen.org));
        if discover || new {
            let listing = Store::open(&chosen.store)?.projects(&chosen.org)?;
            if setup.is_none_or(|s| s.team.is_none())
                && env::var_os("MEMENTO_TEAM").is_none()
                && let Some((team, _)) = listing.iter().find(|(_, p)| p == &chosen.id)
            {
                chosen.team = team.clone()
            }
            reg.feeds.insert(key.clone(), listing);
        }
        reg.roots.insert(root.to_owned(), chosen.clone());
        let mut locals = BTreeMap::new();
        let mut projects = BTreeMap::new();
        for (dir, e) in &reg.roots {
            if e.org != chosen.org || e.store != chosen.store || !dir.is_dir() {
                continue;
            }
            ensure!(
                locals.insert(e.id.clone(), dir.clone()).is_none(),
                "duplicate checkout id {}. Use setup --project UNIQUE_NAME",
                e.id
            );
            projects.insert(e.id.clone(), e.project(true));
        }
        for (team, id) in reg.feeds.get(&key).into_iter().flatten() {
            if let Some(p) = projects.get(id) {
                ensure!(&p.team == team, "conflicting teams for {id}");
                continue;
            }
            projects.insert(
                id.clone(),
                Project {
                    id: id.clone(),
                    team: team.clone(),
                    repo: Some(id.clone()),
                    scope: None,
                    graph_store: None,
                    writable: false,
                },
            );
        }
        let cfg = make(&chosen, projects.into_values().collect(), &home);
        cfg.validate()?;
        if new || discover || setup.is_some() {
            store::install(&path, &serde_json::to_vec_pretty(&reg)?)?;
        }
        Ok(Self { cfg, locals })
    }
    pub fn refresh(&self, engine: &mut Engine, all: bool) -> Result<Vec<serde_json::Value>> {
        let mut results = vec![];
        let current = if all {
            engine.catch_up(&self.cfg.projects)?
        } else {
            Default::default()
        };
        for p in &self.cfg.projects {
            let missing: bool = engine.db.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM graphs WHERE project=?)",
                [&p.id],
                |r| r.get(0),
            )?;
            if !all
                && !missing
                && p.id == self.cfg.active
                && let Some(dir) = self.locals.get(&p.id)
            {
                results.push(engine.index(p, dir, false, true, &scip(dir)?, false)?);
            }
            if all || missing {
                if let Some(dir) = self.locals.get(&p.id) {
                    results.push(engine.index(p, dir, false, true, &scip(dir)?, false)?);
                } else {
                    results.push(engine.pull(p)?)
                }
                if !current.contains_key(&p.id) {
                    engine.memory(p, None)?;
                }
            }
        }
        if all {
            engine.mark_synced()?;
        }
        Ok(results)
    }
}
pub fn scip(root: &Path) -> Result<Vec<PathBuf>> {
    let mut found = vec![];
    for path in [root.join("index.scip"), root.join(".scip")] {
        if !path.try_exists()? {
            continue;
        }
        let m = fs::symlink_metadata(&path)?;
        if m.is_symlink() {
            continue;
        }
        if m.is_file() && path.ends_with("index.scip") {
            found.push(path)
        } else if m.is_dir() && path.ends_with(".scip") {
            for file in fs::read_dir(&path)? {
                let file = file?;
                if file.file_type()?.is_file()
                    && file.path().extension().is_some_and(|s| s == "scip")
                {
                    found.push(file.path());
                }
            }
        }
    }
    if found.len() > 128 {
        bail!("too many SCIP files")
    }
    found.sort();
    Ok(found)
}
