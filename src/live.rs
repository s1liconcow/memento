//! Keeps a view of a shared store current without an explicit sync. A search that
//! finds the last check too old starts one on another thread and gives it a moment
//! to finish. A slow or unreachable store never holds up a search for longer.
use crate::{
    engine::{Config, Engine, Project},
    model::Model,
    snapshot,
    store::{Store, file_sha, sha},
};
use anyhow::{Result, bail};
use rayon::prelude::*;
use rusqlite::OptionalExtension;
use std::{
    collections::BTreeMap,
    env,
    fs::File,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel},
    time::{Duration, Instant, UNIX_EPOCH},
};

/// The longest that a search waits for a check.
const WAIT: Duration = Duration::from_secs(2);
const EVERY: u64 = 60;

enum Event {
    Reachable,
    Done(Option<String>),
}
pub struct Live {
    every: Duration,
    /// A command that exits after its answer would cut a long download short every
    /// time, so it waits for the end of any check whose store responds.
    command: bool,
    started: Option<Instant>,
    running: Option<Receiver<Event>>,
    error: Option<String>,
}
struct Job {
    cfg: Config,
    roots: BTreeMap<String, PathBuf>,
    model: Option<Model>,
    every: Duration,
    command: bool,
}

fn stamp(dir: &Path) -> PathBuf {
    dir.join("synced")
}
/// Processes that share a cache also share its checks.
fn fresh(dir: &Path, every: Duration) -> bool {
    stamp(dir)
        .metadata()
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < every))
}
/// The private store on this computer has no other writers to hear from.
fn shared(objects: &str) -> bool {
    objects.starts_with("s3://")
        || crate::workspace::home().is_ok_and(|h| Path::new(objects) != h.join("objects"))
}

impl Engine {
    /// Turn automatic checks on if this view uses a shared store.
    pub fn go_live(&mut self, command: bool) {
        let every = env::var("MEMENTO_SYNC_SECONDS")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(EVERY);
        if every > 0 && shared(&self.cfg.objects) {
            self.live = Some(Live {
                every: Duration::from_secs(every),
                command,
                started: None,
                running: None,
                error: None,
            });
        }
    }
    /// Record that the whole view was just brought up to date.
    pub fn mark_synced(&mut self) -> Result<()> {
        File::create(stamp(&self.dir))?.set_modified(std::time::SystemTime::now())?;
        if let Some(live) = &mut self.live {
            live.error = None;
        }
        Ok(())
    }
    /// When the view was last brought up to date, and what went wrong since.
    pub fn synced(&self) -> Option<(Option<u64>, Option<&str>)> {
        let live = self.live.as_ref()?;
        let at = stamp(&self.dir).metadata().and_then(|m| m.modified()).ok();
        let at = at.and_then(|t| Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs()));
        Some((at, live.error.as_deref()))
    }
    /// Check the shared store if the last check is too old.
    pub fn freshen(&mut self) {
        let Some(live) = &mut self.live else { return };
        if let Some(events) = &live.running {
            loop {
                match events.try_recv() {
                    Ok(Event::Reachable) => continue,
                    Ok(Event::Done(error)) => live.error = error,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => live.error = Some(STOPPED.into()),
                }
                break;
            }
            live.running = None;
        }
        if live.started.is_some_and(|t| t.elapsed() < live.every) || fresh(&self.dir, live.every) {
            return;
        }
        live.started = Some(Instant::now());
        let job = Job {
            cfg: self.cfg.clone(),
            roots: self.roots.clone(),
            model: self.model.as_ref().map(Model::share),
            every: live.every,
            command: live.command,
        };
        let (send, events) = channel();
        std::thread::spawn(move || {
            let error = job.run(&send).err().map(|e| e.to_string());
            send.send(Event::Done(error)).ok();
        });
        let end = Instant::now() + WAIT;
        let mut event = events.recv_timeout(WAIT);
        while let Ok(Event::Reachable) = event {
            event = if live.command {
                events.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                events.recv_timeout(end.saturating_duration_since(Instant::now()))
            };
        }
        match event {
            Ok(Event::Done(error)) => live.error = error,
            Err(RecvTimeoutError::Disconnected) => live.error = Some(STOPPED.into()),
            _ => live.running = Some(events),
        }
    }

    /// Projects whose published code is newer than the local copy, and how many
    /// could not be checked. Code indexed or imported here since then is kept.
    fn outdated(&self) -> Result<(Vec<Project>, usize)> {
        let mut known = vec![];
        for p in &self.cfg.projects {
            if p.repo.is_some() && !self.roots.contains_key(&p.id) {
                let local: Option<(String, Option<String>)> = self
                    .db
                    .prepare_cached("SELECT digest,revision FROM graphs WHERE project=?")?
                    .query_row([&p.id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                known.push((p, local));
            }
        }
        let (cfg, dir) = (&self.cfg, &self.dir);
        let check = || -> Vec<Result<Option<Project>>> {
            known
                .into_par_iter()
                .map(|(p, local)| {
                    let store = Store::open(&cfg.graph_uri(p))?;
                    let repo = p.repo.as_deref().unwrap_or_default();
                    let remote = snapshot::peek(&store, repo)?;
                    let newer = match local {
                        None => true,
                        Some(local) if local.0 == remote.0 => local.1 != remote.1,
                        Some(_) => {
                            let pulled = dir.join(format!("{}.snapshot", p.id));
                            pulled.is_file() && file_sha(&pulled)? != remote.0
                        }
                    };
                    Ok(newer.then(|| p.clone()))
                })
                .collect()
        };
        let results = match crate::memory::pool(&self.cfg.objects)? {
            Some(pool) => pool.install(check),
            None => check(),
        };
        let failed = results.iter().filter(|r| r.is_err()).count();
        Ok((results.into_iter().flatten().flatten().collect(), failed))
    }
}
const STOPPED: &str = "the last check stopped unexpectedly";

impl Job {
    /// Errors reach the agent through `status`, so they carry no storage details.
    fn run(self, events: &Sender<Event>) -> Result<()> {
        let mut engine = Engine::with_model(self.cfg, false, self.model)?;
        engine.roots = self.roots;
        let lock = File::options()
            .create(true)
            .append(true)
            .open(engine.dir.join("sync.lock"))?;
        lock.lock()?;
        if fresh(&engine.dir, self.every) {
            return Ok(());
        }
        let active = engine.cfg.project(&engine.cfg.active)?.clone();
        if self.command {
            let head = format!("am1-{}/HEAD", sha(engine.cfg.scope(&active)));
            if let Err(e) = Store::open(&engine.cfg.objects).and_then(|s| s.get(&head, 4096))
                && !matches!(
                    e.downcast_ref(),
                    Some(object_store::Error::PermissionDenied { .. })
                )
            {
                bail!("the shared store could not be reached");
            }
            events.send(Event::Reachable).ok();
        }
        let mut problems = vec![];
        let mut behind = engine.cfg.projects.clone();
        // A project that another process updated meanwhile is current on the second try.
        for _ in 0..2 {
            if let Ok(current) = engine.catch_up_all(&behind) {
                behind.retain(|p| !current.contains_key(&p.id));
            }
            if behind.is_empty() {
                break;
            }
        }
        if !behind.is_empty() {
            problems.push(format!("notes of {} projects", behind.len()));
        }
        // Commands that need the current checkout have just read it.
        if !self.command
            && let Some(root) = engine.roots.get(&active.id).cloned()
            && crate::workspace::scip(&root)
                .and_then(|scip| engine.index(&active, &root, false, true, &scip, false))
                .is_err()
        {
            problems.push("the current checkout".into());
        }
        let (outdated, mut failed) = engine.outdated()?;
        for p in outdated {
            failed += engine.pull(&p).is_err() as usize;
        }
        if failed > 0 {
            problems.push(format!("published code of {failed} projects"));
        }
        if !problems.is_empty() {
            bail!("could not update {}", problems.join(", "));
        }
        engine.mark_synced()
    }
}
