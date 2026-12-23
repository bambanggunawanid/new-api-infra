//! Finds places where a text can be cut so that both parts mean the same as before.
//!
//! The rules are those of CommonMark for lines at the left edge. Where they do not suffice, the parser itself is asked, each
//! time only after the text has doubled, so that the work stays linear. A cut that is missed costs time, never correctness;
//! `tests/tree.rs` compares the result with the parser's reading of the whole text.

use pulldown_cmark::{Event, Parser};

use crate::limits::{item_length, options, shallow};

/// Reads complete lines and says where a block of the top level has ended for good.
#[derive(Debug, Default)]
pub(crate) struct Splitter {
    /// The fence that is open at the left edge.
    fence: Option<Fence>,
    /// This part has a line with text.
    content: bool,
    /// The line before was empty.
    blank: bool,
    /// A list may be open: another item after an empty line would continue it.
    list: bool,
    /// Raw HTML or an indented fence: only the parser knows whether an empty line ends it.
    unsure: bool,
    /// A definition can run over several lines, also over one that looks like a fence.
    definition: bool,
    /// Ask the parser only when the part is this long.
    ask_at: usize,
}

#[derive(Debug, Clone, Copy)]
struct Fence {
    mark: u8,
    length: usize,
}

impl Splitter {
    /// Takes the line `part[at..]` of the part that began at the last cut. Returns the place of a new cut, if there is one:
    /// before this line or behind it.
    pub fn line(&mut self, part: &str, at: usize) -> Option<usize> {
        let line = &part[at..];
        if let Some(fence) = self.fence {
            if closes(line, fence) {
                *self = Self::default();
                return Some(part.len());
            }
            return None;
        }
        if line.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n')) {
            self.blank = true;
            return None;
        }
        let indent = line.bytes().take_while(|b| *b == b' ').count();
        let rest = &line[indent..];
        let edge = indent == 0 && !rest.starts_with('\t');
        let fence = opens(rest);
        let cut = self.content && edge && self.may_cut(part, at, rest, fence.is_some());
        if cut {
            *self = Self::default();
        }
        if indent < 4 {
            if let Some(fence) = fence {
                if edge && !self.unsure && !self.definition {
                    self.fence = Some(fence);
                } else {
                    self.unsure = true;
                }
            }
            self.unsure |= rest.starts_with('<');
            self.definition |= rest.starts_with('[');
            self.list |= item_length(rest).is_some();
        }
        self.content = true;
        self.blank = false;
        cut.then_some(at)
    }

    fn may_cut(&mut self, part: &str, at: usize, rest: &str, fence: bool) -> bool {
        let new_block = self.blank && !(self.list && item_length(rest).is_some());
        if !self.unsure {
            return new_block || (fence && !self.definition);
        }
        if !new_block || at < self.ask_at {
            return false;
        }
        self.ask_at = at * 2;
        starts_block(part, at)
    }
}

/// Whether the parser begins a block of the top level at this place.
fn starts_block(part: &str, at: usize) -> bool {
    let (at, part) = (shallow(&part[..at]).len(), shallow(part));
    let mut depth = 0usize;
    for (event, range) in Parser::new_ext(&part, options(&part)).into_offset_iter() {
        match event {
            Event::Start(_) => {
                if depth == 0 && range.start == at {
                    return true;
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Rule if depth == 0 && range.start == at => return true,
            _ => {}
        }
    }
    false
}

fn opens(rest: &str) -> Option<Fence> {
    let mark = *rest.as_bytes().first().filter(|b| matches!(b, b'`' | b'~'))?;
    let length = rest.bytes().take_while(|b| *b == mark).count();
    // Backticks followed by more backticks are code inside a sentence.
    (length >= 3 && (mark == b'~' || !rest[length..].contains('`'))).then_some(Fence { mark, length })
}

// The parser does not take a tab after the closing fence, so neither do we.
fn closes(line: &str, fence: Fence) -> bool {
    let rest = line.trim_start_matches(' ');
    let length = rest.bytes().take_while(|b| *b == fence.mark).count();
    line.len() - rest.len() < 4 && length >= fence.length && rest[length..].bytes().all(|b| matches!(b, b' ' | b'\n'))
}
