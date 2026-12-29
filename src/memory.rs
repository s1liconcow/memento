//! Memento am1 protocol. The only commit point is a conditional HEAD update.
use crate::{
    engine::{Doc, Engine, Project, bulk, index_pending, now},
    model::Model,
    store::{Store, hash_ok, sha},
};
use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom, Write},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
const MAX: usize = 32 * 1024 * 1024;
const KINDS: [&str; 8] = [
    "episode",
    "fact",
    "decision",
    "preference",
    "goal",
    "procedure",
    "check",
    "code",
];
fn canonical(mut v: Value) -> Result<Vec<u8>> {
    v.sort_all_objects();
    Ok(serde_json::to_vec(&v)?)
}
fn short(s: &str, limit: usize) -> Result<&str> {
    ensure!(
        !s.trim().is_empty() && !s.contains('\0') && s.chars().count() <= limit,
        "invalid text (limit {limit} characters)"
    );
    Ok(s)
}
fn opt<'a>(v: &'a Value, k: &str, limit: usize) -> Result<Option<&'a str>> {
    if v[k].is_null() {
        Ok(None)
    } else {
        Ok(Some(short(
            v[k].as_str().context("expected string")?,
            limit,
        )?))
    }
}
fn uid(r: &Value, bid: &str, i: usize) -> Result<String> {
    if let Some(id) = r.get("id") {
        return Ok(short(id.as_str().context("invalid id")?, 256)?.to_string());
    }
    Ok(sha(serde_json::to_vec(&json!([bid, i]))?))
}
#[derive(Deserialize)]
struct Head {
    v: u8,
    scope: String,
    block: String,
    seq: i64,
}
#[derive(Deserialize)]
struct Block {
    v: u8,
    scope: String,
    bid: String,
    digest: String,
    parent: String,
    seq: i64,
    at: i64,
    rows: Vec<Value>,
}
/// Returns the verified block and its size before compression.
fn decode(packed: &[u8], h: &str, s: i64, scope: &str) -> Result<(Block, usize)> {
    ensure!(sha(packed) == h, "corrupt memory block");
    let mut raw = Vec::new();
    let mut z = ZlibDecoder::new(packed);
    z.by_ref().take((MAX - 1023) as u64).read_to_end(&mut raw)?;
    ensure!(
        raw.len() <= MAX - 1024 && z.total_in() as usize == packed.len(),
        "bad block size"
    );
    let b: Block = serde_json::from_slice(&raw)?;
    ensure!(
        b.v == 1
            && b.seq == s
            && b.scope == scope
            && b.digest == sha(canonical(json!(b.rows))?)
            && (if s == 1 {
                b.parent.is_empty()
            } else {
                hash_ok(&b.parent)
            }),
        "invalid memory chain"
    );
    Ok((b, raw.len()))
}
fn retire(c: &Connection, project: &str, uid: &str) -> Result<()> {
    // A bulk insert may not have indexed the target yet, and the index can only
    // remove a document it holds.
    index_pending(c)?;
    // Materialize the entire closure before ON DELETE CASCADE removes edges.
    c.prepare_cached(
        "WITH RECURSIVE dead(id) AS (
        SELECT id FROM docs WHERE project=? AND mem=1 AND uid=?
        UNION SELECT src FROM edges JOIN dead ON edges.dst=dead.id WHERE relation='evidence'
    ) DELETE FROM docs WHERE id IN (SELECT id FROM dead)",
    )?
    .execute([project, uid])?;
    Ok(())
}
/// Below this many rows, indexing each one costs less than changing the schema twice.
const BULK: usize = 16;

fn apply(c: &Connection, m: Option<&Model>, p: &str, b: &Block, hash: &str) -> Result<()> {
    short(&b.bid, 256)?;
    ensure!((1..=10_000).contains(&b.rows.len()), "invalid batch length");
    c.execute(
        "INSERT INTO batches VALUES(?,?,?,?,?)",
        params![p, b.bid, b.digest, b.seq, hash],
    )?;
    for (i, r) in b.rows.iter().enumerate() {
        let fields = r.as_object().context("expected record")?;
        if fields.len() == 1 && fields.contains_key("forget") {
            let id = opt(r, "forget", 256)?.context("invalid id")?;
            ensure!(
                c.query_row(
                    "SELECT 1 FROM seen WHERE project=? AND uid=?",
                    [p, id],
                    |_| Ok(())
                )
                .optional()?
                .is_some(),
                "unknown id"
            );
            retire(c, p, id)?;
            continue;
        }
        ensure!(
            fields.keys().all(|f| matches!(
                f.as_str(),
                "id" | "kind"
                    | "key"
                    | "text"
                    | "session"
                    | "source"
                    | "at"
                    | "expires"
                    | "refs"
                    | "verification"
                    | "expect"
            )),
            "unexpected field"
        );
        let id = uid(r, &b.bid, i)?;
        let kind = fields
            .get("kind")
            .map_or(Some("episode"), Value::as_str)
            .context("invalid kind")?;
        ensure!(KINDS.contains(&kind), "unknown memory kind");
        let text = opt(r, "text", 65536)?.context("text required")?;
        let key = opt(r, "key", 256)?;
        if let Some(key) = key {
            let old: Option<(String, Option<i64>)> = c
                .prepare_cached(
                    "SELECT uid,expires FROM docs WHERE project=? AND mem=1 AND name=?",
                )?
                .query_row([p, key], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let expected = old
                .as_ref()
                .filter(|(_, exp)| exp.is_none_or(|e| e > b.at))
                .map(|(id, _)| id.as_str());
            ensure!(
                expected == opt(r, "expect", 256)?,
                "key changed, read it and set expect to the current uid"
            );
            if let Some((old, _)) = old {
                retire(c, p, &old)?
            }
        } else {
            ensure!(
                !fields.contains_key("expect") && matches!(kind, "episode" | "check" | "code"),
                "key required"
            )
        }
        let mut expires = if r["expires"].is_null() {
            None
        } else {
            let expiry = r["expires"].as_i64().context("invalid expiry")?;
            ensure!(expiry > b.at && expiry < 1 << 62, "invalid expiry");
            Some(expiry)
        };
        let mut checked = false;
        let mut parents = Vec::new();
        if let Some(refs) = fields.get("refs") {
            let refs = refs.as_array().context("refs must be a list")?;
            ensure!(refs.len() <= 128, "too many references");
            for item in refs {
                let parent = short(item.as_str().context("invalid reference")?, 256)?;
                let (n,k,until):(i64,String,Option<i64>)=c.prepare_cached("SELECT id,kind,expires FROM docs WHERE project=? AND mem=1 AND uid=? AND (expires IS NULL OR expires>?)")?
                    .query_row(params![p,parent,b.at],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).context("inactive reference")?;
                checked |= k == "check";
                if let Some(until) = until {
                    expires = Some(expires.unwrap_or(until).min(until))
                }
                parents.push(n);
            }
        }
        for field in ["session", "source", "verification"] {
            if fields.contains_key(field) {
                opt(r, field, 1024)?.context("invalid metadata")?;
            }
        }
        ensure!(
            kind != "procedure" || checked && fields.contains_key("verification"),
            "procedure needs a check ref and verification"
        );
        let at = fields
            .get("at")
            .map_or(Some(b.at), Value::as_i64)
            .context("invalid timestamp")?;
        ensure!((0..1 << 62).contains(&at), "invalid timestamp");
        c.prepare_cached("INSERT INTO seen VALUES(?,?)")?
            .execute([p, &id])?;
        let mut meta = r.clone();
        let fields = meta.as_object_mut().unwrap();
        for field in ["text", "expect", "id", "source", "kind", "key"] {
            fields.remove(field);
        }
        meta["at"] = json!(at);
        if let Some(until) = expires {
            meta["expires"] = json!(until);
        }
        let n = Doc {
            project: p,
            mem: true,
            uid: &id,
            kind,
            name: key.unwrap_or(""),
            path: r["source"].as_str().unwrap_or(""),
            lo: 0,
            hi: 0,
            body: text,
            meta: Some(meta.to_string()),
            expires,
        }
        .insert(c, m)?;
        for parent in parents {
            c.prepare_cached("INSERT INTO edges VALUES(?,?,'evidence')")?
                .execute([n, parent])?;
        }
    }
    c.execute(
        "INSERT OR REPLACE INTO revisions VALUES(?,?,?)",
        params![p, b.seq, hash],
    )?;
    Ok(())
}
struct Log<'a> {
    store: Store,
    project: &'a str,
    scope: String,
    prefix: String,
}
impl Log<'_> {
    // A pack is a performance hint, never an alternate commit authority. A partial
    // or damaged pack falls back to normal verified block GETs.
    fn frames(&self, hash: &str, seq: i64, limit: usize) -> Result<Vec<Vec<u8>>> {
        let Some(o) = self
            .store
            .get(&format!("{}/packs/{hash}", self.prefix), MAX)?
        else {
            return Ok(vec![]);
        };
        let mut bytes = o.bytes.strip_prefix(b"AMP1").context("pack header")?;
        let mut h = hash.to_owned();
        let mut frames = vec![];
        for i in 0..limit {
            let (header, tail) = bytes.split_at_checked(4).context("short header")?;
            let size = u32::from_be_bytes(header.try_into()?) as usize;
            let (packed, rest) = tail.split_at_checked(size).context("short frame")?;
            let (b, _) = decode(packed, &h, seq - i as i64, &self.scope)?;
            h = b.parent;
            frames.push(packed.to_vec());
            bytes = rest;
        }
        Ok(frames)
    }

    fn local(&self, c: &Connection) -> Result<(String, i64)> {
        Ok(
            c.prepare_cached("SELECT head,seq FROM revisions WHERE project=?")?
                .query_row([self.project], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
                .unwrap_or_default(),
        )
    }

    /// Read and verify every block committed after `local`.
    fn fetch(&self, local: (String, i64), held: &AtomicUsize) -> Result<History> {
        let Some(o) = self.store.get(&format!("{}/HEAD", self.prefix), 4096)? else {
            ensure!(local.1 == 0, "memory HEAD disappeared");
            return Ok(History::default());
        };
        let head: Head = serde_json::from_slice(&o.bytes)?;
        ensure!(
            head.v == 1 && head.scope == sha(&self.scope) && hash_ok(&head.block) && head.seq > 0,
            "bad memory HEAD"
        );
        let mut h = head.block.clone();
        let mut s = head.seq;
        let mut history = History {
            head: head.block,
            seq: head.seq,
            tag: Some(o.tag),
            ..Default::default()
        };
        if s > local.1 {
            let mut work = tempfile::spooled_tempfile(SPOOL);
            while s > local.1 {
                let limit = ((s - 1) % 64 + 1).min(s - local.1) as usize;
                let mut frames = if limit >= 16 && (s == head.seq || s % 64 == 0) {
                    self.frames(&h, s, limit).unwrap_or_default()
                } else {
                    Vec::new()
                };
                if frames.is_empty() {
                    frames.push(
                        self.store
                            .get(&format!("{}/blocks/{h}", self.prefix), MAX)?
                            .context("missing memory block")?
                            .bytes,
                    );
                }
                for packed in frames {
                    let (mut block, size) = decode(&packed, &h, s, &self.scope)?;
                    history.rows += block.rows.len();
                    let parent = std::mem::take(&mut block.parent);
                    // Keep small histories decoded. Spool the rest to bound memory.
                    let body = if held.fetch_add(size, Ordering::Relaxed) + size <= HELD {
                        Body::Ready(block)
                    } else {
                        let start = work.stream_position()?;
                        work.write_all(&packed)?;
                        Body::Spooled(start, packed.len())
                    };
                    history.blocks.push((h, s, body));
                    h = parent;
                    s -= 1;
                }
            }
            ensure!((h, s) == local, "memory history diverged");
            history.work = Some(work);
        } else {
            ensure!((h, s) == local, "memory history rolled back");
        }
        Ok(history)
    }

    fn replay(&self, c: &Connection, m: Option<&Model>, history: &mut History) -> Result<()> {
        for (h, s, body) in std::mem::take(&mut history.blocks).into_iter().rev() {
            let block = match body {
                Body::Ready(block) => block,
                Body::Spooled(start, size) => {
                    let work = history.work.as_mut().context("missing spool")?;
                    work.seek(SeekFrom::Start(start))?;
                    let mut packed = vec![0; size];
                    work.read_exact(&mut packed)?;
                    decode(&packed, &h, s, &self.scope)?.0
                }
            };
            apply(c, m, self.project, &block, &h)?;
        }
        Ok(())
    }

    fn tip(&self, c: &Connection, m: Option<&Model>) -> Result<History> {
        let mut history = self.fetch(self.local(c)?, &AtomicUsize::new(0))?;
        if history.rows < BULK {
            self.replay(c, m, &mut history)?;
        } else {
            bulk(c, || self.replay(c, m, &mut history))?;
        }
        Ok(history)
    }
}
/// Decoded bytes that the histories of one transaction may keep in memory. Parsed rows
/// take several times as much.
const HELD: usize = 1 << 20;
/// Compressed bytes of one history that stay in memory before a file takes them.
const SPOOL: usize = 1 << 18;
enum Body {
    Ready(Block),
    Spooled(u64, usize),
}
/// Verified blocks between a local revision and a remote HEAD, newest first.
#[derive(Default)]
struct History {
    head: String,
    seq: i64,
    tag: Option<String>,
    rows: usize,
    blocks: Vec<(String, i64, Body)>,
    work: Option<tempfile::SpooledTempFile>,
}
/// Requests to a remote store mostly wait. Local reads share the usual threads.
pub fn pool(objects: &str) -> Result<Option<rayon::ThreadPool>> {
    Ok(if objects.starts_with("s3://") {
        Some(rayon::ThreadPoolBuilder::new().num_threads(16).build()?)
    } else {
        None
    })
}
/// Projects that share a transaction when a view catches up.
const GROUP: usize = 64;

impl Engine {
    /// Coalesce Memento-compatible groups for cold S3 readers, without changing HEAD.
    pub fn checkpoint(&mut self, p: &Project) -> Result<Value> {
        ensure!(
            self.write && p.id == self.cfg.active,
            "checkpoint requires write access"
        );
        self.memory(p, None)?;
        let scope = self.cfg.scope(p);
        let prefix = format!("am1-{}", sha(&scope));
        let store = Store::open(&self.cfg.objects)?;
        let mut rows = self
            .db
            .prepare("SELECT seq,block FROM batches WHERE project=? ORDER BY seq DESC")?;
        let frames = rows
            .query_map([&p.id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut packs = 0;
        let mut skipped = 0;
        let mut remaining = frames.as_slice();
        while let Some((seq, h)) = remaining.first() {
            let count = ((*seq - 1) % 64 + 1) as usize;
            let (group, rest) = remaining
                .split_at_checked(count)
                .context("invalid local batch history")?;
            remaining = rest;
            if count < 16 {
                continue;
            }
            let name = format!("{prefix}/packs/{h}");
            if store.get(&name, MAX)?.is_some() {
                continue;
            }
            let mut data = b"AMP1".to_vec();
            for (s, key) in group {
                let bytes = store
                    .get(&format!("{prefix}/blocks/{key}"), MAX)?
                    .context("missing memory block")?
                    .bytes;
                decode(&bytes, key, *s, &scope)?;
                if data.len() + 4 + bytes.len() > MAX {
                    data.clear();
                    skipped += 1;
                    break;
                }
                data.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                data.extend_from_slice(&bytes);
            }
            if !data.is_empty() {
                store.immutable(&name, &data)?;
                packs += 1;
            }
        }
        Ok(json!({"created":packs,"oversize":skipped}))
    }

    fn log<'a>(&self, p: &'a Project) -> Result<Log<'a>> {
        let scope = self.cfg.scope(p);
        Ok(Log {
            store: Store::open(&self.cfg.objects)?,
            project: &p.id,
            prefix: format!("am1-{}", sha(&scope)),
            scope,
        })
    }

    /// Catch up many projects with parallel reads and one commit per group.
    /// Returns the revision of every project that is now current. A group that fails
    /// or races another process is rolled back and left out, so that `memory` can
    /// handle each of its projects and report the error.
    pub fn catch_up(&mut self, projects: &[Project]) -> Result<HashMap<String, i64>> {
        // Below this many local projects, one at a time is as fast.
        if projects.len() < 4 && !self.cfg.objects.starts_with("s3://") {
            return Ok(HashMap::new());
        }
        self.catch_up_all(projects)
    }
    /// Unlike `memory`, this never holds a transaction open while it waits for the store.
    pub fn catch_up_all(&mut self, projects: &[Project]) -> Result<HashMap<String, i64>> {
        let mut current = HashMap::new();
        let pool = pool(&self.cfg.objects)?;
        for group in projects.chunks(GROUP) {
            let logs = group
                .iter()
                .map(|p| {
                    let log = self.log(p)?;
                    let local = log.local(&self.db)?;
                    Ok((log, local))
                })
                .collect::<Result<Vec<_>>>()?;
            let held = AtomicUsize::new(0);
            let fetch = || -> Vec<_> {
                logs.into_par_iter()
                    .map(|(log, local)| {
                        let history = log.fetch(local.clone(), &held).ok()?;
                        Some((log, local, history))
                    })
                    .collect()
            };
            let fetched = match &pool {
                Some(pool) => pool.install(fetch),
                None => fetch(),
            };
            let (mut behind, ready): (Vec<_>, Vec<_>) = fetched
                .into_iter()
                .flatten()
                .partition(|(_, _, history)| !history.blocks.is_empty());
            let revision =
                |(log, _, history): &(Log, _, History)| (log.project.to_owned(), history.seq);
            current.extend(ready.iter().map(revision));
            if behind.is_empty() {
                continue;
            }
            let model = self.model.as_ref();
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let replay = || -> Result<()> {
                for (log, local, history) in &mut behind {
                    ensure!(log.local(&tx)? == *local, "another process caught up");
                    log.replay(&tx, model, history)?;
                }
                Ok(())
            };
            if bulk(&tx, replay).is_ok() {
                tx.commit()?;
                current.extend(behind.iter().map(revision));
            }
        }
        Ok(current)
    }

    pub fn memory(&mut self, p: &Project, change: Option<(&str, &[Value])>) -> Result<Value> {
        let log = self.log(p)?;
        let model = self.model.as_ref();
        for attempt in 0..8 {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let History {
                head: parent,
                seq,
                tag,
                ..
            } = log.tip(&tx, model)?;
            let Some((bid, rows)) = change else {
                tx.commit()?;
                return Ok(json!({"project":p.id,"revision":seq}));
            };
            ensure!(self.write && self.cfg.active == p.id, "writes disabled");
            short(bid, 256)?;
            let ids: Vec<_> = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| r.get("forget").is_none())
                .map(|(i, r)| uid(r, bid, i))
                .collect::<Result<_>>()?;
            let digest = sha(canonical(json!(rows))?);
            let old: Option<(String, i64, String)> = tx
                .query_row(
                    "SELECT digest,seq,block FROM batches WHERE project=? AND bid=?",
                    [&p.id, bid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((prior, seq, h)) = old {
                ensure!(prior == digest, "batch id reused with different rows");
                tx.commit()?;
                return Ok(json!({"batch":bid,"ids":ids,"revision":seq,"block":h,"replay":true}));
            }
            let next = seq.checked_add(1).context("revision overflow")?;
            let raw = canonical(
                json!({"v":1,"scope":log.scope,"seq":next,"at":now(),"bid":bid,"digest":digest,"rows":rows,"parent":parent}),
            )?;
            ensure!(raw.len() <= MAX - 1024, "split batch below 31 MiB");
            let mut z = ZlibEncoder::new(Vec::new(), Compression::new(3));
            z.write_all(&raw)?;
            let packed = z.finish()?;
            ensure!(packed.len() <= MAX, "compressed batch too large");
            let h = sha(&packed);
            let block = serde_json::from_slice(&raw)?;
            let insert = || apply(&tx, model, &p.id, &block, &h);
            if rows.len() < BULK {
                insert()?;
            } else {
                bulk(&tx, insert)?;
            }
            log.store
                .immutable(&format!("{}/blocks/{h}", log.prefix), &packed)?;
            let head =
                serde_json::to_vec(&json!({"v":1,"scope":sha(&log.scope),"seq":next,"block":h}))?;
            if log
                .store
                .cas(&format!("{}/HEAD", log.prefix), &head, tag.as_deref())?
            {
                tx.commit()?;
                return Ok(json!({"batch":bid,"ids":ids,"revision":next,"block":h,"replay":false}));
            }
            drop(tx);
            std::thread::sleep(Duration::from_millis(5 << attempt));
        }
        bail!("concurrent writers, retry the unchanged batch")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Config;
    use std::fs;

    fn engine(root: &std::path::Path, cache: &str, active: &str, write: bool) -> Result<Engine> {
        let projects: Vec<_> = (0..5)
            .map(|i| json!({"id":format!("p{i}"),"team":"t","writable":true}))
            .collect();
        let cfg: Config = serde_json::from_value(json!({
            "organization":"o","principal":"u","active":active,"projects":projects,
            "cache":root.join(cache),"objects":root.join("objects")
        }))?;
        Engine::with_config(cfg, write)
    }
    fn matches(e: &Engine, word: &str) -> Result<i64> {
        Ok(e.db
            .query_row("SELECT count(*) FROM ft WHERE ft MATCH ?", [word], |r| {
                r.get(0)
            })?)
    }

    #[test]
    fn catch_up_restores_every_project_or_none_of_a_failed_group() -> Result<()> {
        let root = tempfile::tempdir()?;
        for i in 0..5 {
            let mut e = engine(root.path(), &format!("w{i}"), &format!("p{i}"), true)?;
            let p = e.cfg.projects[0].clone();
            let rows: Vec<_> = (0..20)
                .map(|n| json!({"id":format!("m{n}"),"text":format!("canary {n}")}))
                .collect();
            e.memory(&p, Some(("one", &rows)))?;
            e.memory(&p, Some(("two", &[json!({"forget":"m3"})])))?;
        }
        let mut e = engine(root.path(), "reader", "p0", false)?;
        let projects = e.cfg.projects.clone();
        let current = e.catch_up(&projects)?;
        assert_eq!(current.len(), 5);
        assert!(current.values().all(|&seq| seq == 2));
        assert_eq!(matches(&e, "canary")?, 95);
        assert_eq!(e.catch_up(&projects)?, current);

        // Damage one project. It is left for `memory` to report, and the rest restore.
        let scope = e.cfg.scope(projects.iter().find(|p| p.id == "p2").unwrap());
        let blocks = root
            .path()
            .join(format!("objects/am1-{}/blocks", sha(&scope)));
        for block in fs::read_dir(blocks)? {
            fs::write(block?.path(), b"damaged")?;
        }
        let mut e = engine(root.path(), "second", "p0", false)?;
        let current = e.catch_up(&projects)?;
        assert_eq!(current.len(), 4);
        assert!(!current.contains_key("p2"));
        assert_eq!(matches(&e, "canary")?, 76);
        let damaged = projects.iter().find(|p| p.id == "p2").unwrap();
        assert!(e.memory(damaged, None).is_err());
        Ok(())
    }

    #[test]
    fn bulk_batches_index_rows_that_the_same_batch_retires() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut e = engine(root.path(), "c", "p0", true)?;
        let p = e.cfg.projects[0].clone();
        let mut rows: Vec<_> = (0..20)
            .map(|n| json!({"id":format!("m{n}"),"text":format!("canary {n}")}))
            .collect();
        rows.push(json!({"id":"k1","kind":"fact","key":"color","text":"canary red"}));
        rows.push(
            json!({"id":"k2","kind":"fact","key":"color","text":"canary blue","expect":"k1"}),
        );
        rows.push(json!({"forget":"m5"}));
        e.memory(&p, Some(("one", &rows)))?;
        assert_eq!(
            (
                matches(&e, "canary")?,
                matches(&e, "red")?,
                matches(&e, "blue")?
            ),
            (20, 0, 1)
        );
        e.db.execute_batch("INSERT INTO ft(ft,rank) VALUES('integrity-check',1)")?;

        // A rejected batch leaves the trigger in place for the next small write.
        rows.iter_mut().for_each(|r| {
            if let Some(id) = r.get_mut("id") {
                *id = json!(format!("again-{}", id.as_str().unwrap()));
            }
        });
        assert!(e.memory(&p, Some(("two", &rows))).is_err());
        e.memory(
            &p,
            Some(("three", &[json!({"id":"last","text":"canary last"})])),
        )?;
        assert_eq!(matches(&e, "canary")?, 21);
        Ok(())
    }
}
