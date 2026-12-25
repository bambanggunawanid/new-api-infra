//! Reading a text while it is being written.

use std::collections::HashSet;
use std::collections::hash_map::Entry;

use crate::anchor::Names;
use crate::build::{Definitions, build};
use crate::chunks::Splitter;
use crate::clean::Cleaner;
use crate::tree::{Block, Document};

/// Takes a text piece by piece. The pieces may end anywhere, also inside a word or an escape sequence.
///
/// [`push`](Self::push) is cheap; [`blocks`](Self::blocks) reads again only the part that can still change, so call it when
/// something is drawn, not for every piece.
#[derive(Debug, Default)]
pub struct Stream {
    cleaner: Cleaner,
    splitter: Splitter,
    /// Clean text whose blocks are not finished.
    tail: String,
    /// Everything before this place in `tail` has been looked at line by line.
    seen: usize,
    /// The finished blocks, then those of `tail` if `fresh`.
    blocks: Vec<Block>,
    finished: usize,
    fresh: bool,
    names: Names,
    known: Definitions,
    /// Finished parts that use a label nobody has defined yet.
    waiting: Vec<Waiting>,
}

#[derive(Debug)]
struct Waiting {
    source: String,
    first: usize,
    missing: HashSet<String>,
}

/// The end of a [`Stream`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// The same document as [`parse`](crate::parse) gives for the whole text.
    pub document: Document,
    /// Blocks before this one are as they were. It is smaller than the last [`Stream::finished`] only when the end of the text
    /// defined the address of a link used earlier.
    pub changed_from: usize,
}

impl Stream {
    /// An empty text.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a piece of text.
    pub fn push(&mut self, piece: &str) {
        if piece.is_empty() {
            return;
        }
        let mut from = self.tail.len();
        self.cleaner.push(piece, &mut self.tail);
        self.fresh = false;
        let mut start = 0;
        // Only the new text is searched: a line may be long and come in many pieces.
        while let Some(length) = self.tail[from..].find('\n') {
            from += length + 1;
            start = self.line(start, from);
        }
        self.drop_front(start);
    }

    /// The number of blocks that will not change any more. Their place in [`blocks`](Self::blocks) is stable too.
    pub fn finished(&self) -> usize {
        self.finished
    }

    /// All blocks as they stand now. An open code fence is a code block already.
    pub fn blocks(&mut self) -> &[Block] {
        if !self.fresh {
            self.blocks.truncate(self.finished);
            let mut built = build(calm(&self.tail), &self.known);
            Names::default().assign(&mut built.blocks, Some(&self.names));
            self.blocks.append(&mut built.blocks);
            self.fresh = true;
        }
        &self.blocks
    }

    /// Ends the text.
    pub fn finish(mut self) -> Finished {
        self.blocks.truncate(self.finished);
        let mut start = 0;
        if self.seen < self.tail.len() {
            start = self.line(0, self.tail.len());
        }
        let before = self.finished;
        self.commit(start, self.tail.len());
        let mut changed_from = before;
        // Links whose address came later than their use.
        for part in std::mem::take(&mut self.waiting) {
            if !part.missing.iter().any(|label| self.known.targets.contains_key(label)) {
                continue;
            }
            let again = build(&part.source, &self.known);
            self.known.allowance = again.allowance;
            // Definitions change words, not the number of blocks.
            for (old, new) in self.blocks.iter_mut().skip(part.first).zip(again.blocks) {
                *old = new;
            }
            changed_from = changed_from.min(part.first);
        }
        if changed_from < before {
            // A heading may read differently now, and with it the names of those after it.
            Names::default().assign(&mut self.blocks, None);
        }
        Finished { document: Document { blocks: self.blocks }, changed_from }
    }

    /// Looks at the line that ends at `end`. Returns where the unfinished part begins now.
    fn line(&mut self, start: usize, end: usize) -> usize {
        let cut = self.splitter.line(&self.tail[start..end], self.seen - start);
        self.seen = end;
        match cut {
            Some(cut) => {
                self.commit(start, start + cut);
                start + cut
            }
            None => start,
        }
    }

    fn commit(&mut self, start: usize, end: usize) {
        self.blocks.truncate(self.finished);
        let source = &self.tail[start..end];
        let mut built = build(source, &self.known);
        self.names.assign(&mut built.blocks, None);
        // The addresses together may be as long as the text.
        self.known.allowance = built.allowance.saturating_add(source.len());
        let first = self.blocks.len();
        self.blocks.append(&mut built.blocks);
        self.finished = self.blocks.len();
        for (label, target) in built.defined.drain(..) {
            // The first definition of a label counts.
            if let Entry::Vacant(place) = self.known.targets.entry(label) {
                place.insert(target);
            }
        }
        if !built.missing.is_empty() {
            self.waiting.push(Waiting { source: source.to_owned(), first, missing: built.missing });
        }
    }

    fn drop_front(&mut self, length: usize) {
        if length > 0 {
            self.tail.drain(..length);
            self.seen -= length;
        }
    }
}

/// Leaves out a last line of only `-` or `=`. It would turn the paragraph above into a heading for a moment, although most
/// often a list or a table follows.
fn calm(tail: &str) -> &str {
    let start = tail.rfind('\n').map_or(0, |i| i + 1);
    let line = tail[start..].trim();
    if !line.is_empty() && line.bytes().all(|b| matches!(b, b'-' | b'=')) { &tail[..start] } else { tail }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1500))]

        /// Reading a text in the parts that the splitter makes gives the same tree as reading it whole.
        #[test]
        fn cutting_changes_nothing(
            bits in prop::collection::vec(prop::sample::select(vec![
                "\n", "\n", "\n\n", "\n\n", "\n\n", " ", "  ", "   ", "    ", "\t", "a", "b", "- ", "* ", "1. ", "2) ", "> ", ">", "```", "```",
                "````", "~~~", "``` x`", "`", "---", "===", "# ", "<div>", "</div>", "<pre>", "</pre>", "<!--", "-->", "<?", "?>", "<x>",
                "[c]", "[ ] ", "\"", "'", "|", "| a | b |\n|--|--|", "**", "\\",
            ]), 0..50),
        ) {
            let text = bits.concat();
            let mut whole = build(&text, &Definitions::default()).blocks;
            Names::default().assign(&mut whole, None);
            prop_assert_eq!(crate::parse(&text).blocks, whole);
        }
    }
}
