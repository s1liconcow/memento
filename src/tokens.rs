//! Exact o200k_base token boundaries. The vocabulary is laid out at build time, so
//! the first call costs a few page faults. Tests compare it with tiktoken.
use crate::vocab::{self, LETTER, LOWER, NUMBER, RANK_BITS, SLOTS, SPACE, UPPER};
use std::{cmp::Reverse, collections::BinaryHeap};

static BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vocab.bytes"));
static ENDS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vocab.ends"));
static TABLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vocab.slots"));
/// The first code point of each run and its class bits.
static CLASSES: &[(u32, u8)] = include!(concat!(env!("OUT_DIR"), "/classes.rs"));

const NONE: u32 = u32::MAX;

fn word(table: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(table.as_chunks().0[i])
}
fn rank(piece: &[u8]) -> u32 {
    let (mut at, tag) = vocab::slot(piece);
    loop {
        let slot = word(TABLE, at);
        if slot == 0 {
            return NONE;
        }
        if slot >> RANK_BITS == tag >> RANK_BITS {
            let id = (slot & ((1 << RANK_BITS) - 1)) - 1;
            let start = id.checked_sub(1).map_or(0, |i| word(ENDS, i as usize));
            if &BYTES[start as usize..word(ENDS, id as usize) as usize] == piece {
                return id;
            }
        }
        at = (at + 1) % SLOTS;
    }
}

fn class(c: char) -> u8 {
    match c {
        'a'..='z' => LOWER | LETTER,
        'A'..='Z' => UPPER | LETTER,
        '0'..='9' => NUMBER,
        ' ' | '\t'..='\r' => SPACE,
        '\0'..='\x7f' => 0,
        _ => CLASSES[CLASSES.partition_point(|r| r.0 <= c as u32) - 1].1,
    }
}
fn newline(c: char) -> bool {
    matches!(c, '\r' | '\n')
}
/// Length of the leading run of characters that satisfy `keep`.
fn run(s: &str, keep: impl Fn(char) -> bool) -> usize {
    s.find(|c| !keep(c)).unwrap_or(s.len())
}
fn contraction(s: &str) -> usize {
    let Some(rest) = s.strip_prefix('\'') else {
        return 0;
    };
    let mut chars = rest.chars().map(|c| c.to_ascii_lowercase());
    match (chars.next(), chars.next()) {
        (Some('s' | 't' | 'm' | 'd'), _) => 2,
        (Some('ſ'), _) => 3, // A case-insensitive match folds the long s.
        (Some('r' | 'v'), Some('e')) | (Some('l'), Some('l')) => 3,
        _ => 0,
    }
}

/// Length of the piece at the start of `s`. The branches follow the order of the
/// alternatives in tiktoken's o200k_base pattern.
fn piece(s: &str) -> usize {
    let first = s.chars().next().unwrap();
    let kind = class(first);
    // An optional prefix character comes before a word if a letter or mark follows it.
    let skip = first.len_utf8();
    let prefixed = !newline(first) && kind & (LETTER | NUMBER) == 0;
    let starts = [
        prefixed.then_some(skip),
        (kind & (UPPER | LOWER) != 0).then_some(0),
    ];
    for start in starts.into_iter().flatten() {
        let word = &s[start..];
        let upper = run(word, |c| class(c) & UPPER != 0);
        // Give back characters until the lowercase half can match one.
        let turn = if word[upper..]
            .chars()
            .next()
            .is_some_and(|c| class(c) & LOWER != 0)
        {
            Some(upper)
        } else {
            word[..upper].rfind(|c| class(c) & LOWER != 0)
        };
        if let Some(turn) = turn {
            let end = start + turn + run(&word[turn..], |c| class(c) & LOWER != 0);
            return end + contraction(&s[end..]);
        }
    }
    for start in starts.into_iter().flatten() {
        let end = start + run(&s[start..], |c| class(c) & UPPER != 0);
        if end > start {
            return end + contraction(&s[end..]);
        }
    }
    if kind & NUMBER != 0 {
        return s
            .chars()
            .take(3)
            .take_while(|&c| class(c) & NUMBER != 0)
            .map(char::len_utf8)
            .sum();
    }
    let space = usize::from(first == ' ');
    let symbols = run(&s[space..], |c| class(c) & (LETTER | NUMBER | SPACE) == 0);
    if symbols > 0 {
        let end = space + symbols;
        return end + run(&s[end..], |c| newline(c) || c == '/');
    }
    let blank = run(s, |c| class(c) & SPACE != 0);
    if let Some(last) = s[..blank].rfind(newline) {
        return last + 1;
    }
    // Leave one space for the word that follows.
    match s[..blank].char_indices().next_back() {
        Some((last, _)) if last > 0 && blank < s.len() => last,
        _ => blank,
    }
}

/// Merge the lowest-ranked adjacent pair first, leftmost on a tie.
fn merge(piece: &[u8], base: usize, out: &mut Vec<usize>) {
    let n = piece.len();
    // A part starts at `i` and ends at `next[i]`.
    let mut next: Vec<usize> = (1..=n + 1).collect();
    let mut prev: Vec<usize> = (0..=n).map(|i| i.wrapping_sub(1)).collect();
    let mut pairs = vec![NONE; n];
    let mut heap = BinaryHeap::new();
    for i in 0..n - 1 {
        pairs[i] = rank(&piece[i..i + 2]);
        if pairs[i] != NONE {
            heap.push(Reverse((pairs[i], i)));
        }
    }
    while let Some(Reverse((best, i))) = heap.pop() {
        // Skip a pair that an earlier merge replaced.
        if pairs[i] != best {
            continue;
        }
        let gone = next[i];
        pairs[gone] = NONE;
        next[i] = next[gone];
        prev[next[i]] = i;
        for start in [i, prev[i]] {
            if start == usize::MAX {
                continue;
            }
            let mid = next[start];
            pairs[start] = if mid < n {
                rank(&piece[start..next[mid]])
            } else {
                NONE
            };
            if pairs[start] != NONE {
                heap.push(Reverse((pairs[start], start)));
            }
        }
    }
    let mut i = 0;
    while i < n {
        i = next[i];
        out.push(base + i);
    }
}

/// Byte offset at which each token of `text` ends. Stops soon after `limit` tokens.
pub fn ends(text: &str, limit: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() && out.len() < limit {
        let end = at + piece(&text[at..]);
        let bytes = &text.as_bytes()[at..end];
        if rank(bytes) != NONE {
            out.push(end);
        } else {
            merge(bytes, at, &mut out);
        }
        at = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiktoken_rs::{CoreBPE, o200k_base_singleton};

    fn check(bpe: &CoreBPE, text: &str) {
        let mut at = 0;
        let expected: Vec<_> = bpe
            ._decode_native_and_split(bpe.encode_ordinary(text))
            .map(|token| {
                at += token.len();
                at
            })
            .collect();
        assert_eq!(ends(text, usize::MAX), expected, "{text:?}");
    }

    #[test]
    fn boundaries_match_tiktoken() {
        let bpe = o200k_base_singleton();
        for text in [
            "",
            "don't DON'T we'LL they'reſ it'ſ o'clock 'S ''s",
            "HTTPServer parseURL Straße ǅungla ʰʰA あA Aあ かカ中A中",
            "a  b   c\n\n  d \r\n\t e  ",
            "  \n \u{a0}\u{2003}x // --\n/\n12345 ١٢٣٤ Ⅷ½",
            "e\u{301}\u{301} \u{301}\u{301}a !\u{301}B 😀👩‍👩‍👧 <|endoftext|>",
            include_str!("rank.rs"),
            include_str!("../README.md"),
        ] {
            check(bpe, text);
        }
        for unit in ["a", "ab", " ", "\n ", "=", "é", "漢字", "0", "Zz9_"] {
            check(bpe, &unit.repeat(700));
        }
    }

    #[test]
    fn boundaries_match_tiktoken_on_random_text() {
        let bpe = o200k_base_singleton();
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 16) as usize % n
        };
        let common: Vec<char> =
            "aabcestSTLMDREVlmdrev''  \n\r\t/._-(){}0123ſǅʰあ中\u{301}é٣\u{a0}😀"
                .chars()
                .collect();
        for _ in 0..4000 {
            let text: String = (0..next(48))
                .map(|_| match next(12) {
                    0 => char::from_u32(next(0x11_0000) as u32).unwrap_or('x'),
                    1 => char::from_u32(next(0x3000) as u32).unwrap_or('x'),
                    _ => common[next(common.len())],
                })
                .collect();
            check(bpe, &text);
        }
    }

    #[test]
    fn stops_after_the_limit() {
        let text = "one two three four five six";
        assert_eq!(ends(text, 3), [3, 7, 13]);
    }
}
