//! A small BERT encoder for conversation search. It runs on the CPU, one text per thread.
use crate::store::sha;
use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use safetensors::{Dtype, SafeTensors};
use std::{fs, path::Path};
use tokenizers::Tokenizer;

/// Width of every hidden state.
pub const D: usize = 384;
const HEADS: usize = 12;
const HEAD: usize = D / HEADS;
const INNER: usize = 1536;
/// Tokens of a text that the embedder reads.
const READ: usize = 128;
/// Tokens of a question and a text that the judge reads.
const JUDGED: usize = 256;

/// A published model that this encoder can run.
pub struct Published {
    tokenizer: &'static str,
    weights: &'static str,
    layers: usize,
    /// How tensor names start.
    prefix: &'static str,
}
/// BAAI/bge-small-en-v1.5 at 5c38ec7c, with the SHA-256 of its files.
pub const EMBEDDER: Published = Published {
    tokenizer: "d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66",
    weights: "3c9f31665447c8911517620762200d2245a2518d6e7208acc78cd9db317e21ad",
    layers: 12,
    prefix: "",
};
/// cross-encoder/ms-marco-MiniLM-L6-v2 at 233902d2.
pub const JUDGE: Published = Published {
    tokenizer: "d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66",
    weights: "821d1aa69520101d6e0737f78a042ae25b19e5cb9160701909d10434f4aeb0ae",
    layers: 6,
    prefix: "bert.",
};
/// Tokens that start a sequence and end each part of it.
const START: u32 = 101;
const END: u32 = 102;
/// How the model expects a question to start.
const QUESTION: &str = "Represent this sentence for searching relevant passages: ";

struct Dense {
    weight: Vec<f32>,
    bias: Vec<f32>,
}
struct Norm {
    weight: Vec<f32>,
    bias: Vec<f32>,
}
struct Layer {
    query: Dense,
    key: Dense,
    value: Dense,
    mix: Dense,
    mixed: Norm,
    widen: Dense,
    narrow: Dense,
    done: Norm,
}
pub struct Bert {
    tok: Tokenizer,
    words: Vec<f32>,
    positions: Vec<f32>,
    segments: Vec<f32>,
    start: Norm,
    layers: Vec<Layer>,
    /// Turns the first state into one score. Only a judge has it.
    verdict: Option<[Dense; 2]>,
}

/// Compile the body for AVX2 and FMA as well, and pick one when it runs.
macro_rules! wide {
    ($name:ident($($arg:ident: $type:ty),*) $body:block) => {
        fn $name($($arg: $type),*) {
            #[inline(always)]
            fn body($($arg: $type),*) $body
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2,fma")]
                fn fast($($arg: $type),*) { body($($arg),*) }
                if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
                    // SAFETY: the processor has both features.
                    return unsafe { fast($($arg),*) };
                }
            }
            body($($arg),*)
        }
    };
}
wide!(gelu(x: &mut [f32]) {
    // Abramowitz and Stegun 7.1.28 for the error function.
    const A: [f32; 6] = [
        0.070_523_08, 0.042_282_01, 0.009_270_527, 0.000_152_014_3, 0.000_276_567_2, 0.000_043_063_8,
    ];
    for x in x {
        let z = (x.abs() * std::f32::consts::FRAC_1_SQRT_2).min(6.);
        let p = 1. + z * (A[0] + z * (A[1] + z * (A[2] + z * (A[3] + z * (A[4] + z * A[5])))));
        let p = p * p;
        let p = p * p;
        let p = p * p;
        let erf = (1. - 1. / (p * p)).copysign(*x);
        *x *= 0.5 * (1. + erf);
    }
});
wide!(softmax(x: &mut [f32]) {
    let mut most = f32::MIN;
    for &v in x.iter() {
        most = if v > most { v } else { most };
    }
    let mut sum = [0f32; 8];
    let (chunks, rest) = x.as_chunks_mut::<8>();
    for chunk in chunks {
        for (v, sum) in chunk.iter_mut().zip(&mut sum) {
            *v = exp(*v - most);
            *sum += *v;
        }
    }
    for v in rest.iter_mut() {
        *v = exp(*v - most);
        sum[0] += *v;
    }
    let scale = 1. / sum.iter().sum::<f32>();
    for v in x {
        *v *= scale;
    }
});
/// The exponential of a number that is not positive.
#[inline(always)]
fn exp(x: f32) -> f32 {
    let x = x.max(-87.) * std::f32::consts::LOG2_E;
    // Adding this constant rounds to a whole number in the low bits.
    let shifted = x + 12_582_912.;
    let part = (x - (shifted - 12_582_912.)) * std::f32::consts::LN_2;
    let power = shifted
        .to_bits()
        .wrapping_shl(23)
        .wrapping_add(1f32.to_bits());
    let series =
        1. + part * (1. + part * (0.5 + part * (1. / 6. + part * (1. / 24. + part / 120.))));
    f32::from_bits(power) * series
}
wide!(add(x: &mut [f32], y: &[f32]) {
    for (x, y) in x.iter_mut().zip(y) {
        *x += y;
    }
});

/// `out = a · b`, where `a` has `rows` rows and `b` has `cols` columns of `inner` rows.
/// A stride pair is the distance between columns and between rows.
fn multiply(
    out: &mut [f32],
    (rows, inner, cols): (usize, usize, usize),
    (a, sa): (&[f32], (usize, usize)),
    (b, sb): (&[f32], (usize, usize)),
) {
    let end = |m: usize, n: usize, s: (usize, usize)| (n - 1) * s.0 + (m - 1) * s.1 + 1;
    assert!(out.len() >= rows * cols);
    assert!(a.len() >= end(rows, inner, sa) && b.len() >= end(inner, cols, sb));
    // SAFETY: the assertions cover every element that the strides reach.
    unsafe {
        gemm::gemm(
            rows,
            cols,
            inner,
            out.as_mut_ptr(),
            1,
            cols as isize,
            false,
            a.as_ptr(),
            sa.0 as isize,
            sa.1 as isize,
            b.as_ptr(),
            sb.0 as isize,
            sb.1 as isize,
            0.,
            1.,
            false,
            false,
            false,
            gemm::Parallelism::None,
        );
    }
}
impl Dense {
    fn apply(&self, x: &[f32], from: usize) -> Vec<f32> {
        let (n, to) = (x.len() / from, self.bias.len());
        let mut out = vec![0.; n * to];
        // Weights are stored with one row for each output.
        multiply(
            &mut out,
            (n, from, to),
            (x, (1, from)),
            (&self.weight, (from, 1)),
        );
        for row in out.chunks_exact_mut(to) {
            add(row, &self.bias);
        }
        out
    }
}
impl Norm {
    fn apply(&self, x: &mut [f32]) {
        for row in x.chunks_exact_mut(D) {
            let mean = row.iter().sum::<f32>() / D as f32;
            let spread = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / D as f32;
            let scale = 1. / (spread + 1e-12).sqrt();
            for ((v, w), b) in row.iter_mut().zip(&self.weight).zip(&self.bias) {
                *v = (*v - mean) * scale * w + b;
            }
        }
    }
}
impl Layer {
    fn apply(&self, x: &mut [f32]) {
        let n = x.len() / D;
        let (q, k, v) = (
            self.query.apply(x, D),
            self.key.apply(x, D),
            self.value.apply(x, D),
        );
        let mut seen = vec![0.; n * D];
        let mut attention = vec![0.; n * n];
        let mut part = vec![0.; n * HEAD];
        for h in 0..HEADS {
            let at = h * HEAD;
            multiply(
                &mut attention,
                (n, HEAD, n),
                (&q[at..], (1, D)),
                (&k[at..], (D, 1)),
            );
            for row in attention.chunks_exact_mut(n) {
                for a in row.iter_mut() {
                    *a /= (HEAD as f32).sqrt();
                }
                softmax(row);
            }
            multiply(
                &mut part,
                (n, n, HEAD),
                (&attention, (1, n)),
                (&v[at..], (1, D)),
            );
            for (to, from) in seen.chunks_exact_mut(D).zip(part.chunks_exact(HEAD)) {
                to[at..at + HEAD].copy_from_slice(from);
            }
        }
        add(x, &self.mix.apply(&seen, D));
        self.mixed.apply(x);
        let mut wide = self.widen.apply(x, D);
        gelu(&mut wide);
        add(x, &self.narrow.apply(&wide, INNER));
        self.done.apply(x);
    }
}
impl Bert {
    pub fn load(dir: &Path, model: &Published) -> Result<Self> {
        let config = fs::read(dir.join("tokenizer.json"))?;
        let weights = fs::read(dir.join("model.safetensors"))?;
        ensure!(
            sha(&config) == model.tokenizer && sha(&weights) == model.weights,
            "conversation model digest mismatch"
        );
        let tok = Tokenizer::from_bytes(config).map_err(|e| anyhow!("{e}"))?;
        let file = SafeTensors::deserialize(&weights)?;
        let read = |name: String, shape: &[usize]| -> Result<Vec<f32>> {
            let t = file.tensor(&name)?;
            ensure!(
                t.dtype() == Dtype::F32 && t.shape() == shape,
                "bad tensor {name}"
            );
            let (values, _) = t.data().as_chunks::<4>();
            Ok(values.iter().map(|v| f32::from_le_bytes(*v)).collect())
        };
        let dense = |name: String, from: usize, to: usize| -> Result<Dense> {
            Ok(Dense {
                weight: read(format!("{name}.weight"), &[to, from])?,
                bias: read(format!("{name}.bias"), &[to])?,
            })
        };
        let norm = |name: String| -> Result<Norm> {
            Ok(Norm {
                weight: read(format!("{name}.LayerNorm.weight"), &[D])?,
                bias: read(format!("{name}.LayerNorm.bias"), &[D])?,
            })
        };
        let layers = (0..model.layers)
            .map(|i| {
                let at = |part: &str| format!("{}encoder.layer.{i}.{part}", model.prefix);
                Ok(Layer {
                    query: dense(at("attention.self.query"), D, D)?,
                    key: dense(at("attention.self.key"), D, D)?,
                    value: dense(at("attention.self.value"), D, D)?,
                    mix: dense(at("attention.output.dense"), D, D)?,
                    mixed: norm(at("attention.output"))?,
                    widen: dense(at("intermediate.dense"), D, INNER)?,
                    narrow: dense(at("output.dense"), INNER, D)?,
                    done: norm(at("output"))?,
                })
            })
            .collect::<Result<_>>()?;
        let table = |name: &str, rows| {
            read(
                format!("{}embeddings.{name}_embeddings.weight", model.prefix),
                &[rows, D],
            )
        };
        let verdict = match model.prefix {
            "" => None,
            prefix => Some([
                dense(format!("{prefix}pooler.dense"), D, D)?,
                dense("classifier".into(), D, 1)?,
            ]),
        };
        Ok(Self {
            tok,
            words: table("word", 30522)?,
            positions: table("position", 512)?,
            segments: table("token_type", 2)?,
            start: norm(format!("{}embeddings", model.prefix))?,
            layers,
            verdict,
        })
    }

    /// The start of a text as at most `limit` tokens.
    fn tokens(&self, text: &str, limit: usize) -> Result<Vec<u32>> {
        // A token has at least one byte, but rarely more than twelve.
        let text = crate::engine::truncate(text, limit * 12);
        let encoding = self
            .tok
            .encode_fast(text, false)
            .map_err(|e| anyhow!("{e}"))?;
        let ids = encoding.get_ids();
        Ok(ids[..ids.len().min(limit)].to_vec())
    }
    /// The state of the first token. The second segment starts at token `second`.
    fn run(&self, ids: &[u32], second: usize) -> Vec<f32> {
        let mut x = Vec::with_capacity(ids.len() * D);
        for (at, (id, position)) in ids.iter().zip(self.positions.chunks_exact(D)).enumerate() {
            let word = &self.words[*id as usize * D..][..D];
            let segment = &self.segments[usize::from(at >= second) * D..][..D];
            let parts = word.iter().zip(position).zip(segment);
            x.extend(parts.map(|((a, b), c)| a + b + c));
        }
        self.start.apply(&mut x);
        for layer in &self.layers {
            layer.apply(&mut x);
        }
        x.truncate(D);
        x
    }
    /// One direction for the text, as signed bytes.
    fn embed(&self, text: &str) -> Result<Vec<u8>> {
        let mut ids = vec![START];
        ids.extend(self.tokens(text, READ - 2)?);
        ids.push(END);
        let x = self.run(&ids, ids.len());
        let most = x.iter().fold(1e-12, |m: f32, v| m.max(v.abs()));
        Ok(x.iter()
            .map(|v| (v * 127. / most).round() as i8 as u8)
            .collect())
    }
    /// How well each text answers the question. Higher is better.
    pub fn judge(&self, question: &str, texts: &[String]) -> Result<Vec<f64>> {
        let [pool, score] = self.verdict.as_ref().context("not a judge")?;
        let mut start = vec![START];
        start.extend(self.tokens(question, JUDGED / 2)?);
        start.push(END);
        texts
            .par_iter()
            .map(|text| {
                let mut ids = start.clone();
                ids.extend(self.tokens(text, JUDGED - 1 - start.len())?);
                ids.push(END);
                let mut x = pool.apply(&self.run(&ids, start.len()), D);
                for v in &mut x {
                    *v = v.tanh();
                }
                Ok(f64::from(score.apply(&x, D)[0]))
            })
            .collect()
    }
    pub fn question(&self, text: &str) -> Result<Vec<u8>> {
        self.embed(&format!("{QUESTION}{text}"))
    }
    pub fn texts(&self, texts: &[String]) -> Result<Vec<Vec<u8>>> {
        texts.par_iter().map(|text| self.embed(text)).collect()
    }
}
