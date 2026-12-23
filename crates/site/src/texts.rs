//! Our own texts: files of `content/` with a head between lines of `+++`, and names in double braces.

use std::collections::BTreeSet;

use blance_markdown::{Block, Document, Run};
use minijinja::{AutoEscape, Environment, UndefinedBehavior};
use serde::{Deserialize, Serialize};

/// Why a text cannot be shown. It is a mistake in our own files; a test renders every one of them.
#[derive(Debug, thiserror::Error)]
pub(crate) enum TextError {
    #[error("{0}: the head between the lines of +++ is missing")]
    NoHead(&'static str),
    #[error("{0}: {1}")]
    Head(&'static str, toml::de::Error),
    #[error("{0}: {1}")]
    Words(String, minijinja::Error),
    #[error("landing.toml: {0}")]
    Landing(String),
}

/// The head of a file.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Head {
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub order: u32,
    #[serde(default)]
    pub updated: Option<toml::value::Datetime>,
}

impl Head {
    /// `2026-12-23`, or nothing.
    pub fn updated(&self) -> String {
        self.updated.map(|day| day.to_string()).unwrap_or_default()
    }

    /// `23 Dec 2026`, or nothing.
    pub fn updated_words(&self) -> String {
        let Some(date) = self.updated.and_then(|day| day.date) else { return String::new() };
        let month = blance_common::month_name(i8::try_from(date.month).unwrap_or(1));
        format!("{} {} {}", date.day, month.get(..3).unwrap_or(month), date.year)
    }
}

/// Takes the head off a file.
pub(crate) fn open(name: &'static str, file: &'static str) -> Result<(Head, &'static str), TextError> {
    let (head, body) =
        file.strip_prefix("+++\n").and_then(|rest| rest.split_once("\n+++\n")).ok_or(TextError::NoHead(name))?;
    Ok((toml::from_str(head).map_err(|error| TextError::Head(name, error))?, body.trim_start()))
}

/// The engine for texts. It knows no HTML, and a name that nobody fills is an error.
pub(crate) fn engine() -> Environment<'static> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| AutoEscape::None);
    env
}

/// Fills the names of one text.
pub(crate) fn fill(env: &Environment<'_>, name: &str, text: &str, facts: impl Serialize) -> Result<String, TextError> {
    env.render_str(text, minijinja::Value::from(minijinja::value::Serde(facts)))
        .map_err(|error| TextError::Words(name.to_owned(), error))
}

/// Whether the owner still has to decide something in this text (`content/names.toml`).
pub(crate) fn is_draft(text: &str) -> bool {
    text.contains("[OWNER:")
}

/// Takes the links to pages that are not published out of a text and leaves their words. `withheld` are their
/// addresses: `/privacy`, `/docs/desktop`.
pub(crate) fn unlink(text: &str, withheld: &BTreeSet<&'static str>) -> String {
    let mut out = text.to_owned();
    for path in withheld {
        for end in [")", "#"] {
            let link = format!("]({path}{end}");
            while let Some(at) = out.find(&link) {
                let Some(from) = out[..at].rfind('[') else { break };
                let Some(until) = out[at..].find(')').map(|n| at + n) else { break };
                let words = out[from + 1..at].to_owned();
                out.replace_range(from..=until, &words);
            }
        }
    }
    out
}

/// Keeps the `Rp` of an amount on the line of its number.
pub(crate) fn amounts(text: &str) -> String {
    text.replace("Rp ", "Rp\u{a0}")
}

/// Reads a finished text. Outside code no amount breaks after its `Rp`.
pub(crate) fn read(text: &str) -> Document {
    let mut document = blance_markdown::parse(text);
    tidy(&mut document.blocks);
    document
}

fn tidy(blocks: &mut [Block]) {
    let runs = |runs: &mut Vec<Run>| {
        for run in runs.iter_mut().filter(|run| !run.code) {
            run.text = amounts(&run.text);
        }
    };
    for block in blocks {
        match block {
            Block::Heading(heading) => runs(&mut heading.text),
            Block::Paragraph(text) => runs(text),
            Block::List { items, .. } => items.iter_mut().for_each(|item| tidy(&mut item.blocks)),
            Block::Quote(inside) => tidy(inside),
            Block::Table(table) => {
                table.header.iter_mut().chain(table.rows.iter_mut().flatten()).for_each(runs);
            }
            Block::Code { .. } | Block::Rule => {}
        }
    }
}

/// The section that is being written, and how many tables it has already.
#[derive(Default)]
pub(crate) struct TableNames {
    section: String,
    count: usize,
}

/// Gives every table the name of the section it stands in: somebody who hears the page finds it among the others.
pub(crate) fn name_tables(html: &str, tables: &mut TableNames) -> String {
    const PLAIN: &str = "aria-label=\"Table\"";
    let mut out = String::with_capacity(html.len() + 100);
    for line in html.split_inclusive('\n') {
        if let Some(heading) = line.strip_prefix("<h").and_then(|l| l.split_once('>')).filter(|_| line.contains(" id="))
        {
            let words = heading.1.split("<a ").next().unwrap_or_default().split("</h").next().unwrap_or_default();
            *tables = TableNames { section: without_marks(words).replace('"', "&quot;"), count: 0 };
        }
        if line.contains(PLAIN) {
            tables.count += 1;
            let number = if tables.count > 1 { format!(" {}", tables.count) } else { String::new() };
            out.push_str(&line.replacen(PLAIN, &format!("aria-label=\"{}, table{number}\"", tables.section), 1));
        } else {
            out.push_str(line);
        }
    }
    out
}

/// The words of a heading without the elements in it.
fn without_marks(html: &str) -> String {
    html.split('<')
        .enumerate()
        .map(|(n, part)| if n == 0 { part } else { part.split_once('>').map_or("", |p| p.1) })
        .collect()
}

/// The words of some blocks without any marks, for the search.
pub(crate) fn plain(blocks: &[Block]) -> String {
    fn walk(blocks: &[Block], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Heading(heading) => out.push(blance_markdown::runs_text(&heading.text)),
                Block::Paragraph(text) => out.push(blance_markdown::runs_text(text)),
                Block::List { items, .. } => items.iter().for_each(|item| walk(&item.blocks, out)),
                Block::Quote(inside) => walk(inside, out),
                Block::Table(table) => {
                    let cells =
                        |row: &Vec<Vec<Run>>| row.iter().map(|c| blance_markdown::runs_text(c)).collect::<Vec<_>>();
                    out.extend(table.rows.iter().map(|row| cells(row).join(" ")));
                }
                // Names of fields stand in the samples and are searched for.
                Block::Code { text, .. } => out.push(text.clone()),
                Block::Rule => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(blocks, &mut out);
    out.join(" ").split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_has_a_head_and_a_body() {
        let (head, body) = open("a", "+++\ntitle = \"T\"\nupdated = 2026-12-23\n+++\n\nWords.\n").unwrap();
        assert_eq!((head.title.as_str(), head.updated().as_str(), body), ("T", "2026-12-23", "Words.\n"));
        assert!(matches!(open("a", "Words."), Err(TextError::NoHead("a"))));
        assert!(matches!(open("a", "+++\nx\n+++\n"), Err(TextError::Head(..))));
    }

    #[test]
    fn a_name_that_nobody_fills_is_an_error() {
        let env = engine();
        let facts = serde_json::json!({"a": "<b>"});
        assert_eq!(fill(&env, "t", "{{ a }}", &facts).unwrap(), "<b>");
        assert!(fill(&env, "t", "{{ b }}", &facts).is_err());
    }

    #[test]
    fn links_to_withheld_pages_become_words() {
        let withheld = BTreeSet::from(["/privacy", "/docs/desktop"]);
        let text = "The [privacy page](/privacy), the [app](/docs/desktop#a) and [errors](/docs/errors).";
        assert_eq!(unlink(text, &withheld), "The privacy page, the app and [errors](/docs/errors).");
        assert_eq!(unlink("(/privacy) ](/privacy)", &withheld), "(/privacy) ](/privacy)");
    }

    #[test]
    fn amounts_do_not_break_outside_code() {
        let document = read("Rp 5 and `Rp 5`\n\n- Rp 6\n\n| A |\n|---|\n| Rp 7 |\n");
        let html = blance_markdown::to_html(&document);
        assert!(html.contains("Rp\u{a0}5 and <code>Rp 5</code>"), "{html}");
        assert!(html.contains("Rp\u{a0}6") && html.contains("Rp\u{a0}7"));
        assert_eq!(plain(&document.blocks), "Rp\u{a0}5 and Rp 5 Rp\u{a0}6 Rp\u{a0}7");
    }
}
