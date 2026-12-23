//! From the parser's events to the tree.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use pulldown_cmark::{BrokenLink, CodeBlockKind, Event, LinkType, Parser, Tag, TagEnd};

use crate::clean::{clean, is_unsafe};
use crate::limits::{options, shallow};
use crate::link::safe_target;
use crate::tree::{Alignment, Block, Cell, Heading, Item, Run, Table, same_link};

/// Quotes and lists nested deeper than this are shown at this depth. It keeps every walk over the tree shallow.
const MAX_DEPTH: usize = 24;

/// Addresses defined with `[label]: address`.
#[derive(Debug)]
pub(crate) struct Definitions {
    /// By [`label_key`]. The value is empty when the address is not allowed.
    pub targets: HashMap<String, Option<Arc<str>>>,
    /// How many bytes of addresses may still be put into the document. One long address used by thousands of short links
    /// would make the output hundreds of times longer than the text.
    pub allowance: usize,
}

impl Default for Definitions {
    fn default() -> Self {
        Self { targets: HashMap::new(), allowance: 100_000 }
    }
}

/// What one part of the text gave.
#[derive(Debug, Default)]
pub(crate) struct Built {
    pub blocks: Vec<Block>,
    /// Definitions found in this part, in order.
    pub defined: Vec<(String, Option<Arc<str>>)>,
    /// Labels used here that nobody has defined so far.
    pub missing: HashSet<String>,
    /// What is left of the allowance.
    pub allowance: usize,
}

/// Labels are compared without regard to case and to the amount of white space.
fn label_key(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for word in label.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word.to_lowercase());
    }
    out
}

/// Parses one part of a text. `known` holds the definitions of the parts before it.
pub(crate) fn build(text: &str, known: &Definitions) -> Built {
    let missing = RefCell::new(HashSet::new());
    let lookup = |link: BrokenLink<'_>| {
        let key = label_key(&link.reference);
        if known.targets.contains_key(&key) {
            // The builder finds the shared address by the label.
            return Some(("".into(), "".into()));
        }
        missing.borrow_mut().insert(key);
        None
    };
    let text = &*shallow(text);
    let parser = Parser::new_with_broken_link_callback(text, options(text), Some(lookup));
    let mut found: Vec<_> = parser.reference_definitions().iter().collect();
    found.sort_by_key(|(_, d)| d.span.start);
    let defined = found.into_iter().map(|(label, d)| (label_key(label), safe_target(&d.dest).map(Arc::from))).collect();

    let mut builder = Builder::new(known);
    for event in parser {
        builder.event(event);
    }
    builder.end_text();
    Built { blocks: builder.root, defined, missing: missing.into_inner(), allowance: builder.allowance }
}

enum Frame {
    Quote(Vec<Block>),
    List { start: Option<u64>, loose: bool, items: Vec<Item> },
    Item(Item),
}

/// What the text now read belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaf {
    /// Nothing is open. Text that comes now is the content of a tight list item.
    None,
    Paragraph,
    Heading(u8),
    Code,
    Html,
    Cell,
}

struct Builder<'a> {
    known: &'a Definitions,
    allowance: usize,
    root: Vec<Block>,
    frames: Vec<Frame>,
    /// Quotes, lists and items open beyond the depth limit.
    skipped: usize,
    leaf: Leaf,
    runs: Vec<Run>,
    strong: usize,
    emphasis: usize,
    strike: usize,
    /// Links can stand inside the description of a picture inside a link, so there can be several.
    links: Vec<Option<Arc<str>>>,
    language: String,
    literal: String,
    table: Table,
    row: Vec<Cell>,
}

impl<'a> Builder<'a> {
    fn new(known: &'a Definitions) -> Self {
        Self {
            known,
            allowance: known.allowance,
            root: Vec::new(),
            frames: Vec::new(),
            skipped: 0,
            leaf: Leaf::None,
            runs: Vec::new(),
            strong: 0,
            emphasis: 0,
            strike: 0,
            links: Vec::new(),
            language: String::new(),
            literal: String::new(),
            table: Table::default(),
            row: Vec::new(),
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => match self.leaf {
                Leaf::Code | Leaf::Html => self.literal.push_str(&visible(&t)),
                _ => self.text(&t, false),
            },
            Event::Html(t) => self.literal.push_str(&visible(&t)),
            Event::Code(t) => self.text(&t, true),
            Event::InlineHtml(t) => self.text(&t, false),
            Event::SoftBreak => self.run(" ".to_owned(), false),
            Event::HardBreak => self.run("\n".to_owned(), false),
            Event::Rule => {
                self.end_text();
                self.add(Block::Rule);
            }
            Event::TaskListMarker(done) => {
                if self.skipped == 0
                    && let Some(Frame::Item(item)) = self.frames.last_mut()
                {
                    item.task = Some(done);
                }
            }
            // Not switched on.
            Event::InlineMath(t) | Event::DisplayMath(t) | Event::FootnoteReference(t) => self.text(&t, false),
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                self.open(Leaf::Paragraph);
                if self.skipped == 0
                    && let [.., Frame::List { loose, .. }, Frame::Item(_)] = self.frames.as_mut_slice()
                {
                    *loose = true;
                }
            }
            Tag::Heading { level, .. } => self.open(Leaf::Heading(level as u8)),
            Tag::BlockQuote(_) => self.nest(1, Frame::Quote(Vec::new())),
            // An item always has its list: both fit or neither.
            Tag::List(start) => self.nest(2, Frame::List { start, loose: false, items: Vec::new() }),
            Tag::Item => self.nest(1, Frame::Item(Item::default())),
            Tag::CodeBlock(kind) => {
                self.open(Leaf::Code);
                self.literal.clear();
                self.language = match kind {
                    CodeBlockKind::Fenced(info) => language(&info),
                    CodeBlockKind::Indented => String::new(),
                };
            }
            Tag::HtmlBlock => {
                self.open(Leaf::Html);
                self.literal.clear();
            }
            Tag::Table(alignments) => {
                self.end_text();
                let alignments = alignments.into_iter().map(|a| match a {
                    pulldown_cmark::Alignment::None => Alignment::None,
                    pulldown_cmark::Alignment::Left => Alignment::Left,
                    pulldown_cmark::Alignment::Center => Alignment::Center,
                    pulldown_cmark::Alignment::Right => Alignment::Right,
                });
                self.table = Table { alignments: alignments.collect(), ..Table::default() };
            }
            Tag::TableHead | Tag::TableRow => self.row.clear(),
            Tag::TableCell => self.open(Leaf::Cell),
            Tag::Emphasis => self.emphasis += 1,
            Tag::Strong => self.strong += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { link_type, dest_url, id, .. } => {
                let target = match link_type {
                    LinkType::Email => safe_target(&format!("mailto:{dest_url}")).map(Arc::from),
                    LinkType::ReferenceUnknown | LinkType::CollapsedUnknown | LinkType::ShortcutUnknown => {
                        let target = self.known.targets.get(&label_key(&id)).cloned().flatten();
                        let left = self.allowance.checked_sub(target.as_ref().map_or(0, |t| t.len()));
                        self.allowance = left.unwrap_or(0);
                        target.filter(|_| left.is_some())
                    }
                    _ => safe_target(&dest_url).map(Arc::from),
                };
                self.links.push(target);
            }
            // The description of a picture is shown as text; its address is never opened.
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) => self.end_text(),
            TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item => self.unnest(),
            TagEnd::CodeBlock => {
                let mut text = std::mem::take(&mut self.literal);
                if text.ends_with('\n') {
                    text.pop();
                }
                self.leaf = Leaf::None;
                let language = std::mem::take(&mut self.language);
                self.add(Block::Code { language, text });
            }
            TagEnd::HtmlBlock => {
                let text = std::mem::take(&mut self.literal);
                self.leaf = Leaf::Paragraph;
                self.run(text.trim_end().to_owned(), false);
                self.end_text();
            }
            TagEnd::TableCell => {
                self.leaf = Leaf::None;
                self.row.push(std::mem::take(&mut self.runs));
            }
            TagEnd::TableHead => self.table.header = std::mem::take(&mut self.row),
            TagEnd::TableRow => {
                let filled = self.row.iter().rposition(|c| !c.is_empty()).map_or(0, |i| i + 1);
                self.row.truncate(filled);
                self.row.shrink_to_fit();
                self.table.rows.push(std::mem::take(&mut self.row));
            }
            TagEnd::Table => {
                let table = std::mem::take(&mut self.table);
                self.add(Block::Table(table));
            }
            TagEnd::Emphasis => self.emphasis = self.emphasis.saturating_sub(1),
            TagEnd::Strong => self.strong = self.strong.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => {
                self.links.pop();
            }
            _ => {}
        }
    }

    fn open(&mut self, leaf: Leaf) {
        self.end_text();
        self.leaf = leaf;
    }

    /// Closes the paragraph or heading that is open.
    fn end_text(&mut self) {
        let leaf = std::mem::replace(&mut self.leaf, Leaf::None);
        let runs = std::mem::take(&mut self.runs);
        match leaf {
            Leaf::Heading(level) => self.add(Block::Heading(Heading { level, anchor: String::new(), text: runs })),
            _ if runs.is_empty() => {}
            _ => self.add(Block::Paragraph(runs)),
        }
    }

    fn nest(&mut self, needs: usize, frame: Frame) {
        self.end_text();
        if self.skipped > 0 || self.frames.len() + needs > MAX_DEPTH {
            self.skipped += 1;
        } else {
            self.frames.push(frame);
        }
    }

    fn unnest(&mut self) {
        self.end_text();
        if self.skipped > 0 {
            self.skipped -= 1;
            return;
        }
        match self.frames.pop() {
            Some(Frame::Quote(blocks)) => self.add(Block::Quote(blocks)),
            Some(Frame::List { start, loose, items }) => self.add(Block::List { start, tight: !loose, items }),
            Some(Frame::Item(item)) => {
                if let Some(Frame::List { items, .. }) = self.frames.last_mut() {
                    items.push(item);
                }
            }
            None => {}
        }
    }

    fn add(&mut self, block: Block) {
        match self.frames.last_mut() {
            Some(Frame::Quote(blocks) | Frame::Item(Item { blocks, .. })) => blocks.push(block),
            Some(Frame::List { .. }) | None => self.root.push(block),
        }
    }

    fn text(&mut self, text: &str, code: bool) {
        let mut text = visible(text).into_owned();
        // Inside a sentence every gap is a space. A line break can only come from a character code such as `&#10;`.
        if text.contains(['\n', '\t']) {
            text = text.replace(['\n', '\t'], " ");
        }
        self.run(text, code);
    }

    fn run(&mut self, text: String, code: bool) {
        if text.is_empty() {
            return;
        }
        let link = self.links.iter().rev().flatten().next();
        let (strong, emphasis, strike) = (self.strong > 0, self.emphasis > 0, self.strike > 0);
        if let Some(last) = self.runs.last_mut()
            && (last.strong, last.emphasis, last.strike, last.code) == (strong, emphasis, strike, code)
            && same_link(last.link.as_ref(), link)
        {
            last.text.push_str(&text);
            return;
        }
        let link = link.cloned();
        self.runs.push(Run { text, strong, emphasis, strike, code, link });
    }
}

/// The input is clean, but `&#27;` and its like become characters only here.
fn visible(text: &str) -> std::borrow::Cow<'_, str> {
    if text.chars().any(is_unsafe) { clean(text).into() } else { text.into() }
}

fn language(info: &str) -> String {
    info.trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_' | '#' | '.'))
        .take(32)
        .collect()
}
