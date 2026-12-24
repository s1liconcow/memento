use crate::{
    bert::{Bert, EMBEDDER, JUDGE},
    model::Model,
    store::{self, label, sha},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub team: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub graph_store: Option<String>,
    #[serde(default)]
    pub writable: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub organization: String,
    pub principal: String,
    pub active: String,
    pub projects: Vec<Project>,
    pub objects: String,
    pub cache: PathBuf,
    #[serde(default)]
    pub model: Option<PathBuf>,
    /// The optional model for conversation search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<PathBuf>,
    /// The optional model that rereads the best conversations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge: Option<PathBuf>,
}
impl Config {
    pub fn project(&self, id: &str) -> Result<&Project> {
        self.projects
            .iter()
            .find(|p| p.id == id)
            .context("project outside authorized view")
    }
    pub fn scope(&self, p: &Project) -> String {
        p.scope
            .clone()
            .unwrap_or_else(|| format!("{}/{}/{}", self.organization, p.team, p.id))
    }
    pub fn graph_uri(&self, p: &Project) -> String {
        p.graph_store.clone().unwrap_or_else(|| {
            format!(
                "{}/graphs/v1/{}/{}/{}",
                self.objects.trim_end_matches('/'),
                self.organization,
                p.team,
                p.id
            )
        })
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            label(&self.organization) && label(&self.principal) && self.cache.is_absolute(),
            "invalid org, principal or cache"
        );
        let mut ids = HashSet::new();
        let mut scopes = HashSet::new();
        for p in &self.projects {
            ensure!(
                label(&p.id) && label(&p.team) && ids.insert(&p.id),
                "invalid or duplicate project"
            );
            let scope = self.scope(p);
            ensure!(
                !scope.trim().is_empty()
                    && scope.chars().count() <= 256
                    && !scope.contains('\0')
                    && scopes.insert(scope),
                "invalid or shared memory scope"
            );
            if let Some(r) = &p.repo {
                ensure!(
                    r.len() <= 80 && r.split('/').all(label),
                    "invalid repository id"
                );
            }
        }
        self.project(&self.active)?;
        Ok(())
    }
}

pub struct Engine {
    pub cfg: Config,
    pub dir: PathBuf,
    pub roots: std::collections::BTreeMap<String, PathBuf>,
    pub db: Connection,
    pub model: Option<Model>,
    pub dialogue: Option<Bert>,
    pub judge: Option<Bert>,
    pub sessions: std::cell::RefCell<crate::sessions::Sessions>,
    pub priors: HashMap<String, f64>,
    pub write: bool,
    pub links: crate::related::Links,
    pub rank_stamp: Option<(u64, i64)>,
    pub rank_expiry: i64,
    pub snippets: std::cell::RefCell<crate::snippets::Snippets>,
    pub fts_cache: std::cell::RefCell<crate::rank::FtsCache>,
}
impl Engine {
    pub fn open(path: &Path, enable_write: bool) -> Result<Self> {
        let cfg: Config = serde_json::from_slice(&fs::read(path)?)?;
        Self::with_config(cfg, enable_write)
    }
    pub fn with_config(mut cfg: Config, enable_write: bool) -> Result<Self> {
        cfg.validate()?;
        cfg.projects.sort_by(|a, b| a.id.cmp(&b.id));
        let write = cfg.project(&cfg.active)?.writable && enable_write;
        // A different principal, membership, endpoint or model gets a distinct local projection.
        let endpoints = [
            "MEMENTO_ENDPOINT_URL",
            "AWS_ENDPOINT_URL_S3",
            "AWS_ENDPOINT_URL",
            "AWS_ENDPOINT",
        ]
        .map(|k| std::env::var(k).ok());
        let mut partition = cfg.clone();
        partition.active.clear();
        // These only add to a projection, and each accepts one published model.
        (partition.dialogue, partition.judge) = (None, None);
        cfg.projects.sort_by_key(|p| p.id != cfg.active);
        let key = sha(serde_json::to_vec(&("memento-3", &partition, endpoints))?);
        let dir = cfg.cache.join(key);
        store::private(&dir)?;
        let db = Connection::open(dir.join("graph.sqlite"))?;
        db.busy_timeout(Duration::from_secs(30))?;
        let version: i64 = db.query_row("pragma user_version", [], |r| r.get(0))?;
        ensure!(matches!(version, 0 | 3), "unsupported cache version");
        db.execute_batch(include_str!("schema.sql"))?;
        if version == 0 {
            let tx = db.unchecked_transaction()?;
            for project in &cfg.projects {
                tx.prepare_cached("INSERT OR IGNORE INTO project_names VALUES(?,?)")?
                    .execute(params![
                        project.id.to_ascii_lowercase().replace('_', "-"),
                        project.id
                    ])?;
            }
            tx.execute_batch("PRAGMA user_version=3")?;
            tx.commit()?;
        }
        db.set_prepared_statement_cache_capacity(64);
        let priors = crate::rank::project_rank(&cfg, &Default::default());
        let model = cfg.model.as_ref().map(|d| Model::load(d)).transpose()?;
        let dialogue = cfg
            .dialogue
            .as_ref()
            .map(|d| Bert::load(d, &EMBEDDER))
            .transpose()?;
        let judge = cfg
            .judge
            .as_ref()
            .map(|d| Bert::load(d, &JUDGE))
            .transpose()?;
        Ok(Self {
            cfg,
            db,
            dir,
            model,
            dialogue,
            judge,
            sessions: Default::default(),
            priors,
            roots: Default::default(),
            links: Default::default(),
            rank_stamp: None,
            rank_expiry: 0,
            write,
            snippets: Default::default(),
            fts_cache: Default::default(),
        })
    }
}
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn split(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prior = ' ';
    let mut iter = s.chars().peekable();
    while let Some(c) = iter.next() {
        if !c.is_alphanumeric() {
            out.push(' ');
        } else {
            if c.is_uppercase()
                && (prior.is_lowercase()
                    || prior.is_numeric()
                    || prior.is_uppercase() && iter.peek().is_some_and(|n| n.is_lowercase()))
            {
                out.push(' ');
            }
            out.extend(c.to_lowercase());
        }
        prior = c;
    }
    out
}
pub fn truncate(s: &str, n: usize) -> &str {
    &s[..s.floor_char_boundary(n.min(s.len()))]
}
/// Insert many documents, then add them to the full-text index in one statement.
/// A row trigger makes SQLite open a savepoint per document, and every savepoint
/// flushes the index to disk. The trigger is back before the caller commits, and
/// a rollback restores it, so other processes never see it missing.
pub fn bulk<T>(tx: &Connection, insert: impl FnOnce() -> Result<T>) -> Result<T> {
    let trigger: String = tx
        .prepare_cached("SELECT sql FROM sqlite_schema WHERE name='doc_added'")?
        .query_row([], |r| r.get(0))?;
    tx.execute_batch("DROP TRIGGER doc_added")?;
    let result = insert()?;
    index_pending(tx)?;
    tx.execute_batch(&trigger)?;
    Ok(result)
}
/// Document IDs only increase, so unindexed documents follow the last indexed one.
pub fn index_pending(tx: &Connection) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO ft(rowid,name,hints,path,body) SELECT id,name,hints,path,body FROM docs
         WHERE id>(SELECT coalesce(max(id),0) FROM ft_docsize) ORDER BY id",
    )?
    .execute([])?;
    Ok(())
}
pub struct Doc<'a> {
    pub project: &'a str,
    pub mem: bool,
    pub uid: &'a str,
    pub kind: &'a str,
    pub name: &'a str,
    pub path: &'a str,
    pub lo: i64,
    pub hi: i64,
    pub body: &'a str,
    pub meta: Option<String>,
    pub expires: Option<i64>,
}
impl Doc<'_> {
    pub fn insert(&self, c: &Connection, model: Option<&Model>) -> Result<i64> {
        let hints = split(&format!("{} {}", self.name, self.path));
        let vec = model
            .map(|m| {
                if self.mem && self.kind == "code" {
                    let (_, symbol) = crate::snippets::fields(self.body);
                    let body = truncate(self.body, 4096);
                    return m.embed(&format!("{} {}", split(symbol), body));
                }
                m.embed(&format!(
                    "{} {} {}",
                    self.name,
                    hints,
                    truncate(self.body, 768)
                ))
            })
            .transpose()?;
        let id=c.prepare_cached("INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints,meta,expires,vec) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)")?
            .insert(params![self.project,self.mem,self.uid,self.kind,self.name,self.path,self.lo,self.hi,self.body,hints,self.meta,self.expires,vec])?;
        if self.mem {
            if self.kind != "code" {
                let mut topics = c.prepare_cached("INSERT OR IGNORE INTO topic VALUES(?,?)")?;
                for word in self
                    .body
                    .split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '_'))
                    .filter(|s| (4..=80).contains(&s.len()) && s.chars().all(|c| !c.is_numeric()))
                    .take(64)
                {
                    let term = word.to_ascii_lowercase().replace('_', "-");
                    if !matches!(
                        term.as_str(),
                        "from"
                            | "with"
                            | "that"
                            | "this"
                            | "have"
                            | "using"
                            | "only"
                            | "when"
                            | "should"
                            | "into"
                            | "after"
                            | "before"
                            | "project"
                            | "team"
                            | "service"
                            | "code"
                            | "test"
                            | "memory"
                            | "were"
                            | "also"
                            | "need"
                            | "must"
                            | "will"
                            | "about"
                    ) {
                        topics.execute(params![id, term])?;
                    }
                }
            }
            let mut add = c.prepare_cached("INSERT OR IGNORE INTO mentions VALUES(?,?)")?;
            for word in self
                .body
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .filter(|s| {
                    (4..=128).contains(&s.len())
                        && (s.contains('_') || s.chars().any(char::is_uppercase))
                })
                .take(128)
            {
                add.execute(params![id, word])?;
            }
        }
        Ok(id)
    }
}
