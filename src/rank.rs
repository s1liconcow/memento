use crate::engine::{Config, Engine, now, split, truncate};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, Row, params};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use tiktoken_rs::o200k_base_singleton;

type Graph = Vec<Vec<(usize, f64)>>;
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
    let mut out = Vec::new();
    for term in split(s).split_whitespace() {
        if term.len() <= 1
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
pub fn count(s: &str) -> usize {
    o200k_base_singleton().encode_ordinary(s).len()
}
/// Bound the actual UTF-8 response, including locators, separators and truncation markers.
pub fn clip(s: &str, limit: usize) -> String {
    let enc = o200k_base_singleton();
    let tokens = enc.encode_ordinary(s);
    if tokens.len() <= limit {
        return s.into();
    }
    let mut n = limit.saturating_sub(2);
    while n > 0 {
        if let Ok(mut text) = enc.decode(tokens[..n].to_vec()) {
            text.push('…');
            if count(&text) <= limit {
                return text;
            }
        }
        n -= 1;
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
    fn allowed(&self, q: &Query, h: &Hit) -> bool {
        if q.project.as_ref().is_some_and(|p| *p != h.p) {
            return false;
        }
        let scope = match q.scope.as_deref() {
            Some("project") => self.cfg.active == h.p,
            Some("team") => {
                self.cfg.project(&self.cfg.active).unwrap().team
                    == self.cfg.project(&h.p).unwrap().team
            }
            _ => true,
        };
        scope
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
            let sql = if forward {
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
                SELECT path FROM neighbor JOIN docs ON id=n WHERE path<>? AND project=?1 GROUP BY path ORDER BY count(*) DESC,path LIMIT 4")?;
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
        self.search_ranked(q, &mut Vec::new())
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
        if self.cfg.projects.len() == 1
            && matches!(q.kind.as_deref(), None | Some("all" | "memory" | "code"))
            && let Some(ids) =
                self.snippets
                    .borrow_mut()
                    .top(self, query, q.k.unwrap_or(8), &q.exclude, time)?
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
        let mut lex = terms.clone();
        let mut exact = HashSet::new();
        let mut lookup=self.db.prepare_cached("SELECT id FROM docs WHERE name=? COLLATE NOCASE AND (expires IS NULL OR expires>?) ORDER BY (project=?) DESC,id LIMIT 24")?;
        for w in exacts(query) {
            let parts = words(w);
            if parts.is_empty() && w != query {
                continue;
            }
            let raw = w.to_lowercase();
            if w.chars().all(|c| c.is_alphanumeric()) && !lex.contains(&raw) {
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
        if !lex.is_empty() {
            let matcher = lex
                .iter()
                .map(|w| format!("\"{w}\""))
                .collect::<Vec<_>>()
                .join(" OR ");
            // Restrict FTS candidates before LIMIT. Narrow project/team queries must not
            // disappear under more numerous matches in another department.
            let project_filter = self.project_filter(&q)?;
            let mut stmt=self.db.prepare_cached("SELECT ft.rowid FROM ft JOIN docs d ON d.id=ft.rowid WHERE ft MATCH ?1
                 AND (expires IS NULL OR expires>?2) AND (?3 IS NULL OR project IN (SELECT value FROM json_each(?3)))
                 AND (?4 IS NULL OR ?4='all' OR (?4='code' AND (mem=0 OR kind='code')) OR (?4='memory' AND mem=1) OR (?4 NOT IN ('code','memory') AND kind=?4))
                 ORDER BY bm25(ft,10,4,2,1),ft.rowid LIMIT 72")?;
            let mut rows = stmt.query(params![matcher, time, project_filter, q.kind])?;
            let mut i = 0.;
            while let Some(r) = rows.next()? {
                *scores.entry(r.get(0)?).or_default() += 12. / (12. + i);
                i += 1.;
            }
        }
        if let Some(model) = &self.model {
            for (i, (id, cos)) in model
                .nearest(&self.db, query, time, 60)?
                .into_iter()
                .enumerate()
            {
                if cos >= 0.42 || scores.contains_key(&id) {
                    *scores.entry(id).or_default() += 0.8 * cos * 16. / (16. + i as f64);
                }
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

impl Engine {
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
        let query = intent(question);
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
        let mut maps = vec![(if broad { question } else { &query }, !broad)];
        let tail;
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
        }
        let mut seen_paths = HashSet::new();
        let mut paths = Vec::new();
        for (q, related) in maps {
            let found = self.files(Query {
                query: q.to_owned(),
                related,
                k: Some(if broad { 50 } else { 6 }),
                tokens: Some(if broad { work / 2 } else { (work / 5).max(80) }),
                ..Default::default()
            })?;
            if found != "No matches" {
                for path in found.lines() {
                    if !path.ends_with('…')
                        && seen_paths.insert(path.trim_start_matches('~').to_owned())
                        && !out
                            .iter()
                            .any(|s| path.split_once(' ').is_some_and(|(_, p)| s.contains(p)))
                    {
                        paths.push(path.to_owned());
                    }
                }
            }
        }
        if !paths.is_empty() {
            out.push(format!(
                "Files\n{}",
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
        out.extend(trail);
        if broad {
            out.extend(others.first().cloned());
        }
        out.extend(others.into_iter().skip(1));
        Ok(pack(out, limit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sinks_restart() {
        let p = walk(&vec![vec![(1, 1.)], vec![], vec![]], &[1., 0., 0.], 0.5);
        assert!((p[0] - 2. / 3.).abs() < 1e-6 && p[2] == 0.);
    }
    #[test]
    fn unicode_limit() {
        for n in 48..60 {
            assert!(count(&clip(&"😀苹果مرحبا🐚".repeat(40), n)) <= n)
        }
    }
}
