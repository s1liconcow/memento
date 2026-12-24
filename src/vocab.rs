// Layout shared by build.rs, which writes the table, and tokens.rs, which reads it.
/// Slots are a power of two, at most 38% full. Zero marks an empty slot.
pub const SLOTS: usize = 1 << 19;
/// The low bits hold the rank plus one. The rest hold hash bits that skip most comparisons.
pub const RANK_BITS: u32 = 18;

pub fn hash(bytes: &[u8]) -> u64 {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut h = bytes.len() as u64;
    for chunk in bytes.chunks(8) {
        let mut word = [0; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        h = (h ^ u64::from_le_bytes(word)).wrapping_mul(K);
        h ^= h >> 32;
    }
    h
}
/// First slot to probe and the fingerprint stored above the rank.
pub fn slot(bytes: &[u8]) -> (usize, u32) {
    let h = hash(bytes);
    (
        h as usize % SLOTS,
        (h >> 32) as u32 >> RANK_BITS << RANK_BITS,
    )
}

pub const UPPER: u8 = 1; // Lu, Lt, Lm, Lo and M
pub const LOWER: u8 = 2; // Ll, Lm, Lo and M
pub const LETTER: u8 = 4;
pub const NUMBER: u8 = 8;
pub const SPACE: u8 = 16;
