//! Memento's resident code profile for homogeneous snippet collections.
//! Mixed views use the cross-project graph ranker.
use crate::engine::{Engine, split};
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
#[derive(Default)]
pub struct Snippets {
    stamp: Option<(u64, i64)>,
    ids: Vec<i64>,
    post: HashMap<String, Vec<(usize, f32)>>,
    language: Option<String>,
}
impl Snippets {
    fn refresh(&mut self, db: &Connection) -> Result<()> {
        let stamp = (
            db.total_changes(),
            db.query_row("PRAGMA data_version", [], |r| r.get(0))?,
        );
        if self.stamp == Some(stamp) {
            return Ok(());
        }
        *self = Self::default();
        // Only isolated code snippets are eligible. Graph edges, mutable keys,
        // access filters and expiring evidence always use the full engine.
        if db.query_row("SELECT EXISTS(SELECT 1 FROM docs WHERE mem<>1 OR kind<>'code' OR name<>'' OR expires IS NOT NULL) OR EXISTS(SELECT 1 FROM edges)",[],|r|r.get::<_,bool>(0))?{
            self.stamp=Some(stamp);return Ok(())
        }
        let mut langs = HashMap::new();
        let mut stmt = db.prepare("SELECT id,body FROM docs ORDER BY id")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let i = self.ids.len();
            self.ids.push(row.get(0)?);
            let body = row.get_ref(1)?.as_str()?;
            let (lang, name) = fields(body);
            if !lang.is_empty() {
                *langs.entry(lang.to_owned()).or_insert(0) += 1;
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
        self.language = langs
            .into_iter()
            .find(|(_, n)| *n * 10 > self.ids.len() * 9)
            .map(|(lang, _)| lang);
        self.stamp = Some(stamp);
        Ok(())
    }
    pub fn top(
        &mut self,
        e: &Engine,
        q: &str,
        k: usize,
        exclude: &[i64],
        now: i64,
    ) -> Result<Option<Vec<i64>>> {
        self.refresh(&e.db)?;
        if self.ids.is_empty() {
            return Ok(None);
        }
        let mut scores = vec![0f32; self.ids.len()];
        let query = tokens(q);
        let mut seen = HashSet::new();
        for term in query.iter().take(40) {
            if !seen.insert(term) || query.len() > 1 && self.language.as_ref() == Some(term) {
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
                debug_assert_eq!(self.ids[pos], id);
                scores[pos] += 3.5 * peak * (cos - 0.12).max(0.);
                pos += 1;
            })?;
        }
        let mut ranked: Vec<_> = scores
            .into_iter()
            .zip(&self.ids)
            .filter(|(s, id)| *s > 0. && !exclude.contains(id))
            .collect();
        let cmp = |a: &(f32, &i64), b: &(f32, &i64)| b.0.total_cmp(&a.0).then(a.1.cmp(b.1));
        if ranked.len() > k {
            ranked.select_nth_unstable_by(k, cmp);
            ranked.truncate(k);
        }
        ranked.sort_by(cmp);
        Ok(Some(ranked.into_iter().map(|(_, id)| *id).collect()))
    }
}
