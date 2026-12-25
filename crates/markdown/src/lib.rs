//! Markdown to one tree, and text made safe for terminals. No I/O.
//!
//! [`parse`] turns a whole text into a [`Document`]; [`Stream`] does the same for a text that is still being written.
//! Everything in the tree has gone through [`clean`], so a terminal, a window or a chat may show it as it is.
//! The caller limits the length of the text; the work and the memory grow in step with it.

mod anchor;
mod build;
mod chunks;
mod clean;
mod highlight;
mod html;
mod limits;
mod lines;
mod link;
mod split;
mod stream;
mod table;
mod telegram;
mod tree;
mod wrap;

pub use clean::{Cleaner, clean};
pub use highlight::{Colour, Piece, highlight};
pub use html::{escape, to_html};
pub use lines::{Line, MIN_WIDTH, Role, Span, Style, lines, to_plain};
pub use link::safe_target;
pub use stream::{Finished, Stream};
pub use telegram::{Entity, EntityKind, MAX_ENTITIES, MAX_MESSAGE, Message, to_telegram};
pub use tree::{Alignment, Block, Cell, Document, Heading, Item, Run, Table, runs_text};

/// Reads a whole Markdown text.
pub fn parse(text: &str) -> Document {
    let mut stream = Stream::new();
    stream.push(text);
    stream.finish().document
}
