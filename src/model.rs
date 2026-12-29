//! Pinned Memento Potion Code v2. No network or Python in the query path.
use crate::store::sha;
use anyhow::{Result, anyhow, ensure};
use rusqlite::Connection;
use safetensors::{Dtype, SafeTensors};
use std::{cell::RefCell, collections::BinaryHeap, fs, path::Path, sync::Arc};
use tokenizers::Tokenizer;

const TOKENIZER: &str = "107bbdcbad4bff1d299b7a4c3a2fb17c52890688b7dd0e4c9deab79d3c4f3d45";
const WEIGHTS: &str = "75cf7a6c2171b230ad19b1e7d8e0b1aee86da5a02af8e7cacedd9921d227623c";
const D: usize = 256;
/// Document IDs with their similarity to a query.
type Hits = Vec<(i64, f64)>;
struct Vector {
    id: i64,
    data: [u8; D],
    expiry: i64,
    inverse: f32,
}
#[derive(Default)]
struct Matrix {
    stamp: Option<(u64, i64)>,
    rows: Vec<Vector>,
    /// The last query and its similarity to each row. One search reads them twice.
    last: Option<(String, Vec<f32>)>,
}
impl Matrix {
    fn load(&mut self, db: &Connection) -> Result<()> {
        let mut stmt = db.prepare_cached(
            "SELECT id,vec,coalesce(expires,9223372036854775807) FROM docs
             WHERE vec IS NOT NULL AND id>? ORDER BY id",
        )?;
        let mut rows = stmt.query([self.rows.last().map_or(0, |v| v.id)])?;
        while let Some(r) = rows.next()? {
            let v: &[u8] = r.get_ref(1)?.as_blob()?;
            let inverse = 1. / (dot(v, v) as f32).sqrt().max(1.);
            self.rows.push(Vector {
                id: r.get(0)?,
                data: v.try_into()?,
                expiry: r.get(2)?,
                inverse,
            });
        }
        Ok(())
    }
}
pub struct Model {
    tok: Arc<Tokenizer>,
    basis: Arc<Vec<f32>>,
    matrix: RefCell<Matrix>,
}
fn dot(a: &[u8], b: &[u8]) -> i32 {
    a.iter()
        .zip(b)
        .map(|(&i, &j)| (i as i8 as i32) * (j as i8 as i32))
        .sum()
}
impl Model {
    pub fn load(dir: &Path) -> Result<Self> {
        let config = fs::read(dir.join("tokenizer.json"))?;
        let weights = fs::read(dir.join("model.safetensors"))?;
        ensure!(
            sha(&config) == TOKENIZER && sha(&weights) == WEIGHTS,
            "Potion Code v2 digest mismatch"
        );
        let tok = Tokenizer::from_bytes(config).map_err(|e| anyhow!("{e}"))?;
        let model = SafeTensors::deserialize(&weights)?;
        let t = model.tensor("embeddings")?;
        ensure!(
            t.dtype() == Dtype::F16 && t.shape() == [63457, D],
            "bad embedding tensor"
        );
        let basis = t
            .data()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| half::f16::from_le_bytes([v[0], v[1]]).to_f32())
            .collect();
        Ok(Self {
            tok: Arc::new(tok),
            basis: Arc::new(basis),
            matrix: Default::default(),
        })
    }
    /// The same weights for an engine on another thread.
    pub fn share(&self) -> Self {
        Self {
            tok: self.tok.clone(),
            basis: self.basis.clone(),
            matrix: Default::default(),
        }
    }
    pub fn embed(&self, s: &str) -> Result<Vec<u8>> {
        let enc = self.tok.encode(s, false).map_err(|e| anyhow!("{e}"))?;
        let mut sum = [0f32; D];
        for &t in enc.get_ids() {
            let i = t as usize * D;
            for (x, y) in sum.iter_mut().zip(&self.basis[i..i + D]) {
                *x += y
            }
        }
        let scale = 127. / sum.iter().map(|x| x.abs()).fold(1e-12, f32::max);
        Ok(sum
            .iter()
            .map(|x| (scale * x).round() as i8 as u8)
            .collect())
    }
    /// A compact resident matrix for the authorized working set. Rebuild on local
    /// or external mutation only. SQLite remains authoritative across processes.
    pub fn visit(
        &self,
        db: &Connection,
        q: &str,
        now: i64,
        mut score: impl FnMut(i64, f32),
    ) -> Result<()> {
        let stamp = (
            db.total_changes(),
            db.query_row("PRAGMA data_version", [], |r| r.get(0))?,
        );
        let mut m = self.matrix.borrow_mut();
        if m.stamp != Some(stamp) {
            m.stamp = None;
            m.last = None;
            // Documents never change in place and IDs are not reused, so only new ones
            // need reading unless some of the known ones are gone.
            m.load(db)?;
            let live: usize = db
                .prepare_cached("SELECT count(*) FROM docs WHERE vec IS NOT NULL")?
                .query_row([], |r| r.get(0))?;
            if live != m.rows.len() {
                m.rows.clear();
                m.load(db)?;
            }
            m.stamp = Some(stamp);
        }

        if m.last.as_ref().is_none_or(|(last, _)| last != q) {
            let query = self.embed(q)?;
            let norm = (dot(&query, &query) as f32).sqrt().max(1.);
            let cos = m
                .rows
                .iter()
                .map(|v| dot(&v.data, &query) as f32 * v.inverse / norm)
                .collect();
            m.last = Some((q.to_owned(), cos));
        }
        let (_, cos) = m.last.as_ref().expect("filled above");
        for (v, &cos) in m.rows.iter().zip(cos).filter(|(v, _)| v.expiry > now) {
            score(v.id, cos)
        }
        Ok(())
    }
    /// The `k` closest documents, and the similarity of each document in `also`, which is in ID order.
    pub fn nearest(
        &self,
        db: &Connection,
        q: &str,
        now: i64,
        k: usize,
        also: &[i64],
    ) -> Result<(Hits, Hits)> {
        let mut top = BinaryHeap::new();
        let mut asked = Vec::with_capacity(also.len());
        let mut next = also.iter().copied().peekable();
        self.visit(db, q, now, |id, cos| {
            while next.next_if(|&other| other < id).is_some() {}
            if next.next_if_eq(&id).is_some() {
                asked.push((id, cos as f64));
            }
            if cos < 0.27 {
                return;
            }
            let entry = (-(cos * 1e6) as i32, id);
            if top.len() < k || top.peek().is_some_and(|x| *x > entry) {
                top.push(entry);
                if top.len() > k {
                    top.pop();
                }
            }
        })?;
        let top = top.into_sorted_vec().into_iter();
        Ok((top.map(|(s, id)| (id, -s as f64 / 1e6)).collect(), asked))
    }
}
