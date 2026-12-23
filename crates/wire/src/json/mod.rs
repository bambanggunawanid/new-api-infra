//! Reading JSON without building a tree: a cursor over a whole text, a view of one value in it, and a parser that takes
//! the text in pieces of any size.

mod cursor;
mod node;
pub(crate) mod push;
mod text;

pub use cursor::Kind;
pub(crate) use cursor::{Broken, Cursor, Text, plain_run};
pub(crate) use node::Node;
pub(crate) use text::{escape_into, plain_integer, quote, unescape, with_unescaped};

/// A range of bytes in a body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    /// The first byte.
    pub start: usize,
    /// The byte after the last.
    pub end: usize,
}

impl Span {
    pub(crate) const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Its length in bytes.
    pub const fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Whether it has no bytes.
    pub const fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// The bytes of `body` in this range; empty when the range does not belong to this body.
    pub fn of(self, body: &[u8]) -> &[u8] {
        body.get(self.start..self.end).unwrap_or_default()
    }
}
