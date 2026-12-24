//! Rank conversation turns by the exchange around them. A reply often leaves out the
//! words of the question it answers, so neighboring turns share part of their score.
use crate::engine::split;
use anyhow::Result;
use rusqlite::{Connection, params};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
};

/// Share of a turn's own score that reaches turns one, two and three steps away.
const REACH: [f64; 3] = [0.5, 0.25, 0.1];
/// Boost for a turn spoken by someone the query names.
const SPEAKER: f64 = 1.3;
/// A question seldom holds the fact that someone looks for later.
const QUESTION: f64 = 0.8;
/// Weight of embedding similarity beside the best BM25 score of the query.
const MEANING: f64 = 0.5;
/// Similarity of unrelated texts.
const UNRELATED: f64 = 0.12;
/// Similarity that admits a turn without a shared word.
pub const SIMILAR: f64 = 0.42;
/// Turns kept between searches of one database version.
const CAPACITY: usize = 1 << 16;

#[derive(Clone)]
struct Turn {
    episode: bool,
    /// Turns with the same value belong to one conversation.
    exchange: Option<u64>,
    speaker: Vec<String>,
    question: bool,
}
#[derive(Default)]
pub struct Turns {
    near: HashMap<i64, Option<Turn>>,
    /// Documents whose surroundings are in `near`.
    loaded: HashSet<i64>,
}

/// The names in a leading "Dana Lee: " label.
fn speaker(body: &str) -> Vec<String> {
    let Some((label, _)) = body.split_once(": ") else {
        return Vec::new();
    };
    let names: Vec<_> = label.split(' ').collect();
    let name = |s: &&str| {
        s.starts_with(|c: char| c.is_alphabetic() && !c.is_lowercase())
            && s.chars().all(|c| c.is_alphanumeric() || "-.'".contains(c))
    };
    if label.len() > 60 || names.len() > 3 || !names.iter().all(name) {
        return Vec::new();
    }
    split(label).split_whitespace().map(str::to_owned).collect()
}

impl Turns {
    pub fn clear(&mut self) {
        self.near.clear();
        self.loaded.clear();
    }

    /// Whether a loaded document is a conversation turn.
    pub fn episode(&self, id: i64) -> bool {
        matches!(self.near.get(&id), Some(Some(turn)) if turn.episode)
    }

    /// Load the documents around `id` that this view has not read yet.
    fn load(&mut self, db: &Connection, id: i64, time: i64) -> Result<()> {
        if !self.loaded.insert(id) {
            return Ok(());
        }
        let reach = REACH.len() as i64;
        let span = id - reach..=id + reach;
        for i in span.clone() {
            self.near.entry(i).or_insert(None);
        }
        let mut stmt = db.prepare_cached(
            "SELECT id,project,kind='episode' AND mem=1,body,json_extract(meta,'$.session'),
             json_extract(meta,'$.at') FROM docs
             WHERE id BETWEEN ? AND ? AND (expires IS NULL OR expires>?)",
        )?;
        let mut rows = stmt.query(params![span.start(), span.end(), time])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let episode: bool = r.get(2)?;
            if !episode {
                self.near.insert(
                    id,
                    Some(Turn {
                        episode,
                        exchange: None,
                        speaker: Vec::new(),
                        question: false,
                    }),
                );
                continue;
            }
            let project = r.get_ref(1)?.as_str()?;
            let body = r.get_ref(3)?.as_str()?;
            let session: Option<String> = r.get(4)?;
            let at: Option<i64> = r.get(5)?;
            let speaker = speaker(body);
            // Without a session, labeled lines written together are one exchange.
            let exchange = (session.is_some() || !speaker.is_empty()).then(|| {
                let mut h = DefaultHasher::new();
                let at = if session.is_none() { at } else { None };
                (project, session, at).hash(&mut h);
                h.finish()
            });
            self.near.insert(
                id,
                Some(Turn {
                    episode,
                    exchange,
                    speaker,
                    question: body.trim_end().ends_with(['?', '？']),
                }),
            );
        }
        Ok(())
    }

    /// Add embedding similarity to the BM25 scores of a window, and the turns that only
    /// the embedding finds.
    fn blend(
        &mut self,
        db: &Connection,
        window: &mut Vec<(i64, f64)>,
        cos: &HashMap<i64, f64>,
        time: i64,
    ) -> Result<()> {
        let peak = window.iter().map(|w| w.1).fold(-1., f64::min);
        let known: HashSet<_> = window.iter().map(|w| w.0).collect();
        for (&id, &cos) in cos {
            if cos >= SIMILAR && !known.contains(&id) {
                self.load(db, id, time)?;
                if self.episode(id) {
                    window.push((id, 0.));
                }
            }
        }
        for (id, score) in window {
            if let Some(cos) = cos.get(id) {
                *score += MEANING * peak * (cos - UNRELATED).max(0.);
            }
        }
        Ok(())
    }

    /// Reorder the episodes in a window of BM25 scores, lowest first, and add close
    /// neighbors. `cos` holds embedding similarities, if the view has a model. Other
    /// kinds of document keep their positions.
    pub fn rerank(
        &mut self,
        db: &Connection,
        query: &str,
        mut window: Vec<(i64, f64)>,
        cos: &HashMap<i64, f64>,
        time: i64,
    ) -> Result<Vec<i64>> {
        if self.near.len() > CAPACITY {
            self.clear();
        }
        let query = split(query);
        let query: HashSet<_> = query.split_whitespace().collect();
        if !cos.is_empty() {
            self.blend(db, &mut window, cos, time)?;
        }
        let mut scores = HashMap::<i64, f64>::new();
        for &(id, score) in &window {
            self.load(db, id, time)?;
            let Some(turn) = self.near[&id].as_ref().filter(|t| t.episode) else {
                continue;
            };
            *scores.entry(id).or_default() += score;
            if turn.exchange.is_none() {
                continue;
            }
            for (step, share) in (1..).zip(REACH) {
                for near in [id - step, id + step] {
                    if let Some(other) = &self.near[&near]
                        && other.exchange == turn.exchange
                    {
                        *scores.entry(near).or_default() += share * score;
                    }
                }
            }
        }
        let limit = window.len().max(crate::rank::WINDOW);
        let mut episodes: Vec<_> = scores
            .into_iter()
            .map(|(id, mut score)| {
                let turn = self.near[&id].as_ref().expect("loaded above");
                if turn.speaker.iter().any(|s| query.contains(s.as_str())) {
                    score *= SPEAKER;
                }
                if turn.exchange.is_some() && turn.question {
                    score *= QUESTION;
                }
                (id, score)
            })
            .collect();
        episodes.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let mut episodes = episodes.into_iter().map(|(id, _)| id);
        let mut out: Vec<_> = window
            .into_iter()
            .filter_map(|(id, _)| match &self.near[&id] {
                Some(turn) if turn.episode => episodes.next(),
                _ => Some(id),
            })
            .collect();
        out.extend(episodes);
        out.truncate(limit);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Project, memory, kind, body, meta and expiry.
    type Row<'a> = (&'a str, bool, &'a str, &'a str, &'a str, Option<i64>);

    /// IDs start at 1.
    fn db(rows: &[Row]) -> Result<Connection> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        for (i, (project, mem, kind, body, meta, expires)) in rows.iter().enumerate() {
            db.execute(
                "INSERT INTO docs(project,mem,uid,kind,name,path,lo,hi,body,hints,meta,expires)
                 VALUES(?,?,?,?,'','',0,0,?,'',?,?)",
                params![project, mem, i, kind, body, meta, expires],
            )?;
        }
        Ok(db)
    }
    fn rerank(db: &Connection, query: &str, window: &[(i64, f64)]) -> Result<Vec<i64>> {
        Turns::default().rerank(db, query, window.to_vec(), &HashMap::new(), 100)
    }

    #[test]
    fn speaker_labels() {
        assert_eq!(speaker("Dana Lee: hello"), ["dana", "lee"]);
        assert_eq!(speaker("José: hola"), ["josé"]);
        for body in [
            "note: lower case",
            "Error 404 at: x",
            "One Two Three Four: x",
            "no label",
            "",
            ": x",
        ] {
            assert!(speaker(body).is_empty(), "{body}");
        }
    }

    #[test]
    fn replies_inherit_the_question_within_one_exchange() -> Result<()> {
        let at = r#"{"at":1}"#;
        let db = db(&[
            ("p", true, "episode", "Ana: Where did you hike?", at, None),
            ("p", true, "episode", "Ben: The ridge.", at, None),
            ("p", true, "episode", "Ana: Nice.", r#"{"at":2}"#, None),
            ("q", true, "episode", "Ben: Other project.", at, None),
        ])?;
        assert_eq!(rerank(&db, "where did ben hike", &[(1, -4.)])?, [1, 2]);
        // The speaker's reply overtakes a weaker match, and other exchanges stay out.
        assert_eq!(
            rerank(&db, "where did ben hike", &[(1, -4.), (3, -1.)])?,
            [1, 2, 3]
        );
        Ok(())
    }

    #[test]
    fn sessions_join_turns_and_plain_notes_stay_alone() -> Result<()> {
        let one = r#"{"at":1,"session":"one"}"#;
        let later = r#"{"at":9,"session":"one"}"#;
        let two = r#"{"at":9,"session":"two"}"#;
        let db = db(&[
            ("p", true, "episode", "deploy failed", one, None),
            ("p", true, "episode", "rolled back", later, None),
            ("p", true, "episode", "lunch", two, None),
            ("p", true, "episode", "plain note", r#"{"at":9}"#, None),
            ("p", true, "episode", "next note", r#"{"at":9}"#, None),
        ])?;
        assert_eq!(rerank(&db, "deploy", &[(1, -4.)])?, [1, 2]);
        assert_eq!(rerank(&db, "plain", &[(4, -4.)])?, [4]);
        Ok(())
    }

    #[test]
    fn other_kinds_keep_their_positions_and_expired_turns_stay_out() -> Result<()> {
        let meta = r#"{"at":1,"session":"s"}"#;
        let db = db(&[
            ("p", true, "episode", "alpha", meta, None),
            ("p", true, "episode", "beta", meta, Some(100)),
            ("p", true, "episode", "gamma", meta, None),
            ("p", false, "function", "alpha code", "null", None),
        ])?;
        // Turn 3 gains from turn 1 and rises, while the function stays in second place.
        assert_eq!(
            rerank(&db, "alpha", &[(3, -3.), (4, -2.9), (1, -2.)])?,
            [3, 4, 1]
        );
        assert_eq!(rerank(&db, "alpha", &[(1, -4.)])?, [1, 3]);
        assert_eq!(rerank(&db, "alpha", &[(4, -4.)])?, [4]);
        Ok(())
    }
}
