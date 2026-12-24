//! Soft links are computed entirely inside a principal's authorized SQLite view.
use crate::engine::{Config, Engine, now};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Serialize)]
pub struct Link {
    pub project: String,
    pub reason: String,
    pub strength: f64,
}
pub type Links = BTreeMap<String, Vec<Link>>;

pub fn imports(source: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for line in source.lines().map(str::trim) {
        let part = if let Some((_, tail)) = line.split_once("require(") {
            tail
        } else if line.starts_with("import ")
            || line.starts_with("pub use ")
            || line.starts_with("use ")
            || line.starts_with("from ")
            || line.starts_with("#include ")
        {
            line.split_once(" from ").map_or(line, |(_, p)| p)
        } else {
            continue;
        };
        for name in part.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')) {
            if (3..=100).contains(&name.len())
                && !matches!(
                    name,
                    "use"
                        | "from"
                        | "import"
                        | "pub"
                        | "std"
                        | "lib"
                        | "include"
                        | "require"
                        | "crate"
                        | "super"
                        | "self"
                        | "type"
                        | "github"
                        | "com"
                        | "src"
                )
            {
                names.insert(name.to_ascii_lowercase().replace('_', "-"));
            }
            if names.len() >= 128 {
                return names;
            }
        }
    }
    names
}

/// Active memories in ID order, each with the position of its project in the view.
struct Memories(Vec<(i64, u32)>);
impl Memories {
    fn load(c: &Connection, cfg: &Config, t: i64) -> Result<Self> {
        let expired = c
            .prepare("SELECT id FROM docs WHERE expires<=?")?
            .query_map([t], |r| r.get(0))?
            .collect::<rusqlite::Result<HashSet<i64>>>()?;
        let mut all = Vec::new();
        let mut stmt = c.prepare("SELECT id FROM docs WHERE project=? AND mem=1")?;
        for (i, project) in cfg.projects.iter().enumerate() {
            for id in stmt.query_map([&project.id], |r| r.get(0))? {
                let id = id?;
                if !expired.contains(&id) {
                    all.push((id, i as u32));
                }
            }
        }
        all.sort_unstable();
        Ok(Self(all))
    }

    /// Visit each word that memories of at most `limit` projects hold, in order, with
    /// those projects. `sql` lists words after a given one with their documents.
    fn shared(
        &self,
        c: &Connection,
        sql: &str,
        limit: usize,
        mut visit: impl FnMut(&str, &[u32]),
    ) -> Result<()> {
        let mut stmt = c.prepare(sql)?;
        let mut word = String::new();
        loop {
            let mut projects = Vec::with_capacity(limit + 1);
            let mut rows = stmt.query([&word])?;
            // A common word can have many documents. Start again after it instead.
            let skip = loop {
                let Some(r) = rows.next()? else {
                    break false;
                };
                let next = r.get_ref(0)?.as_str()?;
                if next != word {
                    if !projects.is_empty() {
                        visit(&word, &projects);
                        projects.clear();
                    }
                    word.clear();
                    word.push_str(next);
                }
                let id: i64 = r.get(1)?;
                if let Ok(i) = self.0.binary_search_by_key(&id, |(id, _)| *id) {
                    let project = self.0[i].1;
                    if !projects.contains(&project) {
                        if projects.len() == limit {
                            break true;
                        }
                        projects.push(project);
                    }
                }
            };
            if !skip {
                if !projects.is_empty() {
                    visit(&word, &projects);
                }
                return Ok(());
            }
        }
    }
}

fn infer(c: &Connection, cfg: &Config, t: i64) -> Result<Links> {
    // Do not infer a dependency merely because two repositories both use e.g. React.
    let mut scores = BTreeMap::<(String, String), (f64, f64, String)>::new();
    let mut add = |a: String, b: String, weight: f64, reason: String| {
        if a == b {
            return;
        }
        let entry = scores.entry((a, b)).or_default();
        entry.0 = (entry.0 + weight).min(9.);
        if weight > entry.1 {
            entry.1 = weight;
            entry.2 = reason;
        }
    };
    let mut stmt=c.prepare("SELECT r.project,d.project,substr(r.key,1,2),min(d.name),count(*) FROM resolved r JOIN docs d ON d.id=r.dst WHERE d.project<>r.project GROUP BY 1,2,3")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let kind: String = r.get(2)?;
        let score = if kind == "s:" { 6.0 } else { 2.5 };
        let count: i64 = r.get(4)?;
        add(
            r.get(0)?,
            r.get(1)?,
            score + (count as f64).log2().min(2.),
            format!(
                "{} {}",
                if kind == "s:" {
                    "SCIP reference"
                } else {
                    "unique call"
                },
                r.get::<_, String>(3)?
            ),
        );
    }
    let mut stmt=c.prepare("SELECT DISTINCT a.project,p.id FROM module_refs a JOIN project_names p ON p.token=a.token WHERE a.project<>p.id")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        add(r.get(0)?, r.get(1)?, 4., "import".into())
    }
    let mut stmt=c.prepare("SELECT DISTINCT d.project,p.id FROM topic m JOIN project_names p ON p.token=m.term JOIN docs d ON d.id=m.doc WHERE d.project<>p.id AND (d.expires IS NULL OR d.expires>?)")?;
    let mut rows = stmt.query([t])?;
    while let Some(r) = rows.next()? {
        add(r.get(0)?, r.get(1)?, 3., "memory names project".into())
    }
    let memories = Memories::load(c, cfg, t)?;
    // Memories of a few projects that name the same identifier.
    let mut named = Vec::new();
    let mut pairs = BTreeMap::<(u32, u32), String>::new();
    memories.shared(
        c,
        "SELECT name,src FROM mentions WHERE name>? AND length(name)>=7 ORDER BY name,src",
        8,
        |name, projects| {
            for &a in projects {
                named.push((a, name.to_owned()));
                for &b in projects {
                    // Names arrive in order, so the first one is the smallest.
                    pairs.entry((a, b)).or_insert_with(|| name.to_owned());
                }
            }
        },
    )?;
    let id = |project: u32| cfg.projects[project as usize].id.clone();
    for ((a, b), name) in pairs {
        add(id(a), id(b), 2., format!("memory identifier {name}"));
    }
    // One project defines the identifier that a memory elsewhere names.
    let defined = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM bindings WHERE key>='n:' AND key<'n;')",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    if defined {
        let mut owner = c.prepare(
            "SELECT min(project) FROM bindings WHERE key='n:'||? HAVING count(distinct project)=1",
        )?;
        named.sort();
        for (project, name) in named {
            if let Some(other) = owner
                .query_row([&name], |r| r.get::<_, String>(0))
                .optional()?
            {
                add(id(project), other, 2., format!("memory identifier {name}"));
            }
        }
    }
    // Reward distinctive shared vocabulary only after two independent overlaps.
    let mut common = BTreeMap::<(u32, u32), usize>::new();
    memories.shared(
        c,
        "SELECT term,doc FROM topic WHERE term>? ORDER BY term,doc",
        6,
        |_, projects| {
            for &a in projects {
                for &b in projects {
                    *common.entry((a, b)).or_default() += 1;
                }
            }
        },
    )?;
    for ((a, b), n) in common {
        if n >= 2 {
            let weight = (n as f64 * 0.7).min(2.5);
            add(id(a), id(b), weight, format!("{n} shared memory terms"));
        }
    }
    let mut found = Links::new();
    for ((a, project), (strength, _, reason)) in scores {
        found.entry(a).or_default().push(Link {
            project,
            strength,
            reason,
        });
    }
    for links in found.values_mut() {
        links.sort_by(|a, b| {
            b.strength
                .total_cmp(&a.strength)
                .then(a.project.cmp(&b.project))
        });
        links.truncate(32);
    }
    Ok(found)
}
impl Engine {
    pub fn refresh_rank(&mut self) -> Result<()> {
        if self.cfg.projects.len() < 2 {
            return Ok(());
        }
        let stamp = (
            self.db.total_changes(),
            self.db
                .query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))?,
        );
        let t = now();
        if self.rank_stamp == Some(stamp) && self.rank_expiry > t {
            return Ok(());
        }
        let tx = self.db.unchecked_transaction()?;
        let related = infer(&tx, &self.cfg, t)?;
        self.rank_expiry = tx.query_row(
            "SELECT coalesce(min(expires),9223372036854775807) FROM docs WHERE expires>?",
            [t],
            |r| r.get(0),
        )?;
        self.priors = crate::rank::project_rank(&self.cfg, &related);
        self.links = related;
        self.rank_stamp = Some(stamp);
        Ok(())
    }
    pub fn linked(&self, a: &str, b: &str) -> bool {
        self.links
            .get(a)
            .is_some_and(|links| links.iter().any(|l| l.project == b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    /// The same links as plain SQL over whole tables: (project, other, reason, strength).
    fn expected(c: &Connection, t: i64) -> Result<BTreeMap<(String, String), (f64, String)>> {
        let mut out = BTreeMap::<(String, String), (f64, f64, String)>::new();
        let mut add = |a: String, b: String, weight: f64, reason: String| {
            if a != b {
                let e = out.entry((a, b)).or_default();
                e.0 = (e.0 + weight).min(9.);
                if weight > e.1 {
                    (e.1, e.2) = (weight, reason);
                }
            }
        };
        let mut names = c.prepare(
            "WITH refs AS (SELECT m.name,min(d.project) AS project FROM mentions m JOIN docs d ON d.id=m.src WHERE d.mem=1 AND length(m.name)>=7 AND (expires IS NULL OR expires>?) GROUP BY m.name,d.project),
    rare AS (SELECT name FROM refs GROUP BY name HAVING count(*)<=8)
    SELECT a.project,b.project,min(a.name) FROM rare JOIN refs a USING(name) JOIN refs b USING(name) WHERE a.project<>b.project GROUP BY 1,2
    UNION ALL
    SELECT a.project,min(b.project),min(a.name) FROM refs a JOIN bindings b ON b.key='n:'||a.name JOIN rare r ON r.name=a.name GROUP BY a.project,a.name HAVING count(distinct b.project)=1",
        )?;
        let mut rows = names.query([t])?;
        while let Some(r) = rows.next()? {
            let name: String = r.get(2)?;
            add(
                r.get(0)?,
                r.get(1)?,
                2.,
                format!("memory identifier {name}"),
            );
        }
        let mut terms = c.prepare(
            "WITH keys AS MATERIALIZED (
        SELECT term,project FROM topic JOIN docs ON doc=id WHERE expires IS NULL OR expires>? GROUP BY term,project
    ), rare AS (SELECT term FROM keys GROUP BY term HAVING count(*) BETWEEN 2 AND 6)
    SELECT a.project,b.project,count(*) FROM rare JOIN keys a USING(term) JOIN keys b USING(term)
    WHERE a.project<>b.project GROUP BY 1,2 HAVING count(*)>=2",
        )?;
        let mut rows = terms.query([t])?;
        while let Some(r) = rows.next()? {
            let n: i64 = r.get(2)?;
            let weight = (n as f64 * 0.7).min(2.5);
            add(
                r.get(0)?,
                r.get(1)?,
                weight,
                format!("{n} shared memory terms"),
            );
        }
        Ok(out.into_iter().map(|(k, v)| (k, (v.0, v.2))).collect())
    }

    #[test]
    fn links_match_whole_table_queries() -> Result<()> {
        let cache = tempfile::tempdir()?;
        let projects: Vec<_> = (0..14)
            .map(|i| serde_json::json!({"id":format!("p{i:02}"),"team":"t"}))
            .collect();
        let cfg = serde_json::from_value(serde_json::json!({
            "organization":"o","principal":"u","active":"p03","projects":projects,
            "cache":cache.path(),"objects":""
        }))?;
        let e = Engine::with_config(cfg, false)?;
        let mut state = 7u64;
        let mut random = |n: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % n
        };
        for i in 0..600 {
            // Low numbers are common words, high ones appear in a few projects.
            let (word, name) = (random(20) * random(20), random(12) * random(12));
            let doc = e.db.query_row(
                "INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints,expires)
                 VALUES(?,?,?,'fact','','',0,0,'','',?) RETURNING id",
                params![
                    format!("p{:02}", random(14)),
                    random(8) > 0,
                    i,
                    (random(5) == 0).then_some(90 + random(20) as i64)
                ],
                |r| r.get::<_, i64>(0),
            )?;
            e.db.execute(
                "INSERT INTO topic VALUES(?,?)",
                params![doc, format!("word{word}")],
            )?;
            let name = if name % 9 == 0 {
                format!("S{name}")
            } else {
                format!("Symbol{name}")
            };
            e.db.execute("INSERT INTO mentions VALUES(?,?)", params![doc, name])?;
            if random(6) == 0 {
                e.db.execute(
                    "INSERT OR IGNORE INTO bindings SELECT project,'n:Symbol'||?,id FROM docs WHERE id=?",
                    params![random(100), doc],
                )?;
            }
        }
        // Code documents never name shared topics.
        e.db.execute(
            "DELETE FROM topic WHERE doc IN (SELECT id FROM docs WHERE mem=0)",
            [],
        )?;
        let mut found = BTreeMap::new();
        for (a, links) in infer(&e.db, &e.cfg, 100)? {
            for l in links {
                found.insert((a.clone(), l.project), (l.strength, l.reason));
            }
        }
        let expected = expected(&e.db, 100)?;
        assert!(expected.len() > 50, "{}", expected.len());
        assert_eq!(found, expected);
        Ok(())
    }
}
