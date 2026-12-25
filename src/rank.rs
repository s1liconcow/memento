use crate::{
    dialogue::{SIMILAR, Turns},
    engine::{Config, Engine, now, split, truncate},
    snippets::is_stop,
    tokens,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, TransactionState, params, types::ValueRef};
use serde::Deserialize;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
};

type Graph = Vec<Vec<(usize, f64)>>;

/// Full-text matches that enter ranking.
pub const WINDOW: usize = 72;

/// Only the ordered, unrestricted window is reusable. Exact matches,
/// graph expansion, exclusions and the response budget are evaluated per call.
#[derive(Default)]
pub struct FtsCache {
    stamp: Option<(Version, Option<i64>)>,
    /// The view holds conversation turns.
    episodic: bool,
    entries: VecDeque<(String, Vec<(i64, f64)>)>,
    /// The number of documents that hold a word, counted up to half of them.
    counts: HashMap<String, usize>,
    /// The number of documents, once a search needs it.
    size: Option<usize>,
    turns: Turns,
}
/// Changes by this connection, then those by other writers.
pub type Version = (u64, i64);
/// Eligibility limits for a search. Both are JSON or a kind name, as SQL expects.
#[derive(Default)]
struct Filter {
    projects: Option<String>,
    kind: Option<String>,
}

impl FtsCache {
    const CAPACITY: usize = 32;

    /// Drop what an older snapshot left behind. Every search calls this first.
    fn refresh(&mut self, db: &Connection, time: i64) -> Result<Version> {
        // This indexed probe pins the snapshot. Within one database version,
        // the last elapsed deadline identifies the set of expired rows, even
        // when the clock moves backwards. No wall-clock cache timeout is needed.
        let expired: Option<i64> = db
            .prepare_cached("SELECT max(expires) FROM docs WHERE expires<=?")?
            .query_row([time], |r| r.get(0))?;
        let version = (
            db.total_changes(),
            db.prepare_cached("PRAGMA data_version")?
                .query_row([], |r| r.get(0))?,
        );
        // Never retain uncommitted results that could roll back.
        let committed = db.transaction_state(Some(rusqlite::MAIN_DB))? == TransactionState::Read;
        if !committed || self.stamp != Some((version, expired)) {
            self.stamp = committed.then_some((version, expired));
            self.entries.clear();
            self.turns.clear();
            self.counts.clear();
            self.size = None;
            self.episodic = db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM docs INDEXED BY episodes WHERE kind='episode' AND mem=1)",
                )?
                .query_row([], |r| r.get(0))?;
        }
        Ok(version)
    }

    fn candidates(
        &mut self,
        db: &Connection,
        terms: &[String],
        filter: &Filter,
        time: i64,
    ) -> Result<Vec<(i64, f64)>> {
        let matcher = &any(terms);
        let expired = self.stamp.is_none_or(|(_, expired)| expired.is_some());
        let restricted =
            filter.projects.is_some() || !matches!(filter.kind.as_deref(), None | Some("all"));
        let cacheable = self.stamp.is_some() && !restricted && matcher.len() <= 4096;
        if cacheable && let Some(i) = self.entries.iter().position(|(key, _)| key == matcher) {
            let entry = self.entries.remove(i).unwrap();
            let window = entry.1.clone();
            self.entries.push_front(entry);
            return Ok(window);
        }
        let window = if restricted || expired {
            filtered_candidates(db, matcher, time, filter)?
        } else {
            self.scan(db, terms)?
        };
        // Don't evict broad searches for a stream of unique identifier lookups.
        if cacheable && window.len() > 1 {
            if self.entries.len() == Self::CAPACITY {
                self.entries.pop_back();
            }
            self.entries
                .push_front((matcher.to_owned(), window.clone()));
        }
        Ok(window)
    }

    /// Score every match, or once there are many, only those that can reach the window.
    fn scan(&mut self, db: &Connection, terms: &[String]) -> Result<Vec<(i64, f64)>> {
        // The docs triggers maintain FTS. Without expired rows every
        // posting is live, so avoid a docs lookup for each match.
        let mut scan = db.prepare_cached(
            "SELECT rowid,rank FROM ft WHERE ft MATCH ? AND rank MATCH 'bm25(10,4,2,1)'",
        )?;
        let mut rows = scan.query([any(terms)])?;
        let mut top = Top::default();
        top.fill(&mut rows, COMMON)?;
        if top.seen == COMMON
            && let Some(rare) = self.rare(db, terms, -top.trim())?
        {
            // The unary plus keeps SQLite from starting a full-text query for each member.
            let mut rest = db.prepare_cached(
                "SELECT ft.rowid,bm25(ft,10,4,2,1) FROM ft WHERE ft MATCH ?1 AND ft.rowid>?3
                 AND +ft.rowid IN (SELECT rowid FROM ft WHERE ft MATCH ?2 AND ft.rowid>?3)",
            )?;
            top.fill(
                &mut rest.query(params![any(terms), rare, top.last])?,
                usize::MAX,
            )?;
        } else {
            top.fill(&mut rows, usize::MAX)?;
        }
        Ok(top.finish())
    }

    /// The words of which a document needs at least one to score `least`, a score that a
    /// full window already reached. Nothing when leaving out the others saves little.
    fn rare(&mut self, db: &Connection, terms: &[String], least: f64) -> Result<Option<String>> {
        if terms.len() < 2 {
            return Ok(None);
        }
        let size = match self.size {
            Some(size) => size,
            None => *self.size.insert(
                db.prepare_cached("SELECT count(*) FROM docs")?
                    .query_row([], |r| r.get(0))?,
            ),
        };
        let mut count =
            db.prepare_cached("SELECT count(*) FROM (SELECT 1 FROM ft WHERE ft MATCH ? LIMIT ?)")?;
        // More than half of the documents already give a word the lowest weight.
        let mut words = terms
            .iter()
            .map(|word| {
                if let Some(&n) = self.counts.get(word) {
                    return Ok((n, word));
                }
                let n = count.query_row(params![any([word]), size / 2 + 1], |r| r.get(0))?;
                self.counts.insert(word.clone(), n);
                Ok((n, word))
            })
            .collect::<rusqlite::Result<Vec<(usize, &String)>>>()?;
        words.sort();
        // FTS5 gives each word at most this part of a score.
        let most = |n: usize| {
            let (size, n) = (size as f64, n as f64);
            2.2 * ((size - n + 0.5) / (n + 0.5)).ln().max(1e-6)
        };
        // Leave out common words while they cannot reach that score together, up to rounding.
        let (mut rest, mut cut) = (0., words.len());
        while cut > 1 && (rest + most(words[cut - 1].0)) * (1. + 1e-9) < least {
            cut -= 1;
            rest += most(words[cut].0);
        }
        let total = |words: &[(usize, &String)]| words.iter().map(|(n, _)| n).sum::<usize>();
        let (kept, left) = (total(&words[..cut]), total(&words[cut..]));
        if left < COMMON || left < 2 * kept {
            return Ok(None);
        }
        Ok(Some(any(words[..cut].iter().map(|(_, word)| *word))))
    }
}

/// Matches below which scoring every one of them is fast.
const COMMON: usize = 2048;

/// Match a document that has any of the words.
fn any<S: AsRef<str>>(words: impl IntoIterator<Item = S>) -> String {
    let quoted = words.into_iter().map(|w| format!("\"{}\"", w.as_ref()));
    quoted.collect::<Vec<_>>().join(" OR ")
}

/// The lowest `WINDOW` scores of a scan in ID order. FTS5 gives better matches lower scores.
#[derive(Default)]
struct Top {
    best: Vec<(i64, f64)>,
    /// No score above this one can enter, once `best` was cut to size.
    bound: Option<f64>,
    seen: usize,
    /// The ID of the row at which a limited scan stopped.
    last: i64,
}
impl Top {
    fn order(a: &(i64, f64), b: &(i64, f64)) -> Ordering {
        a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))
    }
    /// Cut a full window to size. Returns its worst score, or zero before it is full.
    fn trim(&mut self) -> f64 {
        if self.best.len() < WINDOW {
            return 0.;
        }
        self.best.select_nth_unstable_by(WINDOW - 1, Self::order);
        self.best.truncate(WINDOW);
        *self.bound.insert(self.best[WINDOW - 1].1)
    }
    /// Read rows until the scan has seen `limit` of them.
    fn fill(&mut self, rows: &mut rusqlite::Rows, limit: usize) -> rusqlite::Result<()> {
        while self.seen < limit
            && let Some(r) = rows.next()?
        {
            self.seen += 1;
            if self.seen == limit {
                self.last = r.get(0)?;
            }
            // A match without a score is not eligible.
            let ValueRef::Real(score) = r.get_ref(1)? else {
                continue;
            };
            // Most matches stop here, so read an ID only when it is needed.
            if self.bound.is_some_and(|bound| score > bound) {
                continue;
            }
            if self.best.len() == 2 * WINDOW {
                self.trim();
            }
            self.best.push((r.get(0)?, score));
        }
        Ok(())
    }
    fn finish(mut self) -> Vec<(i64, f64)> {
        self.best.sort_unstable_by(Self::order);
        self.best.truncate(WINDOW);
        self.best
    }
}

/// The best matches that a search may return. SQLite checks eligibility while it walks
/// the matches, so ineligible ones cannot use up the window or get scored.
fn filtered_candidates(
    db: &Connection,
    matcher: &str,
    time: i64,
    filter: &Filter,
) -> Result<Vec<(i64, f64)>> {
    const ELIGIBLE: &str = "(expires IS NULL OR expires>?2)
         AND (?3 IS NULL OR project IN (SELECT value FROM json_each(?3)))
         AND (?4 IS NULL OR ?4='all' OR (?4='code' AND (mem=0 OR kind='code'))
              OR (?4='memory' AND mem=1) OR (?4 NOT IN ('code','memory') AND kind=?4))";
    let values = params![matcher, time, filter.projects, filter.kind];
    if filter.projects.is_none() {
        let mut scan = db.prepare_cached(&format!(
            "SELECT ft.rowid,bm25(ft,10,4,2,1) AS score
             FROM ft CROSS JOIN docs d ON d.id=ft.rowid WHERE ft MATCH ?1 AND {ELIGIBLE}
             ORDER BY score,ft.rowid LIMIT {WINDOW}"
        ))?;
        let rows = scan.query_map(values, |r| Ok((r.get(0)?, r.get(1)?)))?;
        return Ok(rows.collect::<rusqlite::Result<_>>()?);
    }
    let mut scan = db.prepare_cached(&format!(
        "SELECT ft.rowid,CASE WHEN {ELIGIBLE} THEN bm25(ft,10,4,2,1) END
         FROM ft CROSS JOIN docs d ON d.id=ft.rowid WHERE ft MATCH ?1"
    ))?;
    let mut rows = scan.query(values)?;
    let mut top = Top::default();
    top.fill(&mut rows, COMMON)?;
    if top.seen < COMMON {
        return Ok(top.finish());
    }
    // There are more matches. SQLite can skip ineligible ones without returning them,
    // and without reading them if a list of the remaining documents in scope is short.
    let next = top.last + 1;
    let short: bool = db
        .prepare_cached(
            "SELECT NOT EXISTS(SELECT 1 FROM docs
             WHERE project IN (SELECT value FROM json_each(?)) LIMIT 1 OFFSET ?)",
        )?
        .query_row(params![filter.projects, COMMON], |r| r.get(0))?;
    // The unary plus keeps SQLite from starting a full-text query for each member.
    let (scope, member) = if short {
        (
            "WITH scope AS MATERIALIZED (
                 SELECT id FROM docs WHERE project IN (SELECT value FROM json_each(?3)) AND id>=?5)",
            "AND ft.rowid<=coalesce((SELECT max(id) FROM scope),0)
             AND ft.rowid>=coalesce((SELECT min(id) FROM scope),?5)
             AND +ft.rowid IN (SELECT id FROM scope)",
        )
    } else {
        ("", "AND ft.rowid>=?5")
    };
    let mut scan = db.prepare_cached(&format!(
        "{scope} SELECT ft.rowid,bm25(ft,10,4,2,1) FROM ft CROSS JOIN docs d ON d.id=ft.rowid
         WHERE ft MATCH ?1 {member} AND {ELIGIBLE}"
    ))?;
    top.fill(
        &mut scan.query(params![matcher, time, filter.projects, filter.kind, next])?,
        usize::MAX,
    )?;
    Ok(top.finish())
}

/// Give the places that members of a group hold in `ids` to `order`, then append what is
/// left of it. Members that `order` lacks come last.
fn seat(ids: Vec<i64>, order: &[i64], member: impl Fn(i64) -> bool) -> Vec<i64> {
    let ordered: HashSet<_> = order.iter().copied().collect();
    let mut order = order.iter().copied();
    let mut out = Vec::with_capacity(ids.len() + order.len());
    let mut last = Vec::new();
    for id in ids {
        if !member(id) {
            out.push(id);
            continue;
        }
        if !ordered.contains(&id) {
            last.push(id);
        }
        out.extend(order.next());
    }
    out.extend(order);
    out.extend(last);
    out
}
/// Personalized PageRank. Dangling mass restarts at the seed distribution.
fn walk(adj: &Graph, seeds: &[f64], restart: f64) -> Vec<f64> {
    let total = seeds.iter().sum::<f64>().max(f64::EPSILON);
    let seed: Vec<_> = seeds.iter().map(|s| s / total).collect();
    let sums: Vec<f64> = adj
        .iter()
        .map(|edges| edges.iter().map(|e| e.1).sum())
        .collect();
    let mut cur = seed.clone();
    let mut next = vec![0.; cur.len()];
    for _ in 0..32 {
        next.fill(0.);
        let mut back = restart;
        for (i, edges) in adj.iter().enumerate() {
            let mass = (1. - restart) * cur[i];
            if sums[i] == 0. {
                back += mass;
                continue;
            }
            let unit = mass / sums[i];
            for &(dst, w) in edges {
                next[dst] += unit * w;
            }
        }
        let mut error = 0.;
        for ((n, p), c) in next.iter_mut().zip(&seed).zip(&cur) {
            *n += back * p;
            error += (*n - c).abs();
        }
        std::mem::swap(&mut cur, &mut next);
        if error < 1e-7 {
            break;
        }
    }
    cur
}
pub fn project_rank(cfg: &Config, links: &crate::related::Links) -> HashMap<String, f64> {
    let mut adj = vec![vec![]; cfg.projects.len() + 1];
    let org = adj.len() - 1;
    let mut teams = HashMap::new();
    let lookup: HashMap<_, _> = cfg
        .projects
        .iter()
        .enumerate()
        .map(|(i, p)| (&p.id, i))
        .collect();
    for (i, p) in cfg.projects.iter().enumerate() {
        let team = *teams.entry(&p.team).or_insert_with(|| {
            let n = adj.len();
            adj.push(vec![(org, 1.)]);
            adj[org].push((n, 1.));
            n
        });
        adj[i].push((team, 1.5));
        adj[team].push((i, 1.));
        for link in links.get(&p.id).into_iter().flatten() {
            let j = lookup[&link.project];
            adj[i].push((j, link.strength));
            adj[j].push((i, link.strength * 0.35));
        }
    }
    let mut seeds = vec![0.; adj.len()];
    seeds[lookup[&cfg.active]] = 1.;
    let scores = walk(&adj, &seeds, 0.25);
    cfg.projects
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id.clone(), scores[i]))
        .collect()
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Query {
    pub query: String,
    pub k: Option<usize>,
    pub tokens: Option<usize>,
    pub project: Option<String>,
    pub scope: Option<String>,
    pub kind: Option<String>,
    pub exclude: Vec<i64>,
    pub detail: bool,
    /// Return one turn for each conversation.
    pub sessions: bool,
    pub related: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trace {
    pub id: i64,
    pub direction: Option<String>,
    pub depth: Option<usize>,
    pub tokens: Option<usize>,
    pub k: Option<usize>,
}
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
#[derive(Default)]
pub struct Get {
    pub ids: Vec<i64>,
    pub key: Option<String>,
    pub uid: Option<String>,
    pub project: Option<String>,
    pub tokens: Option<usize>,
    pub start: Option<usize>,
}
#[derive(Debug)]
struct Hit {
    id: i64,
    p: String,
    mem: bool,
    uid: String,
    kind: String,
    name: String,
    path: String,
    lo: i64,
    hi: i64,
    body: String,
    meta: Option<String>,
}
const FIELDS: &str = "id,project,mem,uid,kind,name,path,lo,hi,body,meta";
fn row(r: &Row) -> rusqlite::Result<Hit> {
    Ok(Hit {
        id: r.get(0)?,
        p: r.get(1)?,
        mem: r.get(2)?,
        uid: r.get(3)?,
        kind: r.get(4)?,
        name: r.get(5)?,
        path: r.get(6)?,
        lo: r.get(7)?,
        hi: r.get(8)?,
        body: r.get(9)?,
        meta: r.get(10)?,
    })
}
fn compact(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn words(s: &str) -> Vec<String> {
    terms(s, |_| false)
}
fn terms(s: &str, skip: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    for term in split(s).split_whitespace() {
        if term.len() <= 1
            || skip(term)
            || term.len() > 100
            || matches!(
                term,
                "are"
                    | "that"
                    | "do"
                    | "you"
                    | "is"
                    | "it"
                    | "all"
                    | "with"
                    | "any"
                    | "we"
                    | "and"
                    | "from"
                    | "for"
                    | "the"
                    | "this"
                    | "an"
                    | "to"
                    | "what"
                    | "at"
                    | "in"
                    | "of"
                    | "how"
                    | "by"
                    | "on"
                    | "when"
                    | "where"
                    | "can"
                    | "which"
                    | "does"
                    | "be"
                    | "was"
                    | "why"
                    | "should"
                    | "would"
                    | "could"
            )
        {
            continue;
        }
        if !out.iter().any(|w| w == term) {
            out.push(term.to_string())
        }
        if out.len() == 16 {
            break;
        }
    }
    out
}
fn exacts(q: &str) -> Vec<&str> {
    let mut out: Vec<_> = q
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '-'))
        .filter(|w| w.len() >= 2 && w.len() <= 256)
        .take(16)
        .collect();
    if q.len() <= 256 && !out.contains(&q) {
        out.push(q);
    }
    out
}
fn budget(n: Option<usize>, default: usize) -> Result<usize> {
    let n = n.unwrap_or(default);
    ensure!((48..=8192).contains(&n), "tokens must be 48..8192");
    Ok(n)
}
/// Bound the actual UTF-8 response, including locators, separators and truncation markers.
pub fn clip(s: &str, limit: usize) -> String {
    // A token covers at least one byte.
    if s.len() <= limit {
        return s.into();
    }
    let ends = tokens::ends(s, limit + 1);
    if ends.len() <= limit {
        return s.into();
    }
    for &end in ends[..limit.saturating_sub(2)].iter().rev() {
        if s.is_char_boundary(end) {
            let text = format!("{}…", &s[..end]);
            if tokens::ends(&text, limit + 1).len() <= limit {
                return text;
            }
        }
    }
    String::new()
}
fn pack(rows: Vec<String>, limit: usize) -> String {
    if rows.is_empty() {
        return "No matches".into();
    }
    let mut out = String::new();
    for r in rows {
        if !out.is_empty() {
            out.push('\n')
        }
        out.push_str(&r);
        if out.len() > limit * 8 {
            break;
        }
    }
    clip(&out, limit)
}
impl Hit {
    fn header(&self) -> String {
        if self.mem {
            format!(
                "#{} {} {} {} uid={} {}",
                self.id,
                self.p,
                self.kind,
                compact(&self.name),
                compact(&self.uid),
                compact(&self.path)
            )
        } else {
            format!(
                "#{} {} {} {} {}:{}-{}",
                self.id,
                self.p,
                self.kind,
                compact(&self.name),
                compact(&self.path),
                self.lo,
                self.hi
            )
        }
    }
    fn brief(&self, terms: &[String], size: usize) -> String {
        let text = if self.mem || terms.is_empty() {
            compact(&self.body)
        } else {
            let best = self
                .body
                .lines()
                .take(150)
                .enumerate()
                .max_by_key(|(i, s)| {
                    let raw = s.to_lowercase();
                    let n = terms.iter().filter(|t| raw.contains(t.as_str())).count();
                    (n, std::cmp::Reverse(*i))
                });
            if let Some((i, s)) = best
                && i > 0
            {
                format!("L{} {}", self.lo + i as i64, compact(s))
            } else {
                compact(&self.body)
            }
        };
        format!("{} | {}", self.header().trim_end(), truncate(&text, size))
    }
}
impl Engine {
    fn hit(&self, id: i64, t: i64) -> Result<Option<Hit>> {
        Ok(self
            .db
            .prepare_cached(&format!(
                "SELECT {FIELDS} FROM docs WHERE id=? AND (expires IS NULL OR expires>?)"
            ))?
            .query_row(params![id, t], row)
            .optional()?)
    }
    pub fn in_scope(&self, q: &Query, project: &str) -> bool {
        q.project.as_ref().is_none_or(|p| p == project)
            && match q.scope.as_deref() {
                Some("project") => self.cfg.active == project,
                Some("team") => {
                    self.cfg.project(&self.cfg.active).unwrap().team
                        == self.cfg.project(project).unwrap().team
                }
                _ => true,
            }
    }
    fn allowed(&self, q: &Query, h: &Hit) -> bool {
        self.in_scope(q, &h.p)
            && match q.kind.as_deref() {
                None | Some("all") => true,
                Some("code") => !h.mem || h.kind == "code",
                Some("memory") => h.mem,
                Some(k) => h.kind == k,
            }
    }
    /// Static call/ref edges and dynamic links to memories and unresolved dependency calls.
    fn neighbors(&self, h: &Hit, dir: &str, t: i64) -> Result<Vec<(i64, String, f64)>> {
        let mut out: Vec<(i64, String, f64)> = vec![];
        for forward in [true, false] {
            if forward && matches!(dir, "in" | "callers")
                || !forward && matches!(dir, "out" | "callees")
            {
                continue;
            }
            let sql = if h.mem {
                // Code references never start or end at a memory.
                if forward {
                    "SELECT dst,relation,'' FROM edges WHERE src=?1 AND (?2=0 OR relation='calls') LIMIT 64"
                } else {
                    "SELECT src,relation,'' FROM edges WHERE dst=?1 AND (?2=0 OR relation='calls') LIMIT 64"
                }
            } else if forward {
                "SELECT dst,relation,'' FROM edges WHERE src=?1 AND (?2=0 OR relation='calls')
                  UNION ALL SELECT DISTINCT dst,relation,origin FROM xref WHERE src=?1 AND dst<>src AND (?2=0 OR relation='calls') LIMIT 64"
            } else {
                "SELECT src,relation,'' FROM edges WHERE dst=?1 AND (?2=0 OR relation='calls')
                  UNION ALL SELECT DISTINCT src,relation,origin FROM xref WHERE dst=?1 AND dst<>src AND (?2=0 OR relation='calls') LIMIT 64"
            };
            let mut stmt = self.db.prepare_cached(sql)?;
            let mut rows = stmt.query(params![h.id, matches!(dir, "callers" | "callees")])?;
            while let Some(r) = rows.next()? {
                let rel: String = r.get(1)?;
                let origin: String = r.get(2)?;
                let weight = match rel.as_str() {
                    "evidence" => 3.,
                    "calls" | "implements" | "extends" => 2.,
                    "contains" => 0.24,
                    "imports" => 0.55,
                    _ => 1.,
                };
                out.push((
                    r.get(0)?,
                    format!("{}{rel}", if forward { ">" } else { "<" }),
                    weight
                        * if origin == "scip" { 1.4 } else { 1.0 }
                        * if forward { 1.0 } else { 0.82 },
                ));
            }
        }

        if dir != "in" && dir != "callers" && (h.mem || self.links.contains_key(&h.p)) {
            let mut stmt=self.db.prepare_cached("SELECT d.id,d.project FROM mentions m JOIN docs d ON d.name=m.name COLLATE NOCASE AND d.name=m.name WHERE m.src=? AND d.mem=0 AND d.kind NOT IN ('file','import') LIMIT 64")?;
            let mut rows = stmt.query([h.id])?;
            while let Some(r) = rows.next()? {
                let other: String = r.get(1)?;
                if (h.mem && dir != "callees" && other == h.p)
                    || self.linked(&h.p, &other) && (!h.mem || dir != "callees")
                {
                    let rel = if h.mem { ">mentions" } else { ">inferred_call" };
                    out.push((r.get(0)?, rel.into(), 2.4));
                }
            }
        }
        if !h.mem && !h.name.is_empty() && dir != "out" && dir != "callees" {
            let mut stmt=self.db.prepare_cached("SELECT d.id,d.project,d.mem FROM mentions m JOIN docs d ON d.id=m.src WHERE m.name=? AND (expires IS NULL OR expires>?) LIMIT 64")?;
            let mut rows = stmt.query(params![h.name, t])?;
            while let Some(r) = rows.next()? {
                let p: String = r.get(1)?;
                let mem: bool = r.get(2)?;
                if (mem && p == h.p || self.linked(&p, &h.p)) && (!mem || dir != "callers") {
                    out.push((
                        r.get(0)?,
                        if mem { "<mentions" } else { "<inferred_call" }.into(),
                        2.0,
                    ));
                }
            }
        }
        out.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
        Ok(out)
    }
    fn validate_filter(&self, q: &Query) -> Result<()> {
        if let Some(id) = &q.project {
            self.cfg.project(id)?;
        }
        ensure!(
            matches!(q.scope.as_deref(), None | Some("org" | "team" | "project")),
            "unknown scope"
        );
        ensure!(
            q.exclude.len() <= 256 && q.k.is_none_or(|n| (1..=50).contains(&n)),
            "invalid k or exclude"
        );
        Ok(())
    }
    fn project_filter(&self, q: &Query) -> Result<Option<String>> {
        if q.project.is_none() && matches!(q.scope.as_deref(), None | Some("org")) {
            return Ok(None);
        }
        let allowed_projects: Vec<_> = self
            .cfg
            .projects
            .iter()
            .filter(|p| {
                q.project.as_ref().is_none_or(|id| p.id == *id)
                    && match q.scope.as_deref() {
                        Some("project") => p.id == self.cfg.active,
                        Some("team") => p.team == self.cfg.project(&self.cfg.active).unwrap().team,
                        _ => true,
                    }
            })
            .map(|p| &p.id)
            .collect();
        let project_filter = if allowed_projects.len() == self.cfg.projects.len() {
            None
        } else {
            Some(serde_json::to_string(&allowed_projects)?)
        };
        Ok(project_filter)
    }
    pub fn files(&self, q: Query) -> Result<String> {
        let _snapshot = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()?;
        self.validate_filter(&q)?;
        let limit = budget(q.tokens, 800)?;
        ensure!(q.query.len() <= 2048, "query too long");
        let mut terms = words(&q.query);
        for token in exacts(&q.query) {
            if token.chars().all(char::is_alphanumeric) && !words(token).is_empty() {
                let lower = token.to_lowercase();
                if !terms.contains(&lower) {
                    terms.push(lower)
                }
            }
        }
        ensure!(!terms.is_empty(), "provide a path, symbol or topic");
        let matcher = terms
            .iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let filter = self.project_filter(&q)?;
        let mut stmt=self.db.prepare_cached("SELECT f.project,f.path,-bm25(map_fts,7,4,1) AS relevance FROM map_fts
        JOIN filemap f ON f.id=map_fts.rowid WHERE map_fts MATCH ?1
        AND (?2 IS NULL OR f.project IN (SELECT value FROM json_each(?2))) ORDER BY relevance DESC,f.id LIMIT 350")?;
        let mut rows = stmt.query(params![matcher, filter])?;
        let mut paths = vec![];
        while let Some(r) = rows.next()? {
            let (project, path, score): (String, String, f64) = (r.get(0)?, r.get(1)?, r.get(2)?);
            let prior = 0.85 + self.priors[&project].sqrt();
            let test =
                path.contains("/test") || path.contains("_test.") || path.starts_with("test");
            let weight = if test && !terms.iter().any(|q| q.starts_with("test")) {
                0.58
            } else {
                1.
            };
            paths.push((prior * score * weight, project, path));
        }
        paths.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        // "related" augments the top files with bounded call neighbors and
        // adjacent project metadata. Keep these distinguishable from direct hits.
        let k = q.k.unwrap_or(36);
        let mut lines = Vec::new();
        let mut seen = HashSet::new();
        if q.related && !paths.is_empty() {
            let mut related = vec![];
            let mut linked=self.db.prepare_cached(
                "WITH seeds AS (SELECT id FROM docs WHERE project=? AND mem=0 AND path=? LIMIT 128),
                neighbor AS (SELECT dst AS n FROM edges WHERE src IN seeds UNION ALL SELECT src FROM edges WHERE dst IN seeds
                  UNION ALL SELECT dst FROM xref WHERE src IN seeds UNION ALL SELECT src FROM xref WHERE dst IN seeds)
                SELECT path FROM neighbor CROSS JOIN docs ON id=n WHERE path<>? AND project=?1 GROUP BY path ORDER BY count(*) DESC,path LIMIT 4")?;
            let mut adjacent=self.db.prepare_cached(
                "SELECT path FROM docs WHERE project=? AND kind='outline' AND mem=0 AND
                (instr(path,'/')=0 OR (substr(path,1,length(?2))=?2 AND instr(substr(path,length(?2)+1),'/')=0))
                ORDER BY instr(path,'/')=0,length(path),path LIMIT 12")?;
            for (_, p, path) in paths.iter().take(4) {
                let dir = path
                    .rsplit_once('/')
                    .map_or(String::new(), |(d, _)| format!("{d}/"));
                for n in linked.query_map([p, path, path], |r| r.get::<_, String>(0))? {
                    related.push((p.clone(), n?));
                }
                for n in adjacent.query_map([p, &dir], |r| r.get::<_, String>(0))? {
                    related.push((p.clone(), n?));
                }
            }
            for (_, p, path) in paths.iter().take(k * 2 / 3) {
                seen.insert((p.clone(), path.clone()));
                lines.push(format!("{p} {}", compact(path)));
            }
            for (p, path) in related {
                if lines.len() == k {
                    break;
                }
                if seen.insert((p.clone(), path.clone())) {
                    lines.push(format!("~{p} {}", compact(&path)));
                }
            }
        }
        for (_, p, path) in paths {
            if lines.len() == k {
                break;
            }
            if seen.insert((p.clone(), path.clone())) {
                lines.push(format!("{p} {}", compact(&path)));
            }
        }
        Ok(pack(lines, limit))
    }

    pub fn search(&self, q: Query) -> Result<String> {
        if q.sessions {
            return self.search_sessions(q);
        }
        self.search_ranked(q, &mut Vec::new())
    }
    fn search_sessions(&self, q: Query) -> Result<String> {
        self.validate_filter(&q)?;
        let limit = budget(q.tokens, 720)?;
        let query = q.query.trim();
        ensure!(
            !query.is_empty() && query.len() <= 2048,
            "query required (max 2048 bytes)"
        );
        ensure!(
            matches!(q.kind.as_deref(), None | Some("all" | "memory" | "episode")),
            "sessions holds only episodes"
        );
        self.embed_turns()?;
        let _snapshot = self.db.unchecked_transaction()?;
        let time = now();
        let mut lex = terms(query, is_stop);
        if lex.is_empty() {
            lex = words(query);
        }
        let k = q.k.unwrap_or(8);
        let mut out = Vec::new();
        for id in self.conversations(&q, &lex, time)? {
            if out.len() == k {
                break;
            }
            if !q.exclude.contains(&id)
                && let Some(h) = self.hit(id, time)?
            {
                let size = (limit * 3 / k).clamp(70, if q.detail { 2000 } else { 230 });
                out.push(h.brief(&lex, size));
            }
        }
        if out.is_empty() {
            return Ok("No matches".into());
        }
        Ok(pack(out, limit))
    }
    fn search_ranked(&self, q: Query, selected: &mut Vec<i64>) -> Result<String> {
        let _snapshot = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()?;
        self.validate_filter(&q)?;
        let limit = budget(q.tokens, 720)?;
        let query = q.query.trim();
        ensure!(
            !query.is_empty() && query.len() <= 2048,
            "query required (max 2048 bytes)"
        );
        let terms = words(query);
        let time = now();
        let (version, episodic) = {
            let mut cache = self.fts_cache.borrow_mut();
            (cache.refresh(&self.db, time)?, cache.episodic)
        };
        if self.cfg.projects.len() == 1
            && matches!(q.kind.as_deref(), None | Some("all" | "memory" | "code"))
            && let Some(ids) = self.snippets.borrow_mut().top(
                self,
                version,
                query,
                q.k.unwrap_or(8),
                &q.exclude,
                time,
            )?
        {
            let mut rows = Vec::new();
            for id in ids {
                if let Some(h) = self.hit(id, time)? {
                    selected.push(h.id);
                    rows.push(h.brief(
                        &terms,
                        (limit * 3 / q.k.unwrap_or(8)).clamp(70, if q.detail { 2000 } else { 230 }),
                    ));
                }
            }
            return Ok(pack(rows, limit));
        }
        let mut scores = BTreeMap::<i64, f64>::new();
        // Questions about conversations carry many function words that turns share.
        let stop = |word: &str| episodic && is_stop(word);
        let mut lex = self::terms(query, stop);
        if lex.is_empty() {
            lex.clone_from(&terms);
        }
        let mut exact = HashSet::new();
        let mut lookup=self.db.prepare_cached("SELECT id FROM docs WHERE name=? COLLATE NOCASE AND (expires IS NULL OR expires>?) ORDER BY (project=?) DESC,id LIMIT 24")?;
        for w in exacts(query) {
            let parts = words(w);
            if parts.is_empty() && w != query {
                continue;
            }
            let raw = w.to_lowercase();
            if w.chars().all(|c| c.is_alphanumeric()) && !lex.contains(&raw) && !stop(&raw) {
                lex.push(raw);
            }
            let mut rows = lookup.query(params![w, time, self.cfg.active])?;
            while let Some(r) = rows.next()? {
                let id = r.get(0)?;
                exact.insert(id);
                let weight = if w == query {
                    6.
                } else if parts.len() > 1 {
                    2.4
                } else {
                    0.28
                };
                scores.entry(id).or_insert(weight);
            }
        }
        // Snippets compete with other documents at their full-text ranks. Their own
        // profile decides which snippet takes each of those places.
        let snippets = if matches!(q.kind.as_deref(), None | Some("all" | "memory" | "code")) {
            self.snippets.borrow_mut().best(
                self,
                version,
                query,
                WINDOW,
                |p| self.in_scope(&q, p),
                time,
            )?
        } else {
            Vec::new()
        };
        let mut window = Vec::new();
        if !lex.is_empty() {
            let filter = Filter {
                projects: self.project_filter(&q)?,
                kind: q.kind.clone(),
            };
            window = self
                .fts_cache
                .borrow_mut()
                .candidates(&self.db, &lex, &filter, time)?;
        }
        let (dense, extra) = match &self.model {
            Some(model) => {
                let mut ids: Vec<_> = window.iter().map(|(id, _)| *id).collect();
                ids.sort_unstable();
                model.nearest(&self.db, query, time, 60, &ids)?
            }
            None => Default::default(),
        };
        let mut candidates: Vec<_> = window.iter().map(|(id, _)| *id).collect();
        // Turns and snippets that hold a place already count their similarity there.
        let mut placed = HashSet::<i64>::new();
        if episodic {
            let mut cache = self.fts_cache.borrow_mut();
            let cos: HashMap<_, _> = dense.iter().chain(&extra).copied().collect();
            candidates = cache.turns.rerank(&self.db, query, window, &cos, time)?;
            let turns = candidates.iter().filter(|id| cache.turns.episode(**id));
            placed.extend(turns);
        }
        if !snippets.is_empty() {
            let profile = self.snippets.borrow();
            candidates = seat(candidates, &snippets, |id| profile.contains(id));
            candidates.truncate(WINDOW);
            placed.extend(candidates.iter().filter(|id| profile.contains(**id)));
        }
        for (i, id) in candidates.into_iter().enumerate() {
            *scores.entry(id).or_default() += 12. / (12. + i as f64);
        }
        for (i, (id, cos)) in dense.into_iter().enumerate() {
            if !placed.contains(&id) && (cos >= SIMILAR || scores.contains_key(&id)) {
                *scores.entry(id).or_default() += 0.8 * cos * 16. / (16. + i as f64);
            }
        }
        let mut initial = vec![];
        for (id, mut score) in scores {
            let Some(h) = self.hit(id, time)? else {
                continue;
            };
            if !self.allowed(&q, &h) {
                continue;
            }
            let hints = split(&h.name);
            let names: HashSet<_> = hints.split_whitespace().collect();
            let overlap = terms.iter().filter(|w| names.contains(w.as_str())).count();
            if !terms.is_empty() {
                score *= 1. + 0.85 * overlap as f64 / terms.len() as f64;
            }
            if matches!(
                h.kind.as_str(),
                "file" | "import" | "property" | "field" | "variable"
            ) {
                score *= 0.32
            }
            if h.path.contains("__tests__") && !terms.iter().any(|s| s.starts_with("test")) {
                score *= 0.7
            }
            if h.mem && matches!(h.kind.as_str(), "procedure" | "decision") {
                score *= 1.15;
            }
            score *= 0.92 + 0.8 * self.priors[&h.p].sqrt();
            initial.push((h, score));
        }
        initial.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.id.cmp(&b.0.id)));
        initial.truncate(64);
        if initial.is_empty() {
            return Ok("No matches".into());
        }
        let (mut hits, mut seeds): (Vec<_>, Vec<_>) = initial.into_iter().unzip();
        let mut adj = vec![vec![]; hits.len()];
        let mut positions: HashMap<_, _> =
            hits.iter().enumerate().map(|(i, h)| (h.id, i)).collect();
        let mut via = vec![String::new(); hits.len()];
        let mut fringe = VecDeque::from_iter((0..hits.len().min(16)).map(|i| (i, 0)));
        let mut expanded = HashSet::new();
        while let Some((i, depth)) = fringe.pop_front() {
            if expanded.len() >= 36 || !expanded.insert(i) {
                continue;
            }
            for (id, rel, w) in self.neighbors(&hits[i], "both", time)?.into_iter().take(16) {
                let j = if let Some(&pos) = positions.get(&id) {
                    pos
                } else {
                    if hits.len() >= 192 {
                        continue;
                    }
                    let Some(h) = self.hit(id, time)? else {
                        continue;
                    };
                    if !self.allowed(&q, &h) {
                        continue;
                    }
                    let j = hits.len();
                    positions.insert(id, j);
                    hits.push(h);
                    seeds.push(0.);
                    adj.push(vec![]);
                    via.push(format!(" [{rel} from #{}]", hits[i].id));
                    j
                };
                adj[i].push((j, w));
                if depth == 0 {
                    fringe.push_back((j, 1))
                }
            }
        }
        let pr = walk(&adj, &seeds, 0.34);
        let max = pr.iter().copied().fold(0., f64::max).max(1e-12);
        let mut ranked: Vec<_> = (0..hits.len())
            .filter(|&i| !q.exclude.contains(&hits[i].id))
            .map(|i| {
                let relevance = seeds[i] / seeds[0];
                (i, 0.55 * relevance + 0.45 * pr[i] / max)
            })
            .collect();
        let k = q.k.unwrap_or(8);
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        while out.len() < k && !ranked.is_empty() {
            let (idx, _) = ranked
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
                .unwrap();
            let (i, _) = ranked.swap_remove(idx);
            let h = &hits[i];
            if !h.mem && !seen.insert((&h.p, &h.path, h.lo, h.hi)) {
                continue;
            }
            selected.push(h.id);
            let mut line = h.brief(
                &terms,
                (limit * 3 / k).clamp(70, if q.detail { 2000 } else { 230 }),
            );
            line.push_str(&via[i]);
            out.push(line);
            if !h.mem {
                for (j, s) in &mut ranked {
                    if hits[*j].p == h.p && hits[*j].path == h.path && !exact.contains(&hits[*j].id)
                    {
                        *s *= 0.84
                    }
                }
            }
        }
        Ok(pack(out, limit))
    }
    pub fn trace(&self, q: Trace) -> Result<String> {
        self.trace_seen(q, &mut HashSet::new())
    }
    fn trace_seen(&self, q: Trace, seen: &mut HashSet<i64>) -> Result<String> {
        let _snapshot = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()?;
        let t = now();
        let limit = budget(q.tokens, 640)?;
        let dir = q.direction.as_deref().unwrap_or("both");
        let depth = q.depth.unwrap_or(1);
        let k = q.k.unwrap_or(12);
        ensure!(
            (1..=4).contains(&depth)
                && (1..=50).contains(&k)
                && matches!(dir, "both" | "in" | "out" | "callers" | "callees"),
            "bad traversal"
        );
        let first = self.hit(q.id, t)?.context("unknown or retired handle")?;
        seen.insert(q.id);
        let mut queue = VecDeque::from([(first, 0)]);
        let mut out = Vec::new();
        while let Some((h, hop)) = queue.pop_front() {
            for (id, rel, _) in self.neighbors(&h, dir, t)? {
                if !seen.insert(id) {
                    continue;
                }
                let Some(other) = self.hit(id, t)? else {
                    continue;
                };
                let (from, to) = if rel.starts_with('>') {
                    (&h, &other)
                } else {
                    (&other, &h)
                };
                let mut evidence = String::new();
                if !from.mem && !to.mem {
                    let mut stmt=self.db.prepare_cached("SELECT origin,line,col FROM xref WHERE src=? AND dst=? AND relation=? ORDER BY line,col LIMIT 3")?;
                    let mut rows = stmt.query(params![from.id, to.id, &rel[1..]])?;
                    while let Some(row) = rows.next()? {
                        let (origin, line, col): (String, i64, i64) =
                            (row.get(0)?, row.get(1)?, row.get(2)?);
                        evidence.push_str(&format!(
                            " [{origin} {}:{}:{line}:{col}]",
                            from.p, from.path
                        ));
                    }
                }
                out.push(format!(
                    "#{} {}{} {}",
                    h.id,
                    rel,
                    evidence,
                    other.brief(&[], 110)
                ));
                if out.len() == k {
                    return Ok(pack(out, limit));
                }
                if hop + 1 < depth {
                    queue.push_back((other, hop + 1))
                }
            }
        }
        Ok(pack(out, limit))
    }
    pub fn get(&self, mut q: Get) -> Result<String> {
        let _snapshot = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()?;
        let limit = budget(q.tokens, 1200)?;
        let time = now();
        ensure!(
            (q.key.is_some() as usize + q.uid.is_some() as usize + (!q.ids.is_empty()) as usize)
                == 1
                && q.ids.len() <= 16,
            "provide ids, uid or key"
        );
        let project = q.project.as_deref().unwrap_or(&self.cfg.active);
        self.cfg.project(project)?;
        if let Some(v) = q.key.as_ref().or(q.uid.as_ref()) {
            ensure!(!v.is_empty(), "empty key or uid");
            let col = if q.key.is_some() { "name" } else { "uid" };
            let id = self
                .db
                .query_row(
                    &format!("SELECT id FROM docs WHERE project=? AND mem=1 AND {col}=?"),
                    [project, v],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = id {
                q.ids.push(id);
            }
        }
        let mut out = vec![];
        let each = limit / q.ids.len().max(1);
        for id in q.ids {
            let Some(h) = self.hit(id, time)? else {
                continue;
            };
            if q.project.is_some() && h.p != project {
                continue;
            }
            let header = h.header();
            let text = if h.mem {
                format!("{header} {}\n{}", h.meta.as_deref().unwrap_or(""), h.body)
            } else {
                let source: Option<String> = self
                    .db
                    .prepare_cached("SELECT body FROM sources WHERE project=? AND path=?")?
                    .query_row([&h.p, &h.path], |r| r.get(0))
                    .optional()?;
                if let Some(s) = source {
                    let start = q.start.unwrap_or(h.lo.max(1) as usize);
                    ensure!(
                        start >= h.lo.max(1) as usize && start <= h.hi as usize,
                        "start outside symbol"
                    );
                    let mut text = format!("{header}\n");
                    for (idx, line) in s.lines().enumerate().take(h.hi as usize).skip(start - 1) {
                        text.push_str(&format!("{} {}\n", idx + 1, truncate(line, each * 8)));
                        if text.len() > each * 8 {
                            break;
                        }
                    }
                    text
                } else {
                    format!("{header} (metadata only)\n{}", h.body)
                }
            };
            out.push(clip(&text, each));
        }
        Ok(pack(out, limit))
    }
    pub fn recent(&self, q: Query) -> Result<String> {
        self.validate_filter(&q)?;
        let limit = budget(q.tokens, 640)?;
        let p = q.project.as_ref().unwrap_or(&self.cfg.active);
        let mut stmt=self.db.prepare_cached(&format!("SELECT {FIELDS} FROM docs WHERE project=?1 AND mem=1 AND (expires IS NULL OR expires>?2) AND (?3 IS NULL OR kind=?3) ORDER BY id DESC LIMIT ?4"))?;
        let out = stmt
            .query_map(params![p, now(), q.kind, q.k.unwrap_or(8)], row)?
            .map(|r| r.map(|h| h.brief(&[], 260)))
            .collect::<rusqlite::Result<_>>()?;
        Ok(pack(out, limit))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub question: String,
    pub tokens: Option<usize>,
}

fn intent(question: &str) -> String {
    let mut terms = words(question);
    terms.retain(|v| {
        !matches!(
            v.as_str(),
            "work"
                | "works"
                | "here"
                | "explain"
                | "about"
                | "tell"
                | "our"
                | "show"
                | "me"
                | "find"
                | "please"
                | "used"
                | "implemented"
                | "happen"
                | "happens"
        )
    });
    let mut extra = Vec::new();
    for group in [
        "authentication authenticate auth login signin session jwt oauth",
        "authorization authorize permissions permission roles access policy",
        "request route handler endpoint router middleware",
        "cache caching eviction ttl invalidate",
        "retry retries backoff timeout",
        "payment payments charge billing invoice",
        "password credential credentials",
        "storage persistence persist database sqlite",
        "deploy deployment rollout release",
        "indexing index builder extract parser",
        "ranking rank pagerank search retrieval",
    ] {
        if terms
            .iter()
            .any(|t| group.split_whitespace().any(|v| v == t))
        {
            extra.extend(group.split_whitespace().map(String::from))
        }
    }
    let mut seen = HashSet::new();
    let mut query = terms
        .into_iter()
        .chain(extra)
        .filter(|t| seen.insert(t.clone()))
        .take(16)
        .collect::<Vec<_>>()
        .join(" ");
    for w in exacts(question) {
        if w.contains('_') || w.contains('.') || w.chars().skip(1).any(char::is_uppercase) {
            query.push(' ');
            query.push_str(w);
        }
    }
    if query.trim().is_empty() {
        question.trim().to_string()
    } else {
        truncate(query.trim(), 2048).to_owned()
    }
}

/// Keep generic issue template labels out of the first few search terms.
/// The original question remains available for the full-text file map.
fn issue_terms(question: &str) -> String {
    question
        .split_whitespace()
        .filter(|word| {
            !matches!(
                word.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_ascii_lowercase()
                    .as_str(),
                "title"
                    | "feature"
                    | "request"
                    | "issue"
                    | "bug"
                    | "description"
                    | "problem"
                    | "summary"
                    | "steps"
                    | "expected"
                    | "actual"
                    | "behavior"
                    | "currently"
                    | "requirements"
                    | "must"
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// File search limits the number of distinct terms. Give requirements in
/// the middle of a long issue a vote of their own, even under a tight cap.
fn requirement_query(question: &str) -> String {
    let quoted = question
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|s| (2..=96).contains(&s.len()) && !s.contains('\n'))
        .take(12)
        .collect::<Vec<_>>()
        .join(" ");
    let bullets = question
        .lines()
        .map(str::trim_start)
        .filter(|s| s.starts_with("- ") || s.starts_with("* "))
        .collect::<Vec<_>>()
        .join(" ");
    let body = if bullets.is_empty() {
        let skip = question.split_whitespace().count() / 3;
        question
            .split_whitespace()
            .skip(skip)
            .take(48)
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        bullets
    };
    truncate(&format!("{quoted} {body}"), 2048).to_owned()
}

// Reciprocal rank fusion keeps high-ranked paths from each view near
// the front. A direct hit supersedes the same path offered as a neighbor.
fn fuse_paths(maps: &[String]) -> Vec<String> {
    let mut scores = BTreeMap::new();
    for map in maps {
        for (rank, line) in map.lines().enumerate() {
            if line == "No matches" || line.ends_with('…') {
                continue;
            }
            let key = line.strip_prefix('~').unwrap_or(line);
            let (score, label) = scores.entry(key).or_insert((0.0_f64, line));
            *score += 1.0 / (12 + rank) as f64;
            if line == key {
                *label = line;
            }
        }
    }
    let mut rows = scores.into_values().collect::<Vec<_>>();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    rows.into_iter().map(|(_, path)| path.to_string()).collect()
}

// A proposed API can look very similar to an existing implementation.
// Keep quoted calls and source identifiers separate in the evidence.
fn mentioned_calls(question: &str) -> Vec<&str> {
    let mut names = Vec::new();
    for span in question.split('`').skip(1).step_by(2) {
        let Some((callee, _)) = span.split_once('(') else {
            continue;
        };
        let name = callee.rsplit('.').next().unwrap_or_default().trim();
        if (3..=64).contains(&name.len())
            && name.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !names.contains(&name)
        {
            names.push(name);
            if names.len() == 6 {
                break;
            }
        }
    }
    names
}

fn similar_name(existing: &str, requested: &str) -> bool {
    let trim = |c| c == '_';
    let old = existing.trim_start_matches(trim);
    let new = requested.trim_start_matches(trim);
    if new.len() < 3 || existing == requested {
        return false;
    }
    old.strip_prefix(new).is_some_and(|rest| {
        rest.is_empty() || rest.starts_with('_') || rest.starts_with(char::is_uppercase)
    }) || old
        .strip_suffix(new)
        .is_some_and(|rest| rest.ends_with('_'))
}

impl Engine {
    fn name_differences(&self, question: &str, h: &Hit) -> Result<Vec<String>> {
        let names = mentioned_calls(question);
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.db.prepare_cached(
            "SELECT name,lo FROM docs WHERE project=? AND path=? AND mem=0
             AND kind IN ('function','method','class') ORDER BY lo,name LIMIT 512",
        )?;
        let local = stmt
            .query_map(params![h.p, h.path], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut rows = Vec::new();
        for name in names {
            if local.iter().any(|(n, _)| n == name) {
                continue;
            }
            if let Some((near, line)) = local.iter().find(|(n, _)| similar_name(n, name)) {
                rows.push(format!(
                    "Request mentions {name}(). Similar definition in {} at line {line} is {}(). Check the required interface.",
                    compact(&h.path), compact(near)
                ));
            }
        }
        Ok(rows)
    }

    // Configuration changes regularly travel with a schema or example.
    // Only follow directories of retrieved metadata in the same project.
    fn companion_files(&self, paths: &str) -> Result<String> {
        let mut dirs = HashSet::new();
        let mut near = self.db.prepare_cached(
            "SELECT path FROM docs WHERE project=?1 AND mem=0 AND kind='outline'
             AND substr(path,1,length(?2))=?2 AND instr(substr(path,length(?2)+1),'/')=0
             ORDER BY length(path),path LIMIT 8",
        )?;
        let mut siblings = Vec::new();
        for line in paths.lines().take(16) {
            let Some((project, path)) = line.split_once(' ') else {
                continue;
            };
            let Some((dir, file)) = path.rsplit_once('/') else {
                continue;
            };
            if file.contains("lock.")
                || project.starts_with('~')
                || !matches!(
                    file.rsplit('.').next(),
                    Some("yaml" | "yml" | "json" | "toml" | "ini" | "cue" | "xml")
                )
                || !dirs.insert((project, dir))
            {
                continue;
            }
            for row in near.query_map(params![project, format!("{dir}/")], |row| {
                row.get::<_, String>(0)
            })? {
                let sibling = row?;
                if sibling != path {
                    siblings.push(format!("~{project} {}", compact(&sibling)));
                }
            }
            if dirs.len() == 2 {
                break;
            }
        }
        Ok(siblings.join("\n"))
    }

    fn ask_paths(
        &self,
        question: &str,
        topic: &str,
        query: &str,
        symbols: &str,
        broad: bool,
        work: usize,
    ) -> Result<Vec<String>> {
        let mut maps = vec![(if broad { question } else { query }, !broad)];
        let tail;
        let requirements;
        if broad {
            let last = question
                .split_whitespace()
                .rev()
                .take(50)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" ");
            tail = truncate(&format!("{symbols} {last}"), 2048).to_owned();
            if !words(&tail).is_empty() {
                maps.push((&tail, true));
            }
            requirements = requirement_query(question);
            if !words(&requirements).is_empty() {
                maps.push((&requirements, true));
            }
        }
        let mut views = Vec::new();
        for (q, related) in maps {
            let found = self.files(Query {
                query: q.to_owned(),
                related,
                k: Some(if broad { 50 } else { 6 }),
                tokens: Some(if broad { work / 2 } else { (work / 5).max(80) }),
                ..Default::default()
            })?;
            views.push(found);
        }
        if broad {
            let neighbors = self.companion_files(&views[0])?;
            if !neighbors.is_empty() {
                views.push(neighbors);
            }
            if topic != question {
                views.push(self.files(Query {
                    query: topic.to_owned(),
                    k: Some(50),
                    tokens: Some(work / 2),
                    ..Default::default()
                })?);
            }
        }
        Ok(fuse_paths(&views))
    }

    /// Produce an extractive answer and navigable evidence from one SQLite snapshot.
    /// Identical input and snapshot give the same CLI and MCP text.
    pub fn ask(&self, q: Ask) -> Result<String> {
        let _snapshot = self.db.unchecked_transaction()?;
        let question = q.question.trim();
        // A long issue usually spans several files. Reserve room for a path
        // map and its graph neighbors while keeping individual lookups short.
        let broad = question.split_whitespace().take(42).count() >= 42;
        let limit = budget(q.tokens, if broad { 1800 } else { 640 })?;
        ensure!(
            !question.is_empty() && question.len() <= 2048,
            "provide a question of at most 2048 bytes"
        );
        let cleaned = issue_terms(question);
        let topic = if broad && !words(&cleaned).is_empty() {
            &cleaned
        } else {
            question
        };
        let query = intent(topic);
        let symbols = question
            .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
            .map(|t| t.trim_matches('.'))
            .filter(|t| {
                (3..=100).contains(&t.len())
                    && (t.contains(['_', '.']) || t.chars().skip(1).any(char::is_uppercase))
            })
            .take(12)
            .collect::<Vec<_>>()
            .join(" ");
        ensure!(
            !words(&query).is_empty(),
            "provide at least one meaningful term"
        );
        let work = limit.clamp(180, 1600);
        let mut ids = Vec::new();
        self.search_ranked(
            Query {
                query: if broad {
                    truncate(&format!("{symbols} {query}"), 2048).to_owned()
                } else {
                    query.clone()
                },
                k: Some(9),
                tokens: Some(work.max(1000)),
                detail: true,
                ..Default::default()
            },
            &mut ids,
        )?;
        let t = now();
        let mut results = vec![];
        for id in ids {
            if let Some(hit) = self.hit(id, t)? {
                results.push(hit)
            }
        }
        let mut paths = self.ask_paths(question, topic, &query, &symbols, broad, work)?;
        // Long reports mention environments and symptoms as well as the code
        // to change. Don't lead with a weak symbol match or amplify it via
        // inferred calls. Fall back to file navigation when evidence disagrees.
        if broad && !paths.is_empty() {
            results.retain(|h| {
                h.mem
                    || paths.iter().take(12).any(|path| {
                        path.split_once(' ')
                            .is_some_and(|(p, f)| p == h.p && f == h.path)
                    })
                    || (h.name.len() >= 4 && symbols.split_whitespace().any(|s| s == h.name))
            });
        }
        let mut out = vec![];
        let mut trail = None;
        let terms = words(&query);
        let memory = results.iter().find(|h| h.mem && h.kind != "code");
        let best = results
            .iter()
            .find(|h| !h.mem && !matches!(h.kind.as_str(), "file" | "outline"));
        let mut visited = HashSet::new();
        if let Some(note) = memory {
            visited.insert(note.id);
            out.push(
                format!(
                    "{} [#{} {} {} {}]",
                    truncate(&compact(&note.body), (work * 2).clamp(120, 480)),
                    note.id,
                    note.p,
                    compact(&note.name),
                    compact(&note.path)
                )
                .replace(" ]", "]"),
            );
        }
        if let Some(h) = best {
            out.push(h.brief(&terms, (work * 2).clamp(160, 480)));
            if broad {
                out.extend(self.name_differences(question, h)?);
            }
            let incoming = question.to_lowercase().contains("callers")
                || question.to_lowercase().contains("who calls");
            let trace = self.trace_seen(
                Trace {
                    id: h.id,
                    direction: Some(if incoming { "callers" } else { "both" }.into()),
                    depth: Some(2),
                    k: Some(4),
                    tokens: Some((work / 3).max(96)),
                },
                &mut visited,
            )?;
            if trace != "No matches" {
                trail = Some(trace);
            }
        }
        let mut picked = HashSet::new();
        for h in memory.into_iter().chain(best) {
            picked.insert((h.p.as_str(), h.path.as_str(), h.mem));
        }
        let mut others = vec![];
        for h in &results {
            if !visited.contains(&h.id) && picked.insert((h.p.as_str(), h.path.as_str(), h.mem)) {
                others.push(h.brief(&terms, 170));
            }
        }
        if !broad {
            out.extend(trail.take());
            out.extend(others.first().cloned());
        }
        paths.retain(|path| {
            !out.iter()
                .any(|s| path.split_once(' ').is_some_and(|(_, p)| s.contains(p)))
        });
        if !paths.is_empty() {
            let heading = if broad {
                "Likely files, ranked by relevance. Verify assumptions and edge cases against the source and tests."
            } else {
                "Files"
            };
            if broad && paths.len() > 8 {
                paths.insert(8, "Other matches".into());
            }
            out.push(format!(
                "{heading}\n{}",
                pack(
                    paths,
                    if broad {
                        work * 7 / 10
                    } else {
                        (work / 5).max(80)
                    }
                )
            ));
        }
        // A path list is more useful than an unrelated call chain for
        // broad issues. Keep explicit caller queries and short answers intact.
        if !broad || question.to_lowercase().contains("call") {
            out.extend(trail);
        }
        if broad {
            out.extend(others.into_iter().take(3));
        } else {
            out.extend(others.into_iter().skip(1));
        }
        Ok(pack(out, limit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_engine() -> Result<(tempfile::TempDir, Engine)> {
        let cache = tempfile::tempdir()?;
        let cfg = serde_json::from_value(serde_json::json!({
            "organization": "org", "principal": "reader", "active": "alpha",
            "projects": [{"id": "alpha", "team": "a"}, {"id": "beta", "team": "b"}],
            "cache": cache.path(), "objects": ""
        }))?;
        Ok((cache, Engine::with_config(cfg, false)?))
    }

    #[test]
    fn fts_filters_before_the_candidate_limit() -> Result<()> {
        let (_cache, engine) = test_engine()?;
        engine.db.execute_batch(
            "WITH RECURSIVE candidates(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM candidates WHERE n<72)
             INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints,expires)
             SELECT 'alpha',1,n,'decision','','',0,0,'checkout','',9223372036854775807 FROM candidates;
             INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints)
             VALUES('beta',1,'live','fact','','',0,0,'checkout','');",
        )?;
        let search = |project: Option<&str>, kind: Option<&str>| {
            engine.search(Query {
                query: "checkout".into(),
                k: Some(1),
                project: project.map(str::to_owned),
                kind: kind.map(str::to_owned),
                ..Default::default()
            })
        };
        let unfiltered = search(None, None)?;
        assert!(unfiltered.contains("uid=1 "));
        let next = engine.search(Query {
            query: "checkout".into(),
            k: Some(2),
            exclude: vec![1],
            tokens: Some(120),
            ..Default::default()
        })?;
        assert!(!next.contains("uid=1 "));
        assert!(next.contains("uid=2 ") && next.contains("uid=3 "));
        assert_eq!(unfiltered, search(None, Some("memory"))?);
        assert!(search(Some("beta"), None)?.contains("uid=live "));
        assert!(search(None, Some("fact"))?.contains("uid=live "));

        engine
            .db
            .execute("UPDATE docs SET expires=? WHERE project='alpha'", [now()])?;
        assert!(search(None, None)?.contains("uid=live "));
        Ok(())
    }

    #[test]
    fn fts_cache_tracks_the_read_snapshot() -> Result<()> {
        let (_cache, engine) = test_engine()?;
        let writer = Engine::with_config(engine.cfg.clone(), false)?;
        let insert = |db: &Connection, uid: &str| {
            db.execute(
                "INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints)
                 VALUES ('alpha',1,?,'episode','','',0,0,'routing','')",
                [uid],
            )
        };
        let search = || {
            engine.search(Query {
                query: "routing".into(),
                ..Default::default()
            })
        };
        insert(&engine.db, "one")?;
        insert(&engine.db, "two")?;
        let pinned = engine.db.unchecked_transaction()?;
        let initial = search()?;
        assert_eq!(engine.fts_cache.borrow().entries.len(), 1);
        insert(&writer.db, "external")?;
        assert_eq!(search()?, initial);
        pinned.commit()?;
        assert!(search()?.contains("uid=external "));

        insert(&engine.db, "local")?;
        let committed = search()?;
        assert!(committed.contains("uid=local "));
        let tx = engine.db.unchecked_transaction()?;
        insert(&tx, "transient")?;
        assert!(search()?.contains("uid=transient "));
        tx.rollback()?;
        assert_eq!(search()?, committed);
        assert_eq!(engine.fts_cache.borrow().entries[0].1.len(), 4);
        Ok(())
    }

    #[test]
    fn fts_cache_crosses_deadlines_in_both_directions() -> Result<()> {
        let (_cache, engine) = test_engine()?;
        engine.db.execute_batch(
            "INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints,expires) VALUES
             ('alpha',1,'one','episode','','',0,0,'routing','',100),
             ('alpha',1,'two','episode','','',0,0,'routing','',200),
             ('alpha',1,'three','episode','','',0,0,'routing','',200),
             ('alpha',1,'four','episode','','',0,0,'routing','',NULL),
             ('alpha',1,'five','episode','','',0,0,'routing','',NULL);",
        )?;
        let tx = engine.db.unchecked_transaction()?;
        let mut cache = engine.fts_cache.borrow_mut();
        for time in [99, 100, 199, 200, 201, 100, 99] {
            let filter = Filter::default();
            let expected = filtered_candidates(&tx, "routing", time, &filter)?;
            cache.refresh(&tx, time)?;
            assert_eq!(
                cache.candidates(&tx, &["routing".into()], &filter, time)?,
                expected
            );
            assert_eq!(cache.entries.len(), 1);
        }
        Ok(())
    }

    #[test]
    fn fts_cache_is_bounded_and_refreshes_recency() -> Result<()> {
        let (_cache, engine) = test_engine()?;
        engine.db.execute_batch(
            "INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints) VALUES
             ('alpha',1,'one','episode','','',0,0,'routing',''),
             ('alpha',1,'two','episode','','',0,0,'routing','');",
        )?;
        let query = |i| {
            engine.search(Query {
                query: format!("routing term{i}"),
                ..Default::default()
            })
        };
        for i in 0..FtsCache::CAPACITY {
            query(i)?;
        }
        query(0)?;
        query(FtsCache::CAPACITY)?;
        let cache = engine.fts_cache.borrow();
        assert_eq!(cache.entries.len(), FtsCache::CAPACITY);
        assert!(cache.entries[1].0.ends_with("\"term0\""));
        assert!(
            !cache
                .entries
                .iter()
                .any(|(key, _)| key.ends_with("\"term1\""))
        );
        Ok(())
    }

    #[test]
    fn distinguish_requested_calls_from_similar_names() {
        assert_eq!(
            mentioned_calls("Discuss `store.find(id)` and `find(0)` then `_send()`"),
            ["find", "_send"]
        );
        assert!(similar_name("find_customer", "find"));
        assert!(similar_name("findCustomer", "find"));
        assert!(similar_name("_send", "send"));
        assert!(!similar_name("finder", "find"));
        assert!(!similar_name("find", "find"));
        assert!(!similar_name("findItem", "___"));
    }

    #[test]
    fn separate_issue_fields_and_fuse_direct_evidence() {
        let issue = "# Title: Resolve wrong selection\n- Route via `selectNode` before fallback.";
        assert_eq!(
            issue_terms(issue),
            "# Resolve wrong selection - Route via `selectNode` before fallback."
        );
        assert!(requirement_query(issue).starts_with("selectNode - Route"));
        let paths = fuse_paths(&[
            "api first.rs\n~api shared.rs\napi partial…".into(),
            "api shared.rs\n~ui first.rs".into(),
            "No matches".into(),
        ]);
        assert_eq!(paths, ["api shared.rs", "api first.rs", "~ui first.rs"]);
    }

    #[test]
    fn requirement_query_is_utf8_bounded() {
        let text = format!("Bug in `{}`\n- {}", "配".repeat(30), "界".repeat(646));
        assert!(text.len() <= 2048);
        let focused = requirement_query(&text);
        assert!(focused.starts_with("配") && focused.len() <= 2048);
    }

    #[test]
    fn shortcuts_match_a_full_scan() -> Result<()> {
        let (_cache, engine) = test_engine()?;
        // Skewed words, uneven lengths, and two projects whose documents interleave.
        engine.db.execute_batch(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<24000)
             INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints)
             SELECT iif(i%50=0,'beta','alpha'),1,i,'fact','','',0,0,
                 'always'||iif(i%5<3,' often','')||iif(i%7=0,' some some','')
                 ||iif(i%61=0,' few','')||iif(i%997=0,' rare rare','')||iif(i%2,'',' z'||(i*37%4001))
                 ||substr(' p p p p p p p p p p',1,2*(i*7%11)),'' FROM n",
        )?;
        let tx = engine.db.unchecked_transaction()?;
        let words = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let mut shortened = 0;
        for query in [
            "always few",
            "always often few",
            "some few often always",
            "rare always",
            "rare few some always often",
            "always often",
            "some z74 always",
            "missing always",
            "p some few",
        ] {
            let terms = words(query);
            let mut cache = FtsCache::default();
            cache.refresh(&tx, 0)?;
            let sql = "SELECT ft.rowid,bm25(ft,10,4,2,1) AS s FROM ft WHERE ft MATCH ?
                 ORDER BY s,ft.rowid LIMIT ?";
            let expected = tx
                .prepare(sql)?
                .query_map(params![any(&terms), WINDOW], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(i64, f64)>>>()?;
            let found = cache.candidates(&tx, &terms, &Filter::default(), 0)?;
            assert_eq!(found, expected, "{query}");
            let least = -expected[WINDOW - 1].1;
            shortened += usize::from(cache.rare(&tx, &terms, least)?.is_some());
            let filter = Filter {
                projects: Some(r#"["beta"]"#.into()),
                kind: None,
            };
            let expected = tx
                .prepare(
                    "SELECT ft.rowid,bm25(ft,10,4,2,1) AS s FROM ft JOIN docs d ON d.id=ft.rowid
                     WHERE ft MATCH ? AND d.project='beta' ORDER BY s,ft.rowid LIMIT ?",
                )?
                .query_map(params![any(&terms), WINDOW], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(i64, f64)>>>()?;
            assert_eq!(cache.candidates(&tx, &terms, &filter, 0)?, expected);
        }
        assert!(shortened >= 3, "{shortened}");
        Ok(())
    }

    #[test]
    fn seats_keep_other_documents_in_place() {
        // Members are above 10. Members 13 and 14 are outside the group's own order.
        let member = |id| id > 10;
        assert_eq!(
            seat(vec![1, 13, 2, 11, 14], &[12, 11], member),
            [1, 12, 2, 11, 13, 14]
        );
        assert_eq!(seat(vec![1, 2], &[12], member), [1, 2, 12]);
        assert_eq!(seat(vec![], &[12, 11], member), [12, 11]);
    }

    #[test]
    fn a_note_does_not_change_snippet_order() -> Result<()> {
        let (_cache, engine) = test_engine()?;
        let insert = |mem_kind: &str, body: &str| {
            engine.db.execute(
                "INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints)
                 VALUES('alpha',1,(SELECT count(*) FROM docs),?,'','',0,0,?,'')",
                [mem_kind, body],
            )
        };
        for body in [
            "def load(path): return open(path).read()",
            "def load_rows(path): return list(csv.reader(open(path)))",
            "def size(path): return os.path.getsize(path)",
            "def parse(text): return json.loads(text)",
        ] {
            insert("code", body)?;
        }
        insert("decision", "The path to load rows from is fixed.")?;
        let query = || Query {
            query: "load csv rows from a path".into(),
            ..Default::default()
        };
        let mut found = Vec::new();
        engine.search_ranked(query(), &mut found)?;
        assert!(found.contains(&5));
        found.retain(|id| *id != 5);
        let profile =
            engine
                .snippets
                .borrow_mut()
                .best(&engine, (0, 0), &query().query, 8, |_| true, 0)?;
        assert_eq!(found, profile);
        Ok(())
    }

    #[test]
    fn sinks_restart() {
        let p = walk(&vec![vec![(1, 1.)], vec![], vec![]], &[1., 0., 0.], 0.5);
        assert!((p[0] - 2. / 3.).abs() < 1e-6 && p[2] == 0.);
    }
    #[test]
    fn unicode_limit() {
        for n in 48..60 {
            assert!(tokens::ends(&clip(&"😀苹果مرحبا🐚".repeat(40), n), usize::MAX).len() <= n)
        }
    }
}
