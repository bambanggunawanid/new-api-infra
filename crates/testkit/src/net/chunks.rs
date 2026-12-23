use bytes::{Bytes, BytesMut};
use rand::rngs::StdRng;
use rand::{RngExt as _, SeedableRng as _};

/// How the bytes of an answer are cut into chunks on their way out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Chunks {
    /// One chunk per event, as the real services usually do.
    #[default]
    Events,
    /// A chunk every so many bytes, wherever that falls: inside a word, a number or a character.
    Every(usize),
    /// Chunks of 1 to `most` bytes. The same seed cuts in the same places.
    Random {
        /// Decides the places.
        seed: u64,
        /// The largest chunk.
        most: usize,
    },
}

/// Collects events and hands out chunks.
#[derive(Debug)]
pub(crate) struct Slicer {
    how: Chunks,
    dice: StdRng,
    wanted: usize,
    waiting: BytesMut,
}

impl Slicer {
    pub(crate) fn new(how: Chunks) -> Self {
        let seed = if let Chunks::Random { seed, .. } = how { seed } else { 0 };
        let mut slicer = Self { how, dice: StdRng::seed_from_u64(seed), wanted: 0, waiting: BytesMut::new() };
        slicer.wanted = slicer.size();
        slicer
    }

    fn size(&mut self) -> usize {
        match self.how {
            Chunks::Events => 1,
            Chunks::Every(bytes) => bytes.max(1),
            Chunks::Random { most, .. } => self.dice.random_range(1..=most.max(1)),
        }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.waiting.extend_from_slice(bytes);
    }

    /// The next chunk. With `rest` also one that is smaller than asked, because nothing follows for now.
    pub(crate) fn next(&mut self, rest: bool) -> Option<Bytes> {
        if self.waiting.is_empty() || (!rest && self.waiting.len() < self.wanted) {
            return None;
        }
        if self.how == Chunks::Events {
            return Some(self.waiting.split().freeze());
        }
        let chunk = self.waiting.split_to(self.wanted.min(self.waiting.len())).freeze();
        self.wanted = self.size();
        Some(chunk)
    }
}
