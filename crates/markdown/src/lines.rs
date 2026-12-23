//! Lines of text for a terminal: wrapped, with the style of every piece, without any toolkit.

use std::sync::Arc;

use crate::highlight::{Colour, highlight};
use crate::table;
use crate::tree::{Block, Document, Item, Run, same_link};
use crate::wrap::{Wrapper, append, units, width};

/// Narrower screens are treated as this wide.
pub const MIN_WIDTH: usize = 20;
/// Quotes and lists indent only while this much is left for the words.
const MIN_ROOM: usize = 9;
const MAX_RULE: usize = 40;

/// What a piece of a line is, so that a program can choose its colour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Role {
    /// Words.
    #[default]
    Text,
    /// Words of a heading of this level.
    Heading(u8),
    /// Words of the first row of a table.
    TableHead,
    /// Code inside a sentence.
    InlineCode,
    /// Code in a block.
    Code(Colour),
    /// The sign or number before a list item.
    Marker,
    /// The bar beside a quotation.
    QuoteBar,
    /// A drawn line.
    Rule,
    /// The address shown after a link.
    Address,
}

/// How a piece of a line looks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Style {
    /// What it is.
    pub role: Role,
    /// Bold.
    pub strong: bool,
    /// Italic.
    pub emphasis: bool,
    /// Struck through.
    pub strike: bool,
    /// Where it leads.
    pub link: Option<Arc<str>>,
}

impl Style {
    pub(crate) fn of(role: Role) -> Self {
        Self { role, ..Self::default() }
    }
}

/// A piece of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// The words, without a line break.
    pub text: String,
    /// Their look.
    pub style: Style,
}

/// One line on the screen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    /// From left to right.
    pub spans: Vec<Span>,
}

impl Line {
    /// The line without its style.
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

/// Lays blocks out in lines of at most `width` columns, at least [`MIN_WIDTH`]. A link is followed by its address in brackets
/// when the words do not show it.
///
/// Between two blocks stands an empty line. A program that keeps the lines of finished blocks lays out every block alone and
/// puts the empty line between them itself.
pub fn lines(blocks: &[Block], width: usize) -> Vec<Line> {
    let mut layout = Layout { width: width.max(MIN_WIDTH), indents: Vec::new(), out: Vec::new() };
    layout.blocks(blocks, false);
    layout.out
}

/// The document as plain text for the given width.
pub fn to_plain(document: &Document, width: usize) -> String {
    let mut out = String::new();
    for line in lines(&document.blocks, width) {
        for span in &line.spans {
            out.push_str(&span.text);
        }
        out.truncate(out.trim_end_matches(' ').len());
        out.push('\n');
    }
    out
}

struct Indent {
    /// Stands before the first line only.
    first: Option<Span>,
    /// Stands before the lines after it.
    rest: Span,
    width: usize,
}

struct Layout {
    width: usize,
    indents: Vec<Indent>,
    out: Vec<Line>,
}

impl Layout {
    fn room(&self) -> usize {
        self.width - self.indents.iter().map(|i| i.width).sum::<usize>()
    }

    /// Lays out something with a sign before its first line, if there is room for the sign.
    fn indented(&mut self, first: Option<Span>, rest: Span, inner: impl FnOnce(&mut Self)) {
        let indent = width(&rest.text);
        if self.room() < indent + MIN_ROOM {
            return inner(self);
        }
        self.indents.push(Indent { first, rest, width: indent });
        inner(self);
        self.indents.pop();
    }

    fn push(&mut self, spans: Vec<Span>) {
        let mut line = Vec::with_capacity(self.indents.len() + spans.len());
        for indent in &mut self.indents {
            let span = indent.first.take().unwrap_or_else(|| indent.rest.clone());
            append(&mut line, &span.text, &span.style);
        }
        line.extend(spans);
        self.out.push(Line { spans: line });
    }

    fn blocks(&mut self, blocks: &[Block], tight: bool) {
        for (i, block) in blocks.iter().enumerate() {
            if i > 0 && !tight {
                self.push(Vec::new());
            }
            match block {
                Block::Heading(h) => self.words(&h.text, &Style { strong: true, ..Style::of(Role::Heading(h.level)) }),
                Block::Paragraph(runs) => self.words(runs, &Style::default()),
                Block::List { start, tight, items } => self.list(*start, *tight, items),
                Block::Quote(inner) => {
                    let bar = Span { text: "│ ".to_owned(), style: Style::of(Role::QuoteBar) };
                    self.indented(None, bar, |s| s.blocks(inner, false));
                }
                Block::Code { language, text } => {
                    let rest = Span { text: "  ".to_owned(), style: Style::default() };
                    self.indented(None, rest, |s| s.code(language, text));
                }
                Block::Table(t) => match table::fit(t, self.room()) {
                    Some(lines) => lines.into_iter().for_each(|l| self.push(l)),
                    None => {
                        let entries = table::entries(t);
                        self.list(None, true, &entries);
                    }
                },
                Block::Rule => {
                    let text = "─".repeat(self.room().min(MAX_RULE));
                    self.push(vec![Span { text, style: Style::of(Role::Rule) }]);
                }
            }
        }
    }

    fn list(&mut self, start: Option<u64>, tight: bool, items: &[Item]) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 && !tight {
                self.push(Vec::new());
            }
            let sign = format!("{} ", marker(start, i, item.task));
            let rest = Span { text: " ".repeat(width(&sign)), style: Style::default() };
            self.indented(Some(Span { text: sign, style: Style::of(Role::Marker) }), rest, |s| {
                if item.blocks.is_empty() {
                    s.push(Vec::new());
                }
                s.blocks(&item.blocks, tight);
            });
        }
    }

    fn words(&mut self, runs: &[Run], base: &Style) {
        let mut wrapper = Wrapper::new(self.room());
        for (text, style) in styled(runs, base) {
            wrapper.text(&text, &style);
        }
        wrapper.end_line();
        for line in wrapper.lines {
            self.push(line);
        }
    }

    /// Code keeps its line breaks and spaces. A line that is too long continues on the next one.
    fn code(&mut self, language: &str, text: &str) {
        let room = self.room();
        let mut line = Vec::new();
        let mut used = 0;
        for piece in highlight(language, text) {
            let style = Style::of(Role::Code(piece.colour));
            for (i, part) in piece.text.split('\n').enumerate() {
                if i > 0 {
                    self.push(std::mem::take(&mut line));
                    used = 0;
                }
                for (unit, w) in units(part) {
                    let (unit, w) = if unit == "\t" { (&"    "[..4 - used % 4], 4 - used % 4) } else { (unit, w) };
                    if used + w > room {
                        self.push(std::mem::take(&mut line));
                        used = 0;
                    }
                    append(&mut line, unit, &style);
                    used += w;
                }
            }
        }
        self.push(line);
    }
}

/// The sign before a list item.
pub(crate) fn marker(start: Option<u64>, index: usize, task: Option<bool>) -> String {
    let sign = match start {
        None if task.is_some() => String::new(),
        None => "•".to_owned(),
        Some(n) => format!("{}.", n.saturating_add(index as u64)),
    };
    match task {
        None => sign,
        Some(done) => {
            let gap = if sign.is_empty() { "" } else { " " };
            format!("{sign}{gap}{}", if done { "[x]" } else { "[ ]" })
        }
    }
}

/// The words with their style, and after a link its address if the words do not say it.
pub(crate) fn styled(runs: &[Run], base: &Style) -> Vec<(String, Style)> {
    let mut out = Vec::with_capacity(runs.len());
    for group in runs.chunk_by(|a, b| same_link(a.link.as_ref(), b.link.as_ref())) {
        for run in group {
            let style = Style {
                role: if run.code { Role::InlineCode } else { base.role },
                strong: run.strong || base.strong,
                emphasis: run.emphasis,
                strike: run.strike,
                link: run.link.clone(),
            };
            out.push((run.text.clone(), style));
        }
        if let Some(link) = group.first().and_then(|r| r.link.as_ref())
            && !link.starts_with(['/', '#'])
            && !group.iter().flat_map(|r| r.text.chars()).eq(link.strip_prefix("mailto:").unwrap_or(link).chars())
        {
            let style = Style { link: Some(link.clone()), ..Style::of(Role::Address) };
            out.push((format!(" ({link})"), style));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::parse;

    const TEXT: &str = "# Three ways\n\nThe **cheapest** first, see [the page](https://a.example/p) or <https://b.example>:\n\n1. Use the cache\n2. Shorter answers\n   - in points\n   - [x] checked\n\n> Quoted words that go on for more than one line\n\n```rust\nfn main() {\n\tprintln!(\"halo, a line that is too long\");\n}\n```\n\n| Model | In |\n|---|--:|\n| Haiku | Rp 1.600 |\n| 語 | 9 |\n\n---\n";

    #[test]
    fn a_page_in_forty_columns() {
        assert_eq!(
            to_plain(&parse(TEXT), 40),
            "Three ways\n\nThe cheapest first, see the page\n(https://a.example/p) or\nhttps://b.example:\n\n1. Use the cache\n2. Shorter answers\n   • in points\n   [x] checked\n\n│ Quoted words that go on for more than\n│ one line\n\n  fn main() {\n      println!(\"halo, a line that is too\n   long\");\n  }\n\nModel        In\n─────  ────────\nHaiku  Rp 1.600\n語            9\n\n────────────────────────────────────────\n"
        );
    }

    #[test]
    fn a_wide_table_becomes_a_list() {
        let table = "| Model name | What it is good for | Price |\n|---|---|---|\n| A | Long answers and code | 1 |\n| B | | 2 |\n";
        assert_eq!(
            to_plain(&parse(table), 24),
            "• Model name: A\n  What it is good for:\n  Long answers and code\n  Price: 1\n• Model name: B\n  Price: 2\n"
        );
    }

    #[test]
    fn styles_reach_the_line() {
        let lines = lines(&parse("a **b** `c` [d](/e)").blocks, 80);
        let spans: Vec<_> = lines[0].spans.iter().map(|s| (s.text.as_str(), s.style.strong, s.style.role)).collect();
        assert_eq!(
            spans,
            [
                ("a ", false, Role::Text),
                ("b", true, Role::Text),
                (" ", false, Role::Text),
                ("c", false, Role::InlineCode),
                (" ", false, Role::Text),
                ("d", false, Role::Text)
            ]
        );
        assert_eq!(lines[0].spans[5].style.link.as_deref(), Some("/e"));
    }

    proptest! {
        #[test]
        fn no_line_is_too_long(
            bits in prop::collection::vec(prop_oneof![
                prop::sample::select(vec!["> ", "- ", "1. ", "\n", "\n\n", "```\n", "    ", "\t", "| a | b |\n|--|--|\n| c", "|", "語", "👩\u{200d}💻",
                    "averylongwordthatdoesnotfit", " ", "# ", "[x](https://a.example)", "**", "`", "क्ष"]).prop_map(str::to_owned),
                any::<String>(),
            ], 0..40),
            room in 0usize..100,
        ) {
            for line in lines(&parse(&bits.concat()).blocks, room) {
                let text = line.text();
                prop_assert!(width(&text) <= room.max(MIN_WIDTH), "{:?}", text);
                prop_assert!(!text.contains(['\n', '\t']));
            }
        }
    }
}
