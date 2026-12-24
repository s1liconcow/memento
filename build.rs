//! Lay out the o200k_base vocabulary and its Unicode classes as static tables.
//! Building the tokenizer's maps at startup took most of a one-shot `memento ask`.
use regex_syntax::hir::{Class, HirKind};
use std::{env, error::Error, fs, path::Path};

#[path = "src/vocab.rs"]
mod vocab;

/// Ordinary tokens. Special tokens never appear in Memento's counts.
const TOKENS: u32 = 199_998;
const _: () = assert!(TOKENS < 1 << vocab::RANK_BITS);

fn ranges(pattern: &str) -> Vec<(u32, u32)> {
    let hir = regex_syntax::parse(pattern).expect("valid class");
    let HirKind::Class(Class::Unicode(class)) = hir.kind() else {
        panic!("expected a Unicode class: {pattern}")
    };
    class
        .iter()
        .map(|r| (r.start() as u32, r.end() as u32))
        .collect()
}

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/vocab.rs");
    let out = env::var("OUT_DIR")?;
    let out = Path::new(&out);

    let bpe = tiktoken_rs::o200k_base()?;
    let mut bytes = Vec::new();
    let mut ends = Vec::new();
    let mut slots = vec![0u32; vocab::SLOTS];
    for (rank, token) in bpe
        ._decode_native_and_split((0..TOKENS).collect())
        .enumerate()
    {
        let (mut at, tag) = vocab::slot(&token);
        while slots[at] != 0 {
            at = (at + 1) % vocab::SLOTS;
        }
        slots[at] = tag | (rank as u32 + 1);
        bytes.extend_from_slice(&token);
        ends.push(bytes.len() as u32);
    }
    let words = |v: &[u32]| v.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>();
    fs::write(out.join("vocab.bytes"), &bytes)?;
    fs::write(out.join("vocab.ends"), words(&ends))?;
    fs::write(out.join("vocab.slots"), words(&slots))?;

    let mut class = vec![0u8; char::MAX as usize + 1];
    for (pattern, bit) in [
        (r"[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]", vocab::UPPER),
        (r"[\p{Ll}\p{Lm}\p{Lo}\p{M}]", vocab::LOWER),
        (r"\p{L}", vocab::LETTER),
        (r"\p{N}", vocab::NUMBER),
        (r"\s", vocab::SPACE),
    ] {
        for (lo, hi) in ranges(pattern) {
            for c in lo..=hi {
                class[c as usize] |= bit;
            }
        }
    }
    let mut runs = Vec::new();
    for (c, &bits) in class.iter().enumerate() {
        if runs.last().is_none_or(|&(_, last)| last != bits) {
            runs.push((c as u32, bits));
        }
    }
    fs::write(out.join("classes.rs"), format!("&{runs:?}"))?;
    Ok(())
}
