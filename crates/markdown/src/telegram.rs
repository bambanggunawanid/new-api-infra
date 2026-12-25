//! Messages for Telegram: plain text and a list of places with a style. Nothing in it is markup, so nothing in the text can
//! forge a button or a picture.

use std::cmp::Reverse;
use std::sync::Arc;

use crate::lines::marker;
use crate::split::split;
use crate::table;
use crate::tree::{Block, Document, Item, Run, same_link};

/// The longest message, in UTF-16 units.
pub const MAX_MESSAGE: usize = 4096;
/// Telegram ignores further entities in one message.
pub const MAX_ENTITIES: usize = 100;
/// A telephone shows about this many columns of fixed-width text without breaking them.
const TABLE_WIDTH: usize = 36;

/// One message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    /// Field `text`.
    pub text: String,
    /// Field `entities`, in order.
    pub entities: Vec<Entity>,
}

/// A place in a message with a style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    /// The style.
    pub kind: EntityKind,
    /// Where it begins, in UTF-16 units.
    pub offset: usize,
    /// How long it is, in UTF-16 units.
    pub length: usize,
}

/// The styles used, a part of what Telegram knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityKind {
    /// Bold.
    Bold,
    /// Italic.
    Italic,
    /// Struck through.
    Strikethrough,
    /// Quotation.
    Blockquote,
    /// Code inside a sentence.
    Code,
    /// A code block with its language, which may be empty.
    Pre(String),
    /// Words that lead to an address.
    TextLink(Arc<str>),
}

impl EntityKind {
    /// The value of the field `type`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Bold => "bold",
            Self::Italic => "italic",
            Self::Strikethrough => "strikethrough",
            Self::Blockquote => "blockquote",
            Self::Code => "code",
            Self::Pre(_) => "pre",
            Self::TextLink(_) => "text_link",
        }
    }
}

/// Writes the document as messages of at most [`MAX_MESSAGE`] units and [`MAX_ENTITIES`] entities. A code block or another
/// entity is cut only when it is longer than a whole message; both parts keep their style then.
pub fn to_telegram(document: &Document) -> Vec<Message> {
    let mut flat = Flat::default();
    flat.blocks(&document.blocks, false, "", false);
    // Outer entities before inner ones.
    flat.entities.sort_by_key(|e| (e.offset, Reverse(e.length)));
    split(&flat.text, &flat.entities)
}

/// The whole document as one text without a limit.
#[derive(Default)]
struct Flat {
    text: String,
    length: usize,
    entities: Vec<Entity>,
}

impl Flat {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.length += if text.is_ascii() { text.len() } else { text.encode_utf16().count() };
    }

    /// Adds text with styles. They cover it without the spaces at its ends, as Telegram wants it.
    fn styled(&mut self, text: &str, kinds: &[EntityKind]) {
        let trimmed = text.trim_start();
        self.push(&text[..text.len() - trimmed.len()]);
        let word = trimmed.trim_end();
        let from = self.length;
        self.push(word);
        for kind in kinds {
            self.mark(from, kind.clone());
        }
        self.push(&trimmed[word.len()..]);
    }

    fn mark(&mut self, from: usize, kind: EntityKind) {
        let length = self.length - from;
        if length == 0 {
            return;
        }
        // Continues the same style of the run before, for example around a piece of code.
        if let Some(last) =
            self.entities.iter_mut().rev().take(5).find(|e| e.offset + e.length == from && e.kind == kind)
            && !matches!(kind, EntityKind::Pre(_) | EntityKind::Blockquote)
        {
            last.length += length;
            return;
        }
        self.entities.push(Entity { kind, offset: from, length });
    }

    fn blocks(&mut self, blocks: &[Block], tight: bool, indent: &str, quoted: bool) {
        for (i, block) in blocks.iter().enumerate() {
            if i > 0 {
                self.push(if tight { "\n" } else { "\n\n" });
                if !matches!(block, Block::Code { .. } | Block::List { .. } | Block::Table(_)) {
                    self.push(indent);
                }
            }
            match block {
                Block::Heading(h) => self.runs(&h.text, true, indent),
                Block::Paragraph(runs) => self.runs(runs, false, indent),
                // The first item stands on the line of the item around it when nothing comes before.
                Block::List { start, tight, items } => self.list(*start, *tight, items, indent, i > 0, quoted),
                // Telegram has no quotation inside another.
                Block::Quote(inner) if quoted => self.blocks(inner, false, indent, true),
                Block::Quote(inner) => {
                    let from = self.length;
                    self.blocks(inner, false, indent, true);
                    self.mark(from, EntityKind::Blockquote);
                }
                Block::Code { language, text } => self.code(language.clone(), text),
                Block::Table(t) => match table::fit(t, TABLE_WIDTH) {
                    Some(lines) => {
                        let lines: Vec<String> =
                            lines.iter().map(|l| l.iter().map(|s| s.text.as_str()).collect()).collect();
                        self.code(String::new(), &lines.join("\n"));
                    }
                    None => self.list(None, true, &table::entries(t), indent, i > 0, quoted),
                },
                Block::Rule => self.push("──────────"),
            }
        }
    }

    fn code(&mut self, language: String, text: &str) {
        let from = self.length;
        self.push(text);
        if !text.trim().is_empty() {
            self.mark(from, EntityKind::Pre(language));
        }
    }

    fn list(&mut self, start: Option<u64>, tight: bool, items: &[Item], indent: &str, new_line: bool, quoted: bool) {
        let inner = format!("{indent}   ");
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.push(if tight { "\n" } else { "\n\n" });
            }
            if i > 0 || new_line {
                self.push(indent);
            }
            self.push(&marker(start, i, item.task));
            self.push(" ");
            self.blocks(&item.blocks, tight, &inner, quoted);
        }
    }

    fn runs(&mut self, runs: &[Run], heading: bool, indent: &str) {
        for group in runs.chunk_by(|a, b| same_link(a.link.as_ref(), b.link.as_ref())) {
            for run in group {
                let link = run.link.as_ref().filter(|l| !l.starts_with(['/', '#']));
                let mut kinds = Vec::new();
                if let Some(link) = link {
                    kinds.push(EntityKind::TextLink(link.clone()));
                }
                // Code can neither hold nor join another style.
                if run.code && link.is_none() {
                    kinds.push(EntityKind::Code);
                } else if !run.code {
                    let flags = [
                        (run.strong || heading, EntityKind::Bold),
                        (run.emphasis, EntityKind::Italic),
                        (run.strike, EntityKind::Strikethrough),
                    ];
                    kinds.extend(flags.into_iter().filter(|(on, _)| *on).map(|(_, kind)| kind));
                }
                for (i, line) in run.text.split('\n').enumerate() {
                    if i > 0 {
                        self.push("\n");
                        self.push(indent);
                    }
                    self.styled(line, &kinds);
                }
            }
        }
    }
}
