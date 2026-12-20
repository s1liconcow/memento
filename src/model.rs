//! Pinned Memento Potion Code v2. No network or Python in the query path.
use crate::store::sha;
use anyhow::{Result, anyhow, ensure};
use rusqlite::Connection;
use safetensors::{Dtype, SafeTensors};
use std::{cell::RefCell, collections::BinaryHeap, fs, path::Path};
use tokenizers::Tokenizer;

const TOKENIZER: &str = "107bbdcbad4bff1d299b7a4c3a2fb17c52890688b7dd0e4c9deab79d3c4f3d45";
const WEIGHTS: &str = "75cf7a6c2171b230ad19b1e7d8e0b1aee86da5a02af8e7cacedd9921d227623c";
const D: usize = 256;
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
}
pub struct Model {
    tok: Tokenizer,
    basis: Vec<f32>,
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
            tok,
            basis,
            matrix: Default::default(),
        })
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
        let query = self.embed(q)?;
        let norm = (dot(&query, &query) as f32).sqrt().max(1.);
        let stamp = (
            db.total_changes(),
            db.query_row("PRAGMA data_version", [], |r| r.get(0))?,
        );
        let mut m = self.matrix.borrow_mut();
        if m.stamp != Some(stamp) {
            let mut stmt=db.prepare("SELECT id,vec,coalesce(expires,9223372036854775807) FROM docs WHERE vec IS NOT NULL ORDER BY id")?;
            let mut rows = stmt.query([])?;
            m.stamp = None;
            m.rows.clear();
            while let Some(r) = rows.next()? {
                let v: &[u8] = r.get_ref(1)?.as_blob()?;
                let inverse = 1. / (dot(v, v) as f32).sqrt().max(1.);
                m.rows.push(Vector {
                    id: r.get(0)?,
                    data: v.try_into()?,
                    expiry: r.get(2)?,
                    inverse,
                });
            }
            m.stamp = Some(stamp);
        }

        for v in m.rows.iter().filter(|v| v.expiry > now) {
            let cos = dot(&v.data, &query) as f32 * v.inverse / norm;
            score(v.id, cos)
        }
        Ok(())
    }
    pub fn nearest(&self, db: &Connection, q: &str, now: i64, k: usize) -> Result<Vec<(i64, f64)>> {
        let mut top = BinaryHeap::new();
        self.visit(db, q, now, |id, cos| {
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
        Ok(top
            .into_sorted_vec()
            .into_iter()
            .map(|(s, id)| (id, -s as f64 / 1e6))
            .collect())
    }
}
