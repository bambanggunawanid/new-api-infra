use std::hash::BuildHasher as _;
use std::sync::LazyLock;

use super::MOST_KEYS;
use super::refusal::Fault;
use crate::json::{Text, with_unescaped};

/// Two random numbers of this process. Without them anybody could calculate keys that share one hash, and each of
/// these would be compared with all earlier ones.
static SEED: LazyLock<(u64, u64)> = LazyLock::new(|| {
    let random = std::hash::RandomState::new();
    (random.hash_one(1), random.hash_one(2) | 1)
});

/// Multiplies to 128 bits and folds the two halves together, eight bytes at a time. The keyed hash of the standard
/// library is several times slower on short keys, and bodies made of short keys are the dearest ones.
fn hash((start, factor): (u64, u64), name: &[u8]) -> u64 {
    let mix = |state: u64, word: u64| {
        let wide = u128::from(state ^ word) * u128::from(factor);
        #[expect(clippy::cast_possible_truncation, reason = "both halves are used")]
        let folded = wide as u64 ^ (wide >> 64) as u64;
        folded.wrapping_add(start)
    };
    let (words, rest) = name.as_chunks::<8>();
    let state = words.iter().fold(start, |state, word| mix(state, u64::from_le_bytes(*word)));
    let last = rest.iter().fold(0, |last, byte| last << 8 | u64::from(*byte));
    mix(mix(state, last), name.len() as u64)
}

/// The keys of one object, to find a doubled one.
///
/// Keys are compared by a hash first, and even that only when the filter says that the key may have been there. So the
/// largest body of short keys stays cheap.
pub(super) struct Keys {
    seed: (u64, u64),
    filter: [u64; 16],
    hashes: Vec<u64>,
    keys: Vec<Text>,
}

impl Default for Keys {
    fn default() -> Self {
        Self { seed: *SEED, filter: [0; 16], hashes: Vec::new(), keys: Vec::new() }
    }
}

impl Keys {
    /// Remembers a key; refuses it when it was there before, or when there are too many. `name` is the key without its
    /// escapes.
    pub fn add(&mut self, body: &[u8], name: &[u8], key: Text) -> Result<(), Fault> {
        let hash = hash(self.seed, name);
        let (word, bit) = ((hash >> 6 & 15) as usize, hash & 63);
        let maybe = self.filter[word] >> bit & 1 == 1;
        if maybe && self.has(body, hash, name) {
            return Err(Fault::doubled(key.span.start));
        }
        self.filter[word] |= 1 << bit;
        if self.keys.len() == MOST_KEYS {
            return Err(Fault::wrong(key.span.start, "An object may have at most 100 keys here."));
        }
        self.hashes.push(hash);
        self.keys.push(key);
        Ok(())
    }

    fn has(&self, body: &[u8], hash: u64, wanted: &[u8]) -> bool {
        self.hashes.contains(&hash)
            && self
                .hashes
                .iter()
                .zip(&self.keys)
                .any(|(old, key)| *old == hash && with_unescaped(key.span.of(body), |k| k == wanted))
    }

    pub fn clear(&mut self) {
        self.filter = [0; 16];
        self.hashes.clear();
        self.keys.clear();
    }
}

/// One bit for each key the scanner reads in an object, so that a doubled one is refused without a list.
#[derive(Default)]
pub(super) struct Once(u32);

impl Once {
    pub const fn add(&mut self, number: u32, at: usize) -> Result<(), Fault> {
        if self.0 >> number & 1 == 1 {
            return Err(Fault::doubled(at));
        }
        self.0 |= 1 << number;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_differ_by_key_and_by_seed() {
        let names: Vec<String> = (0..20_000).map(|i| format!("{i:x}")).chain((0..40).map(|n| "\0".repeat(n))).collect();
        let of = |seed| names.iter().map(|n| hash(seed, n.as_bytes())).collect::<std::collections::HashSet<_>>();
        let (one, other) = (of((1, 0x9E37_79B9_7F4A_7C15)), of(*SEED));
        assert_eq!((one.len(), other.len()), (names.len(), names.len()));
        assert!(one.is_disjoint(&other));
    }
}
