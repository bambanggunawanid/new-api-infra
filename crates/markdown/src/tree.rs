//! The tree that every output is made from.

use std::sync::Arc;

/// A parsed text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    /// The top level, in order.
    pub blocks: Vec<Block>,
}

/// One block of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// A heading.
    Heading(Heading),
    /// A paragraph. A line break inside it is a `\n` in the text of a run.
    Paragraph(Vec<Run>),
    /// A list. `start` is the number of the first item of an ordered list. The items of a `tight` list stand close together.
    List { start: Option<u64>, tight: bool, items: Vec<Item> },
    /// A quotation.
    Quote(Vec<Block>),
    /// A code block. `language` is the first word after the fence, or empty. `text` has no last line break.
    Code { language: String, text: String },
    /// A table.
    Table(Table),
    /// A line across the page.
    Rule,
}

/// A heading with the name that links can point to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    /// 1 to 6.
    pub level: u8,
    /// Unique in the document and stable while the headings before it stay the same.
    pub anchor: String,
    /// The words.
    pub text: Vec<Run>,
}

/// One item of a list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    /// For a task: whether it is done.
    pub task: Option<bool>,
    /// The content.
    pub blocks: Vec<Block>,
}

/// The words of one table cell.
pub type Cell = Vec<Run>;

/// A table. A row can be shorter than the header: the cells missing at its end are empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    /// One entry per column.
    pub alignments: Vec<Alignment>,
    /// The first row.
    pub header: Vec<Cell>,
    /// All other rows.
    pub rows: Vec<Vec<Cell>>,
}

/// Where the text of a column stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Alignment {
    /// Nothing was asked for.
    #[default]
    None,
    /// Left.
    Left,
    /// Middle.
    Center,
    /// Right.
    Right,
}

/// A piece of text in one style.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    /// The words.
    pub text: String,
    /// Bold.
    pub strong: bool,
    /// Italic.
    pub emphasis: bool,
    /// Struck through.
    pub strike: bool,
    /// Code inside a sentence.
    pub code: bool,
    /// Where it leads: http, https, mailto, or a path beginning with `/` or `#`.
    pub link: Option<Arc<str>>,
}

impl Run {
    /// Whether both have the same style and the same link.
    pub fn same_style(&self, other: &Self) -> bool {
        self.strong == other.strong
            && self.emphasis == other.emphasis
            && self.strike == other.strike
            && self.code == other.code
            && same_link(self.link.as_ref(), other.link.as_ref())
    }
}

/// Whether two links are the same one. The address is compared by place first, because long ones are shared.
pub(crate) fn same_link(a: Option<&Arc<str>>, b: Option<&Arc<str>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        _ => false,
    }
}

/// The words of some runs without their style.
pub fn runs_text(runs: &[Run]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

impl Document {
    /// All headings in order, also those inside quotes and lists: for a table of contents.
    pub fn headings(&self) -> Vec<&Heading> {
        fn walk<'a>(blocks: &'a [Block], out: &mut Vec<&'a Heading>) {
            for block in blocks {
                match block {
                    Block::Heading(h) => out.push(h),
                    Block::Quote(inner) => walk(inner, out),
                    Block::List { items, .. } => items.iter().for_each(|i| walk(&i.blocks, out)),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.blocks, &mut out);
        out
    }
}
