//! Soft links are computed entirely inside a principal's authorized SQLite view.
use crate::engine::{Engine, now};
use anyhow::Result;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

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

fn infer(c: &Connection, t: i64) -> Result<Links> {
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
    let mut stmt=c.prepare("WITH refs AS (SELECT m.name,min(d.project) AS project FROM mentions m JOIN docs d ON d.id=m.src WHERE d.mem=1 AND length(m.name)>=7 AND (expires IS NULL OR expires>?) GROUP BY m.name,d.project),
    rare AS (SELECT name FROM refs GROUP BY name HAVING count(*)<=8)
    SELECT a.project,b.project,min(a.name) FROM rare JOIN refs a USING(name) JOIN refs b USING(name) WHERE a.project<>b.project GROUP BY 1,2
    UNION ALL
    SELECT a.project,min(b.project),min(a.name) FROM refs a JOIN bindings b ON b.key='n:'||a.name JOIN rare r ON r.name=a.name GROUP BY a.project,a.name HAVING count(distinct b.project)=1")?;
    let mut rows = stmt.query([t])?;
    while let Some(r) = rows.next()? {
        add(
            r.get(0)?,
            r.get(1)?,
            2.,
            format!("memory identifier {}", r.get::<_, String>(2)?),
        )
    }
    // Reward distinctive shared vocabulary only after two independent overlaps.
    let mut stmt=c.prepare("WITH keys AS MATERIALIZED (
        SELECT term,project FROM topic JOIN docs ON doc=id WHERE expires IS NULL OR expires>? GROUP BY term,project
    ), rare AS (SELECT term FROM keys GROUP BY term HAVING count(*) BETWEEN 2 AND 6)
    SELECT a.project,b.project,count(*) FROM rare JOIN keys a USING(term) JOIN keys b USING(term)
    WHERE a.project<>b.project GROUP BY 1,2 HAVING count(*)>=2")?;
    let mut rows = stmt.query([t])?;
    while let Some(r) = rows.next()? {
        let n: i64 = r.get(2)?;
        add(
            r.get(0)?,
            r.get(1)?,
            (n as f64 * 0.7).min(2.5),
            format!("{n} shared memory terms"),
        )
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
        let related = infer(&tx, t)?;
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
