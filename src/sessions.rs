//! Rank whole conversations. A question often needs several of them, and what a user said
//! tells more about a conversation than the longer replies of an assistant.
use crate::{
    bert::{Bert, D},
    engine::{Engine, truncate},
    rank::Query,
};
use anyhow::Result;
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, HashMap, hash_map::Entry};

/// Weight of the full text beside the text without assistant replies.
const REPLIES: f64 = 0.5;
/// Weight of the best single turn.
const TURN: f64 = 0.5;
/// Weight of embedding similarity beside the best BM25 score of the question.
const MEANING: f64 = 6.;
/// Weight of the judge, whose verdicts lie between about -11 and 11.
const VERDICT: f64 = 0.15;
/// Conversations that the judge reads, and turns of each.
const JUDGED: usize = 12;
const TURNS: usize = 2;
/// Turns that are embedded between two commits.
const CHUNK: usize = 256;

struct Turn {
    id: i64,
    conversation: usize,
    /// Written by an assistant.
    reply: bool,
    expires: i64,
    words: u32,
    vector: Option<Vector>,
}
/// A conversation that may answer a question, with its best turns first.
struct Found {
    score: f64,
    turns: Vec<i64>,
}
/// Best first. Conversations with equal scores keep their order.
fn sort(found: &mut [Found]) {
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
}
struct Vector {
    data: [u8; D],
    inverse: f32,
}
impl Vector {
    fn new(data: &[u8]) -> Result<Self> {
        let inverse = 1. / (dot(data, data) as f32).sqrt().max(1.);
        Ok(Self {
            data: data.try_into()?,
            inverse,
        })
    }
    fn cosine(&self, other: &Self) -> f64 {
        (dot(&self.data, &other.data) as f32 * self.inverse * other.inverse) as f64
    }
}
fn dot(a: &[u8], b: &[u8]) -> i32 {
    a.iter()
        .zip(b)
        .map(|(&i, &j)| (i as i8 as i32) * (j as i8 as i32))
        .sum()
}

/// The conversation turns of a view, for one version of the database.
#[derive(Default)]
pub struct Sessions {
    stamp: Option<(u64, i64)>,
    turns: Vec<Turn>,
    /// Projects of the conversations.
    projects: Vec<String>,
    /// A separate database that stems words, so that searches never change the real one.
    stemmer: Option<Connection>,
}

/// The text after a label such as "User: ", and whether an assistant wrote it.
fn unlabeled(body: &str) -> (&str, bool) {
    for (label, reply) in [("assistant:", true), ("user:", false)] {
        if let Some(start) = body.get(..label.len())
            && start.eq_ignore_ascii_case(label)
        {
            return (body[label.len()..].trim_start(), reply);
        }
    }
    (body, false)
}

/// Scores of BM25 over the texts that `counts` describes. Each text has its number of words
/// and how often it holds each question word.
fn bm25(texts: &[(f64, Vec<f64>)], words: usize) -> Vec<f64> {
    let size = texts.iter().filter(|t| t.0 > 0.).count() as f64;
    let average = texts.iter().map(|t| t.0).sum::<f64>() / size.max(1.);
    let idf: Vec<_> = (0..words)
        .map(|w| {
            let n = texts.iter().filter(|t| t.1[w] > 0.).count() as f64;
            ((size - n + 0.5) / (n + 0.5)).ln().max(1e-6)
        })
        .collect();
    let score = |(length, counts): &(f64, Vec<f64>)| {
        let room = 1.2 * (0.25 + 0.75 * length / average.max(1.));
        let parts = counts.iter().zip(&idf);
        parts.map(|(n, idf)| idf * n * 2.2 / (n + room)).sum()
    };
    texts.iter().map(score).collect()
}

/// The numbers of words that FTS5 keeps for each column, as variable-length integers.
fn length(sizes: &[u8]) -> u32 {
    let (mut total, mut value) = (0, 0u32);
    for byte in sizes {
        value = value << 7 | u32::from(byte & 127);
        if byte & 128 == 0 {
            total += value;
            value = 0;
        }
    }
    total
}

impl Sessions {
    /// The forms under which the full-text index stores words.
    fn stems(&mut self, words: &[String]) -> Result<Vec<String>> {
        let db = match &self.stemmer {
            Some(db) => db,
            None => {
                let db = Connection::open_in_memory()?;
                db.execute_batch(
                    "CREATE VIRTUAL TABLE stem USING fts5(word,tokenize='porter unicode61');
                     CREATE VIRTUAL TABLE stem_terms USING fts5vocab(stem,'row')",
                )?;
                self.stemmer.insert(db)
            }
        };
        db.execute("DELETE FROM stem", [])?;
        db.execute("INSERT INTO stem VALUES(?)", [words.join(" ")])?;
        let mut stmt = db.prepare_cached("SELECT term FROM stem_terms ORDER BY term")?;
        let stems = stmt.query_map([], |r| r.get(0))?;
        Ok(stems.collect::<rusqlite::Result<_>>()?)
    }
    fn refresh(&mut self, db: &Connection) -> Result<()> {
        let version = db
            .prepare_cached("PRAGMA data_version")?
            .query_row([], |r| r.get(0))?;
        let stamp = (db.total_changes(), version);
        if self.stamp == Some(stamp) {
            return Ok(());
        }
        self.stamp = None;
        self.turns.clear();
        self.projects.clear();
        let mut stmt = db.prepare_cached(
            "SELECT d.id,d.project,json_extract(d.meta,'$.session'),substr(d.body,1,10),
                 coalesce(d.expires,9223372036854775807),s.sz,v.vec
             FROM docs d INDEXED BY episodes JOIN ft_docsize s ON s.id=d.id
             LEFT JOIN turns v ON v.doc=d.id
             WHERE d.kind='episode' AND d.mem=1 ORDER BY d.id",
        )?;
        let mut rows = stmt.query([])?;
        let mut known = HashMap::new();
        while let Some(r) = rows.next()? {
            let project: String = r.get(1)?;
            let conversation = match r.get::<_, Option<String>>(2)? {
                Some(session) => match known.entry((project.clone(), session)) {
                    Entry::Occupied(e) => *e.get(),
                    Entry::Vacant(e) => {
                        self.projects.push(project);
                        *e.insert(self.projects.len() - 1)
                    }
                },
                // A note without a session stands alone.
                None => {
                    self.projects.push(project);
                    self.projects.len() - 1
                }
            };
            let vector = r.get_ref(6)?.as_blob_or_null()?;
            self.turns.push(Turn {
                id: r.get(0)?,
                conversation,
                reply: unlabeled(r.get_ref(3)?.as_str()?).1,
                expires: r.get(4)?,
                words: length(r.get_ref(5)?.as_blob()?),
                vector: vector.map(Vector::new).transpose()?,
            });
        }
        self.stamp = Some(stamp);
        Ok(())
    }

    /// The score and best turns of each conversation, best conversation first.
    fn rank(
        &self,
        db: &Connection,
        words: &[String],
        question: Option<&Vector>,
        live: impl Fn(&str) -> bool,
        time: i64,
    ) -> Result<Vec<Found>> {
        let live: Vec<_> = self.projects.iter().map(|p| live(p)).collect();
        let live = |turn: &Turn| turn.expires > time && live[turn.conversation];
        let empty = || (0., vec![0.; words.len()]);
        // All text, then the text without replies.
        let mut texts = [(); 2].map(|()| vec![empty(); self.projects.len()]);
        for turn in self.turns.iter().filter(|t| live(t)) {
            for text in &mut texts[..2 - usize::from(turn.reply)] {
                text[turn.conversation].0 += f64::from(turn.words);
            }
        }
        let mut counts = BTreeMap::<usize, Vec<f64>>::new();
        let mut stmt =
            db.prepare_cached("SELECT doc,count(*) FROM temp.ft_terms WHERE term=? GROUP BY doc")?;
        for (w, word) in words.iter().enumerate() {
            let mut rows = stmt.query([word])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                let Ok(at) = self.turns.binary_search_by_key(&id, |t| t.id) else {
                    continue;
                };
                let turn = &self.turns[at];
                if !live(turn) {
                    continue;
                }
                let count: f64 = r.get(1)?;
                for text in &mut texts[..2 - usize::from(turn.reply)] {
                    text[turn.conversation].1[w] += count;
                }
                counts.entry(at).or_insert_with(|| vec![0.; words.len()])[w] += count;
            }
        }
        let [all, own] = texts.map(|texts| bm25(&texts, words.len()));
        let mut scores: Vec<_> = own.iter().zip(&all).map(|(o, a)| o + REPLIES * a).collect();
        // Only a turn with a question word can score, but the others count toward the average.
        let turns: Vec<_> = self
            .turns
            .iter()
            .enumerate()
            .filter(|(_, t)| live(t))
            .collect();
        let texts: Vec<_> = turns
            .iter()
            .map(|(at, turn)| {
                let counts = counts.get(at).cloned();
                let counts = counts.unwrap_or_else(|| vec![0.; words.len()]);
                (f64::from(turn.words), counts)
            })
            .collect();
        let mut top = vec![0f64; scores.len()];
        for ((_, turn), score) in turns.iter().zip(bm25(&texts, words.len())) {
            top[turn.conversation] = top[turn.conversation].max(score);
        }
        for (score, top) in scores.iter_mut().zip(top) {
            *score += TURN * top;
        }
        let peak = scores.iter().copied().fold(1e-9, f64::max);
        let mut near = vec![-1f64; scores.len()];
        // The best turns hold the most question words, or else are the closest in meaning.
        let mut best = vec![Vec::new(); scores.len()];
        let mut last = (usize::MAX, 0.);
        for ((_, turn), (_, counts)) in turns.iter().zip(&texts) {
            let c = turn.conversation;
            let cosine = match (&turn.vector, question) {
                (Some(v), Some(q)) => v.cosine(q),
                // A reply shares the vector of the turn that it answers.
                _ if last.0 == c => last.1,
                _ => 0.,
            };
            last = (c, cosine);
            near[c] = near[c].max(cosine);
            let share = counts.iter().filter(|n| **n > 0.).count() as f64;
            let fit = share / words.len().max(1) as f64 + cosine;
            best[c].push((fit, turn.id));
        }
        for (score, near) in scores.iter_mut().zip(near) {
            *score = *score / peak + MEANING * near.max(0.);
        }
        let found = scores
            .into_iter()
            .zip(best)
            .filter(|(score, _)| *score > 0.);
        let mut found: Vec<_> = found
            .map(|(score, mut turns)| {
                turns.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
                let turns = turns.into_iter().map(|(_, id)| id).collect();
                Found { score, turns }
            })
            .collect();
        sort(&mut found);
        Ok(found)
    }
}

impl Engine {
    /// Embed the turns that have no vector yet, together with the reply that follows.
    pub fn embed_turns(&self) -> Result<()> {
        let Some(model) = &self.dialogue else {
            return Ok(());
        };
        loop {
            let texts = missing(&self.db, CHUNK)?;
            if texts.is_empty() {
                return Ok(());
            }
            let (ids, texts): (Vec<_>, Vec<_>) = texts.into_iter().unzip();
            let vectors = model.texts(&texts)?;
            let tx = self.db.unchecked_transaction()?;
            {
                // A turn can be retired while its text is embedded.
                let mut add = tx.prepare_cached(
                    "INSERT OR IGNORE INTO turns(doc,vec) SELECT id,? FROM docs WHERE id=?",
                )?;
                for (id, vector) in ids.iter().zip(vectors) {
                    add.execute(params![vector, id])?;
                }
            }
            tx.commit()?;
        }
    }

    /// The best turn of each conversation in the scope of a query.
    pub fn conversations(&self, q: &Query, words: &[String], time: i64) -> Result<Vec<i64>> {
        let mut sessions = self.sessions.borrow_mut();
        sessions.refresh(&self.db)?;
        self.db.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS temp.ft_terms USING fts5vocab(main,ft,'instance')",
        )?;
        let question = match &self.dialogue {
            Some(model) => Some(Vector::new(&model.question(&q.query)?)?),
            None => None,
        };
        let words = sessions.stems(words)?;
        let mut found = sessions.rank(
            &self.db,
            &words[..words.len().min(64)],
            question.as_ref(),
            |project| self.in_scope(q, project),
            time,
        )?;
        if let Some(judge) = &self.judge {
            self.reread(judge, &q.query, &mut found)?;
        }
        let best = |f: Found| f.turns.first().copied();
        Ok(found.into_iter().filter_map(best).collect())
    }

    /// Let the judge read the best turns of the leading conversations.
    fn reread(&self, judge: &Bert, question: &str, found: &mut [Found]) -> Result<()> {
        let leading = found.len().min(JUDGED);
        let mut texts = Vec::new();
        let mut owners = Vec::new();
        let mut read = self.db.prepare_cached(
            "SELECT d.body,(SELECT n.body FROM docs n WHERE n.id=d.id+1 AND n.mem=1
                 AND n.kind='episode' AND n.project=d.project AND n.body LIKE 'assistant:%'
                 AND json_extract(n.meta,'$.session')=json_extract(d.meta,'$.session'))
             FROM docs d WHERE d.id=?",
        )?;
        for (at, conversation) in found[..leading].iter().enumerate() {
            for id in conversation.turns.iter().take(TURNS) {
                let text = read.query_row([id], |r| {
                    let mut text = truncate(unlabeled(r.get_ref(0)?.as_str()?).0, 1000).to_owned();
                    if let Some(reply) = r.get_ref(1)?.as_str_or_null()? {
                        text.push('\n');
                        text.push_str(truncate(unlabeled(reply).0, 500));
                    }
                    Ok(text)
                })?;
                texts.push(text);
                owners.push(at);
            }
        }
        let mut verdicts = vec![f64::MIN; leading];
        for (at, verdict) in owners.into_iter().zip(judge.judge(question, &texts)?) {
            verdicts[at] = verdicts[at].max(verdict);
        }
        let worst = verdicts.iter().copied().fold(f64::MAX, f64::min);
        for (conversation, verdict) in found.iter_mut().zip(&verdicts) {
            conversation.score += VERDICT * (verdict - worst + 2.);
        }
        sort(found);
        Ok(())
    }
}

/// Texts of turns without a vector. A reply is part of the text of the turn before it.
fn missing(db: &Connection, limit: usize) -> Result<Vec<(i64, String)>> {
    let mut stmt = db.prepare_cached(
        "SELECT d.id,d.body,n.body,p.body IS NOT NULL
         FROM docs d INDEXED BY episodes
         LEFT JOIN turns v ON v.doc=d.id
         LEFT JOIN docs n ON n.id=d.id+1 AND n.mem=1 AND n.kind='episode' AND n.project=d.project
             AND json_extract(n.meta,'$.session')=json_extract(d.meta,'$.session')
             AND n.body LIKE 'assistant:%'
         LEFT JOIN docs p ON d.body LIKE 'assistant:%' AND p.id=d.id-1 AND p.mem=1
             AND p.kind='episode' AND p.project=d.project
             AND json_extract(p.meta,'$.session')=json_extract(d.meta,'$.session')
             AND p.body NOT LIKE 'assistant:%'
         WHERE d.kind='episode' AND d.mem=1 AND v.doc IS NULL AND p.id IS NULL
         ORDER BY d.id LIMIT ?",
    )?;
    let mut rows = stmt.query([limit])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let mut text = unlabeled(r.get_ref(1)?.as_str()?).0.to_owned();
        if let Some(reply) = r.get_ref(2)?.as_str_or_null()? {
            text.push('\n');
            text.push_str(unlabeled(reply).0);
        }
        out.push((r.get(0)?, text));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn view(root: &std::path::Path, rows: &[Value]) -> Result<Engine> {
        let cfg = serde_json::from_value(json!({
            "organization":"o","principal":"u","active":"p","objects":root.join("objects"),
            "cache":root.join("cache"),"projects":[{"id":"p","team":"t","writable":true}]
        }))?;
        let mut e = Engine::with_config(cfg, true)?;
        let p = e.cfg.projects[0].clone();
        e.memory(&p, Some(("one", rows)))?;
        Ok(e)
    }
    fn turn(id: &str, session: &str, text: &str) -> Value {
        json!({"id":id,"kind":"episode","session":session,"text":text})
    }
    fn found(e: &Engine, query: &str) -> Result<Vec<String>> {
        let out = e.search(Query {
            query: query.into(),
            sessions: true,
            ..Default::default()
        })?;
        let ids = out.lines().filter_map(|line| line.split("uid=").nth(1));
        Ok(ids
            .map(|id| id.split_whitespace().next().unwrap_or("").to_owned())
            .collect())
    }

    #[test]
    fn labels_and_lengths() {
        assert_eq!(unlabeled("Assistant: Sure."), ("Sure.", true));
        assert_eq!(unlabeled("user: hi"), ("hi", false));
        assert_eq!(unlabeled("Dana: hi"), ("Dana: hi", false));
        assert_eq!(unlabeled("é"), ("é", false));
        // 0, 0, 0 and 300 words.
        assert_eq!(length(&[0, 0, 0, 0x82, 0x2c]), 300);
    }

    #[test]
    fn one_turn_for_each_conversation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let e = view(
            root.path(),
            &[
                turn("a1", "a", "User: I adopted a greyhound."),
                turn(
                    "a2",
                    "a",
                    "Assistant: Congratulations on the greyhound! A greyhound is calm.",
                ),
                turn("b1", "b", "User: Which sofa is best?"),
                turn(
                    "b2",
                    "b",
                    "Assistant: A greyhound would like a soft sofa, as greyhounds do.",
                ),
                turn("c1", "c", "User: The weather is nice."),
                json!({"id":"n","kind":"fact","key":"dog","text":"greyhound"}),
            ],
        )?;
        // What the user said counts for more than a reply, and words are stemmed.
        assert_eq!(found(&e, "greyhounds")?, ["a1", "b2"]);
        assert_eq!(found(&e, "sofa")?, ["b1"]);
        assert!(found(&e, "zebra")?.is_empty());
        Ok(())
    }

    #[test]
    fn retired_expired_and_new_turns() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut old = turn("x1", "x", "User: canary plan");
        old["expires"] = json!(crate::engine::now() + 3600);
        let mut e = view(root.path(), &[old, turn("y1", "y", "User: canary cage")])?;
        assert_eq!(found(&e, "canary")?.len(), 2);
        e.db.execute("UPDATE docs SET expires=1 WHERE uid='x1'", [])?;
        assert_eq!(found(&e, "canary")?, ["y1"]);
        let p = e.cfg.projects[0].clone();
        e.memory(&p, Some(("two", &[turn("z1", "z", "User: canary canary")])))?;
        assert_eq!(found(&e, "canary")?.len(), 2);
        e.memory(&p, Some(("three", &[json!({"forget":"y1"})])))?;
        assert_eq!(found(&e, "canary")?, ["z1"]);
        Ok(())
    }

    #[test]
    fn a_reply_joins_the_text_of_the_turn_before_it() -> Result<()> {
        let root = tempfile::tempdir()?;
        let e = view(
            root.path(),
            &[
                turn("a1", "a", "User: one"),
                turn("a2", "a", "Assistant: two"),
                turn("a3", "a", "User: three"),
                turn("b1", "b", "Assistant: four"),
            ],
        )?;
        let texts: Vec<_> = missing(&e.db, 9)?
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        assert_eq!(texts, ["one\ntwo", "three", "four"]);
        Ok(())
    }
}
