//! All pages, ready to be shown. A book is made once for equal facts and then shared.

use std::collections::BTreeSet;

use blance_markdown::{Block, Document, runs_text, to_html};
use minijinja::Environment;
use serde::Serialize;

use super::code::{Sample, fences, samples};
use super::files::{FILES, path};
use super::search::Index;
use super::tables::{self, Change, changes_md, errors_md, estimator_md, models_md, prices_md};
use crate::facts::Facts;
use crate::texts::{self, TableNames, TextError, is_draft, name_tables};

/// The parts that this server fills in, `{{ prices_table() }}` in a text.
const TABLES: [&str; 5] = ["models_list", "prices_table", "errors_table", "estimator", "change_log"];

/// The documentation.
pub(crate) struct Book {
    pub(super) pages: Vec<DocPage>,
    pub(super) index: Index,
    pub(super) changes: Vec<Change>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct DocPage {
    pub name: &'static str,
    pub path: String,
    pub title: String,
    pub summary: String,
    pub group: String,
    /// `2026-12-23`
    pub updated: String,
    /// `23 Dec 2026`
    pub updated_words: String,
    #[serde(skip)]
    order: u32,
    pub parts: Vec<Part>,
    pub contents: Vec<Entry>,
    /// The page as Markdown, without its head.
    #[serde(skip)]
    pub markdown: String,
}

/// A line of "On this page".
#[derive(Clone, Debug, Serialize)]
pub(super) struct Entry {
    pub anchor: String,
    pub text: String,
    pub level: u8,
}

/// A stretch of a page.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub(super) enum Part {
    /// Made by our Markdown crate from our own file.
    Text {
        html: String,
    },
    Code {
        sample: Sample,
    },
    /// One of [`TABLES`].
    Table {
        name: &'static str,
    },
}

impl Book {
    /// All pages but those that `facts.withheld` names.
    pub fn new(facts: &Facts, changes: Vec<Change>) -> Result<Self, TextError> {
        let mut pages = Vec::with_capacity(FILES.len());
        let mut index = Index::default();
        for (name, file) in FILES {
            let path = path(name);
            if facts.withheld.contains(path.as_str()) {
                continue;
            }
            let (head, body) = texts::open(name, file)?;
            let marked = texts::unlink(&texts::fill(&with_marks(), name, body, facts)?, &facts.withheld);
            let markdown = texts::fill(&with_tables(facts, &changes), name, body, facts)?;
            let summary = texts::fill(&texts::engine(), name, &head.summary, facts)?;
            let document = texts::read(&marked);
            let page = DocPage {
                name,
                path,
                updated: head.updated(),
                updated_words: head.updated_words(),
                contents: contents(&document),
                parts: parts(&document, &marked),
                title: head.title,
                summary,
                group: head.group,
                order: head.order,
                markdown: texts::unlink(&markdown, &facts.withheld),
            };
            index.add(&page, &without_tables(document), &facts.listed);
            pages.push(page);
        }
        pages.sort_by_key(|page| page.order);
        Ok(Self { pages, index, changes })
    }

    pub(super) fn page(&self, name: &str) -> Option<&DocPage> {
        self.pages.iter().find(|page| page.name == name)
    }

    /// The pages before and after this one.
    pub(super) fn beside(&self, name: &str) -> (Option<&DocPage>, Option<&DocPage>) {
        let Some(at) = self.pages.iter().position(|page| page.name == name) else { return (None, None) };
        (at.checked_sub(1).and_then(|n| self.pages.get(n)), self.pages.get(at + 1))
    }

    /// The contents: groups with their pages, in the order of the pages.
    pub(super) fn groups(&self) -> Vec<Group<'_>> {
        let mut groups: Vec<Group<'_>> = Vec::new();
        for page in &self.pages {
            match groups.iter_mut().find(|group| group.name == page.group) {
                Some(group) => group.pages.push(page),
                None => groups.push(Group { name: &page.group, pages: vec![page] }),
            }
        }
        groups
    }

    /// Path, title, summary and day of every page, for the files for machines.
    pub fn list(&self) -> impl Iterator<Item = Listing<'_>> {
        self.pages.iter().map(|p| Listing {
            name: p.name,
            path: &p.path,
            title: &p.title,
            summary: &p.summary,
            updated: &p.updated,
        })
    }
}

/// The same text without the marks of the tables, for the search.
fn without_tables(mut document: Document) -> Document {
    document.blocks.retain(|block| table_name(block).is_none());
    document
}

/// The pages in which the owner still has to decide something.
fn undecided(facts: &Facts) -> impl Iterator<Item = (&'static str, &'static str)> {
    let is_open = move |name, file| {
        let (_, body) = texts::open(name, file)?;
        Ok::<_, TextError>(is_draft(&texts::fill(&with_marks(), name, body, facts)?))
    };
    super::files::with_marks().filter(move |(name, file)| is_open(name, file).unwrap_or(true))
}

/// The addresses of these pages.
pub(crate) fn withheld(facts: &Facts) -> BTreeSet<&'static str> {
    undecided(facts).map(|(name, _)| super::files::address(name)).collect()
}

/// The titles of these pages.
pub(crate) fn drafts(facts: &Facts) -> Vec<String> {
    undecided(facts).filter_map(|(name, file)| Some(texts::open(name, file).ok()?.0.title)).collect()
}

#[derive(Debug, Serialize)]
pub(super) struct Group<'a> {
    name: &'a str,
    pages: Vec<&'a DocPage>,
}

/// A page in a list.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Listing<'a> {
    pub name: &'a str,
    pub path: &'a str,
    pub title: &'a str,
    pub summary: &'a str,
    pub updated: &'a str,
}

/// The engine in which a table is a paragraph of its own that the page replaces later.
fn with_marks() -> Environment<'static> {
    let mut env = texts::engine();
    for name in TABLES {
        env.add_function(name, move || format!("\n\n@@{name}@@\n\n"));
    }
    env
}

/// The engine in which a table is a table.
fn with_tables(facts: &Facts, changes: &[Change]) -> Environment<'static> {
    let mut env = texts::engine();
    let tables = [models_md(facts), prices_md(facts), errors_md(), estimator_md(facts), changes_md(changes)];
    for (name, table) in TABLES.into_iter().zip(tables) {
        env.add_function(name, move || table.trim_end().to_owned());
    }
    env
}

fn contents(document: &Document) -> Vec<Entry> {
    let headings = document.headings().into_iter().filter(|h| (2..=3).contains(&h.level));
    headings.map(|h| Entry { anchor: h.anchor.clone(), text: runs_text(&h.text), level: h.level }).collect()
}

fn table_name(block: &Block) -> Option<&'static str> {
    let Block::Paragraph(runs) = block else { return None };
    let name = runs_text(runs);
    let name = name.strip_prefix("@@")?.strip_suffix("@@")?;
    TABLES.into_iter().find(|table| *table == name)
}

fn parts(document: &Document, text: &str) -> Vec<Part> {
    let mut words = fences(text).into_iter();
    let mut out = Vec::new();
    let mut prose: Vec<Block> = Vec::new();
    let mut code: Vec<(String, String, String)> = Vec::new();
    let (mut count, mut tables) = (0, TableNames::default());
    let mut close = |prose: &mut Vec<Block>, code: &mut Vec<(String, String, String)>, out: &mut Vec<Part>| {
        if !prose.is_empty() {
            out.push(Part::Text {
                html: name_tables(&to_html(&Document { blocks: std::mem::take(prose) }), &mut tables),
            });
        }
        if !code.is_empty() {
            out.extend(samples(std::mem::take(code), &mut count).into_iter().map(|sample| Part::Code { sample }));
        }
    };
    for block in &document.blocks {
        if let Block::Code { language, text } = block {
            if !prose.is_empty() {
                close(&mut prose, &mut code, &mut out);
            }
            code.push((words.next().unwrap_or_default().to_owned(), language.clone(), text.clone()));
            continue;
        }
        if !code.is_empty() {
            close(&mut prose, &mut code, &mut out);
        }
        // Code inside a list stays there; its fence still has to be passed.
        for _ in 0..code_inside(block) {
            words.next();
        }
        if let Some(name) = table_name(block) {
            close(&mut prose, &mut code, &mut out);
            out.push(Part::Table { name });
        } else {
            prose.push(block.clone());
        }
    }
    close(&mut prose, &mut code, &mut out);
    out
}

fn code_inside(block: &Block) -> usize {
    let count = |blocks: &[Block]| {
        blocks.iter().map(|b| if matches!(b, Block::Code { .. }) { 1 } else { code_inside(b) }).sum::<usize>()
    };
    match block {
        Block::List { items, .. } => items.iter().map(|item| count(&item.blocks)).sum(),
        Block::Quote(inside) => count(inside),
        _ => 0,
    }
}

/// The changes for the page and for its Markdown.
pub(crate) fn changes(
    catalogue: &blance_store::catalogue::Catalogue,
    facts: &Facts,
    now: blance_common::Ms,
) -> Vec<Change> {
    tables::changes(catalogue, &facts.listed, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::{Doors, From, Released};

    #[test]
    fn a_page_waits_only_while_the_owner_has_to_decide_something_that_it_says() {
        let settings = blance_store::settings::Settings::default();
        let mut facts = Facts::new(From {
            settings: &settings,
            site: "https://example.com".to_owned(),
            api: "https://api.example.com".to_owned(),
            listed: Vec::new(),
            open: Doors { sign_up: true, pay: true },
            released: Released { cli: true, desktop: true, telegram: true },
            bot_chat: false,
            now: blance_common::Ms::new(1_798_009_200_000),
        });
        assert_eq!(withheld(&facts), BTreeSet::new());
        // The part for customers of an earlier system still has a question for the owner.
        facts.moved_on = "3 Jan 2027".to_owned();
        assert_eq!(withheld(&facts), BTreeSet::from(["/docs/changelog"]));
        assert_eq!(drafts(&facts), ["Changelog"]);
    }
}
