//! Memento's resident code profile for saved snippets. It answers alone in a view that
//! holds nothing else. Mixed views use it to order the snippets among other documents.
use crate::{
    engine::{Engine, split},
    rank::Version,
};
use anyhow::Result;
use rusqlite::Connection;
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
static STOP: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    "a about am an and are as at be been being but by can could did do does for from had has have having he her here hers him his how i if in into is it its just me my of on or our she so some than that the their them then there these they this those to us was we were what when where which who whom why will with would you your s t m ve ll re d".split_whitespace().collect()
});
static ALIASES: LazyLock<HashMap<String, HashSet<String>>> = LazyLock::new(|| {
    let mut all = HashMap::<String, HashSet<String>>::new();
    for group in include_str!("aliases.txt").lines() {
        let words: Vec<_> = group.split_whitespace().map(stem).collect();
        for w in &words {
            all.entry(w.clone())
                .or_default()
                .extend(words.iter().filter(|x| *x != w).cloned());
        }
    }
    all
});
pub fn is_stop(word: &str) -> bool {
    STOP.contains(word)
}
fn stem(s: &str) -> String {
    if s.len() < 4 || !s.bytes().all(|x| x.is_ascii_alphabetic()) {
        return s.to_string();
    }
    if let Some(root) = s.strip_suffix("ies")
        && s.len() > 4
    {
        return format!("{root}y");
    }
    if ["sses", "shes", "ches", "xes", "zes"]
        .iter()
        .any(|t| s.ends_with(t))
    {
        return s[..s.len() - 2].into();
    }
    let mut w = s;
    if w.ends_with('s') && !["ss", "us", "is", "ous"].iter().any(|t| w.ends_with(t)) {
        w = &w[..w.len() - 1];
    }
    if w.len() > 5
        && let Some(root) = w.strip_suffix("ing").or_else(|| w.strip_suffix("ed"))
    {
        w = root;
        let n = w.len();
        let b = w.as_bytes();
        if n > 2 && b[n - 1] == b[n - 2] && !b"slz".contains(&b[n - 1]) {
            w = &w[..n - 1];
        }
    }
    if w.len() > 3 && w.ends_with('e') {
        w = &w[..w.len() - 1];
    }
    w.to_owned()
}
fn tokens(text: &str) -> Vec<String> {
    let words = split(text);
    let items: Vec<_> = words
        .split_whitespace()
        .filter(|s| s.len() <= 96 && !STOP.contains(s))
        .map(stem)
        .collect();
    if items.is_empty() {
        words.split_whitespace().take(8).map(stem).collect()
    } else {
        items
    }
}
pub fn fields(body: &str) -> (&str, &str) {
    let s = body.trim_start();
    let s = s.strip_prefix("async ").unwrap_or(s);
    let mut parts = s.split_whitespace();
    let language = match parts.next().unwrap_or_default() {
        "def" => "python",
        "func" => "go",
        "function" => "javascript",
        "fn" => "rust",
        "class" => "class",
        _ => return ("", ""),
    };
    (
        language,
        parts
            .next()
            .unwrap_or_default()
            .split(['(', '<', ':'])
            .next()
            .unwrap_or_default(),
    )
}
/// Rows that the snippet profile covers. They have no key, deadline or symbol graph.
macro_rules! snippet {
    () => {
        "mem=1 AND kind='code' AND name='' AND expires IS NULL"
    };
}
#[derive(Default)]
pub struct Snippets {
    stamp: Option<Version>,
    /// The view holds nothing else, so this profile can answer a search alone.
    pure: bool,
    ids: Vec<i64>,
    /// For each snippet, a position in `projects`.
    owner: Vec<usize>,
    projects: Vec<String>,
    post: HashMap<String, Vec<(usize, f32)>>,
    languages: HashMap<String, usize>,
}
impl Snippets {
    fn refresh(&mut self, db: &Connection, version: Version) -> Result<()> {
        if self.stamp == Some(version) {
            return Ok(());
        }
        self.stamp = None;
        // Documents never change in place and IDs are not reused, so only new ones
        // need reading unless some of the known ones are gone.
        self.load(db)?;
        let live: usize = db
            .prepare_cached(concat!(
                "SELECT count(*) FROM docs INDEXED BY snippets WHERE ",
                snippet!()
            ))?
            .query_row([], |r| r.get(0))?;
        if live != self.ids.len() {
            *self = Self::default();
            self.load(db)?;
        }
        // Graph edges, mutable keys and expiring evidence need the full engine.
        self.pure = !self.ids.is_empty()
            && !db
                .prepare_cached(concat!(
                    "SELECT EXISTS(SELECT 1 FROM docs WHERE NOT (",
                    snippet!(),
                    ")) OR EXISTS(SELECT 1 FROM edges)"
                ))?
                .query_row([], |r| r.get(0))?;
        self.stamp = Some(version);
        Ok(())
    }
    fn load(&mut self, db: &Connection) -> Result<()> {
        let mut stmt = db.prepare_cached(concat!(
            "SELECT id,body,project FROM docs INDEXED BY snippets WHERE id>? AND ",
            snippet!(),
            " ORDER BY id"
        ))?;
        let mut rows = stmt.query([self.ids.last().copied().unwrap_or(0)])?;
        while let Some(row) = rows.next()? {
            let i = self.ids.len();
            self.ids.push(row.get(0)?);
            let project = row.get_ref(2)?.as_str()?;
            let owner = self.projects.iter().position(|p| p == project);
            self.owner.push(owner.unwrap_or_else(|| {
                self.projects.push(project.to_owned());
                self.projects.len() - 1
            }));
            let body = row.get_ref(1)?.as_str()?;
            let (lang, name) = fields(body);
            if !lang.is_empty() {
                *self.languages.entry(lang.to_owned()).or_insert(0) += 1;
            }
            let terms = tokens(body);
            let norm = 0.70 + 0.30 * terms.len() as f32 / 32.;
            let mut tf = HashMap::<String, f32>::new();
            for t in terms {
                *tf.entry(t).or_default() += 1.;
            }
            for t in tokens(name) {
                *tf.entry(t).or_default() += 2.;
            }
            for mark in ["\"\"\"", "'''"] {
                if let Some((_, tail)) = body.split_once(mark)
                    && let Some((doc, _)) = tail.split_once(mark)
                {
                    for t in tokens(doc) {
                        *tf.entry(t).or_default() += 2.;
                    }
                    break;
                }
            }
            for (t, f) in tf.clone() {
                if let Some(alts) = ALIASES.get(&t) {
                    for x in alts {
                        *tf.entry(x.clone()).or_default() += 0.25 * f;
                    }
                }
            }
            for (term, freq) in tf {
                self.post
                    .entry(term)
                    .or_default()
                    .push((i, 3. * freq / (freq + 2.) / norm));
            }
        }
        Ok(())
    }
    /// Whether the last refresh read this document as a snippet.
    pub fn contains(&self, id: i64) -> bool {
        self.ids.binary_search(&id).is_ok()
    }
    /// The best snippets for a query, or nothing when the view also holds other documents.
    pub fn top(
        &mut self,
        e: &Engine,
        version: Version,
        q: &str,
        k: usize,
        exclude: &[i64],
        now: i64,
    ) -> Result<Option<Vec<i64>>> {
        self.refresh(&e.db, version)?;
        if !self.pure {
            return Ok(None);
        }
        let mut ids = self.best(e, version, q, k + exclude.len(), |_| true, now)?;
        ids.retain(|id| !exclude.contains(id));
        ids.truncate(k);
        Ok(Some(ids))
    }
    /// The best snippets of the allowed projects in a view of any content.
    pub fn best(
        &mut self,
        e: &Engine,
        version: Version,
        q: &str,
        k: usize,
        allowed: impl Fn(&str) -> bool,
        now: i64,
    ) -> Result<Vec<i64>> {
        self.refresh(&e.db, version)?;
        if self.ids.is_empty() {
            return Ok(Vec::new());
        }
        let language = self
            .languages
            .iter()
            .find(|(_, n)| **n * 10 > self.ids.len() * 9)
            .map(|(language, _)| language);
        let mut scores = vec![0f32; self.ids.len()];
        let query = tokens(q);
        let mut seen = HashSet::new();
        for term in query.iter().take(40) {
            if !seen.insert(term) || query.len() > 1 && language == Some(term) {
                continue;
            }
            if let Some(list) = self.post.get(term) {
                let idf = ((scores.len() as f32 + 1.) / (list.len() as f32 + 0.5))
                    .ln()
                    .powf(0.75);
                for &(i, v) in list {
                    scores[i] += idf * v;
                }
            }
        }
        if let Some(model) = e.model.as_ref() {
            let peak = scores.iter().copied().fold(1., f32::max);
            let mut pos = 0;
            model.visit(&e.db, q, now, |id, cos| {
                if self.ids.get(pos) == Some(&id) {
                    scores[pos] += 3.5 * peak * (cos - 0.12).max(0.);
                    pos += 1;
                }
            })?;
        }
        let allowed: Vec<_> = self.projects.iter().map(|p| allowed(p)).collect();
        let mut ranked: Vec<_> = scores
            .into_iter()
            .zip(&self.ids)
            .zip(&self.owner)
            .filter(|((s, _), owner)| *s > 0. && allowed[**owner])
            .map(|(hit, _)| hit)
            .collect();
        let cmp = |a: &(f32, &i64), b: &(f32, &i64)| b.0.total_cmp(&a.0).then(a.1.cmp(b.1));
        if ranked.len() > k {
            ranked.select_nth_unstable_by(k, cmp);
            ranked.truncate(k);
        }
        ranked.sort_by(cmp);
        Ok(ranked.into_iter().map(|(_, id)| *id).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_and_forgotten_snippets_match_a_fresh_profile() -> Result<()> {
        let root = tempfile::tempdir()?;
        let cfg = serde_json::from_value(json!({
            "organization":"o","principal":"u","active":"p",
            "projects":[{"id":"p","team":"t","writable":true}],
            "cache":root.path().join("cache"),"objects":root.path().join("objects")
        }))?;
        let mut e = Engine::with_config(cfg, true)?;
        let p = e.cfg.projects[0].clone();
        let code = |i: usize| {
            json!({"id":format!("c{i}"),"kind":"code",
            "text":format!("def read_{i}(path): return open(path).read({i})")})
        };
        let mut kept = Snippets::default();
        let mut version = 0;
        let mut check = |e: &Engine, count: usize, pure: bool| -> Result<()> {
            version += 1;
            let ids = kept.best(e, (version, 0), "read a file path", 50, |_| true, 0)?;
            let mut fresh = Snippets::default();
            assert_eq!(
                ids,
                fresh.best(e, (0, 0), "read a file path", 50, |_| true, 0)?
            );
            assert_eq!((ids.len(), kept.pure), (count, pure));
            assert!(
                kept.best(e, (version, 0), "read", 50, |_| false, 0)?
                    .is_empty()
            );
            Ok(())
        };
        e.memory(&p, Some(("a", &(0..5).map(code).collect::<Vec<_>>())))?;
        check(&e, 5, true)?;
        e.memory(&p, Some(("b", &(5..9).map(code).collect::<Vec<_>>())))?;
        check(&e, 9, true)?;
        // One leaves and one arrives between two searches.
        e.memory(&p, Some(("c", &[json!({"forget":"c2"}), code(9)])))?;
        check(&e, 9, true)?;
        e.memory(&p, Some(("d", &[json!({"id":"n","text":"read the file"})])))?;
        check(&e, 9, false)
    }
}
