//! Memento am1 protocol. The only commit point is a conditional HEAD update.
use crate::{
    engine::{Doc, Engine, Project, now},
    model::Model,
    store::{Store, hash_ok, sha},
};
use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{Read, Seek, SeekFrom, Write},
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
fn decode(packed: &[u8], h: &str, s: i64, scope: &str) -> Result<Block> {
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
    Ok(b)
}
fn retire(c: &Connection, project: &str, uid: &str) -> Result<()> {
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
            let b = decode(packed, &h, seq - i as i64, &self.scope)?;
            h = b.parent;
            frames.push(packed.to_vec());
            bytes = rest;
        }
        Ok(frames)
    }

    fn tip(&self, c: &Connection, m: Option<&Model>) -> Result<(String, i64, Option<String>)> {
        let local: (String, i64) = c
            .query_row(
                "SELECT head,seq FROM revisions WHERE project=?",
                [self.project],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_default();
        let Some(o) = self.store.get(&format!("{}/HEAD", self.prefix), 4096)? else {
            ensure!(local.1 == 0, "memory HEAD disappeared");
            return Ok((String::new(), 0, None));
        };
        let head: Head = serde_json::from_slice(&o.bytes)?;
        ensure!(
            head.v == 1 && head.scope == sha(&self.scope) && hash_ok(&head.block) && head.seq > 0,
            "bad memory HEAD"
        );
        let mut h = head.block.clone();
        let mut s = head.seq;
        if s > local.1 {
            let mut work = tempfile::spooled_tempfile(4 << 20);
            let mut pending = Vec::new();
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
                    let block = decode(&packed, &h, s, &self.scope)?;
                    pending.push((h, s, work.stream_position()?, packed.len()));
                    work.write_all(&packed)?;
                    h = block.parent;
                    s -= 1;
                }
            }
            ensure!((h, s) == local, "memory history diverged");
            for (h, s, offset, size) in pending.into_iter().rev() {
                work.seek(SeekFrom::Start(offset))?;
                let mut packed = vec![0; size];
                work.read_exact(&mut packed)?;
                apply(
                    c,
                    m,
                    self.project,
                    &decode(&packed, &h, s, &self.scope)?,
                    &h,
                )?;
            }
        } else {
            ensure!((h, s) == local, "memory history rolled back");
        }
        Ok((head.block, head.seq, Some(o.tag)))
    }
}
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

    pub fn memory(&mut self, p: &Project, change: Option<(&str, &[Value])>) -> Result<Value> {
        let scope = self.cfg.scope(p);
        let log = Log {
            store: Store::open(&self.cfg.objects)?,
            project: &p.id,
            prefix: format!("am1-{}", sha(&scope)),
            scope,
        };
        let model = self.model.as_ref();
        for attempt in 0..8 {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (parent, seq, tag) = log.tip(&tx, model)?;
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
            apply(&tx, model, &p.id, &serde_json::from_slice(&raw)?, &h)?;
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
