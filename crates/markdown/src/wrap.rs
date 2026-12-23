//! Breaking text into lines by the room it takes on a screen.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::lines::{Span, Style};

/// The number of columns a text takes.
pub(crate) fn width(text: &str) -> usize {
    if text.is_ascii() { text.len() } else { units(text).map(|(_, w)| w).sum() }
}

/// The parts of a text that stay together, with their width.
pub(crate) fn units(text: &str) -> impl Iterator<Item = (&str, usize)> {
    text.graphemes(true).flat_map(|g| {
        // A very long cluster would not fit a line; programs draw such a thing letter by letter anyway.
        let apart = UnicodeWidthStr::width(g) > 4;
        g.split_inclusive(move |_| apart).map(|part| (part, UnicodeWidthStr::width(part)))
    })
}

/// Adds text to a line; neighbours in the same style become one span.
pub(crate) fn append(line: &mut Vec<Span>, text: &str, style: &Style) {
    if text.is_empty() {
        return;
    }
    match line.last_mut() {
        Some(last) if last.style == *style => last.text.push_str(text),
        _ => line.push(Span { text: text.to_owned(), style: style.clone() }),
    }
}

/// Fills lines of at most `room` columns with words. A word that is too long for a line is cut.
pub(crate) struct Wrapper {
    room: usize,
    pub lines: Vec<Vec<Span>>,
    line: Vec<Span>,
    used: usize,
    word: Vec<Span>,
    word_width: usize,
    /// Spaces between the line and the word. They vanish when the line breaks there.
    gap: Vec<Span>,
    gap_width: usize,
}

impl Wrapper {
    pub fn new(room: usize) -> Self {
        Self {
            room: room.max(4),
            lines: Vec::new(),
            line: Vec::new(),
            used: 0,
            word: Vec::new(),
            word_width: 0,
            gap: Vec::new(),
            gap_width: 0,
        }
    }

    pub fn text(&mut self, text: &str, style: &Style) {
        if text.is_ascii() {
            // Whole words at once: almost all text takes this way.
            for part in text.split_inclusive([' ', '\t', '\n']) {
                let word = part.trim_end_matches([' ', '\t', '\n']);
                if word.len() + self.word_width <= self.room {
                    self.join(word, word.len(), style);
                } else {
                    for i in 0..word.len() {
                        self.join(&word[i..=i], 1, style);
                    }
                }
                self.space(&part[word.len()..], style);
            }
            return;
        }
        for (unit, w) in units(text) {
            if matches!(unit, " " | "\t" | "\n") {
                self.space(unit, style);
            } else {
                self.join(unit, w, style);
                // Chinese and Japanese are written without spaces; a line may end after each sign.
                if w == 2 {
                    self.end_word();
                }
            }
        }
    }

    fn space(&mut self, space: &str, style: &Style) {
        match space {
            "" => {}
            "\n" => self.end_line(),
            _ => {
                self.end_word();
                append(&mut self.gap, " ", style);
                self.gap_width += 1;
            }
        }
    }

    fn join(&mut self, unit: &str, w: usize, style: &Style) {
        if self.word_width + w > self.room {
            self.end_word();
        }
        append(&mut self.word, unit, style);
        self.word_width += w;
    }

    fn end_word(&mut self) {
        if self.word.is_empty() {
            return;
        }
        if self.used + self.gap_width + self.word_width > self.room {
            self.lines.push(std::mem::take(&mut self.line));
            self.used = 0;
        } else {
            for span in self.gap.drain(..) {
                append(&mut self.line, &span.text, &span.style);
            }
            self.used += self.gap_width;
        }
        self.gap.clear();
        self.gap_width = 0;
        for span in self.word.drain(..) {
            append(&mut self.line, &span.text, &span.style);
        }
        self.used += std::mem::take(&mut self.word_width);
    }

    /// Ends the line, also an empty one.
    pub fn end_line(&mut self) {
        self.end_word();
        self.gap.clear();
        self.gap_width = 0;
        self.lines.push(std::mem::take(&mut self.line));
        self.used = 0;
    }
}
