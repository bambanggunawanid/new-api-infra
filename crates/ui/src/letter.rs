//! The finished text of a mail as HTML, in the layout of all mails. The text stays the one source: whoever writes a mail
//! writes no HTML, and the two parts can never say different things.

use std::sync::OnceLock;

use minijinja::syntax::SyntaxConfig;
use minijinja::value::Serde;
use minijinja::{AutoEscape, Environment, UndefinedBehavior, Value, context};
use serde::Serialize;

use crate::RenderError;

/// What the layout needs besides the text.
#[derive(Clone, Copy, Debug)]
pub struct Letter<'a> {
    /// `en` or `id`
    pub language: &'a str,
    pub subject: &'a str,
    /// Paragraphs with an empty line between them. The last one may be brand and address: it becomes the foot.
    pub text: &'a str,
    pub brand: &'a str,
    /// The address of the website.
    pub home: &'a str,
    /// Addresses that become links: our own. Any other stays text, because names and reasons come from people.
    pub own: &'a [&'a str],
    /// Who runs the service; empty when that is not set yet.
    pub company: &'a str,
}

/// A paragraph, or a part of one.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "is", rename_all = "lowercase")]
enum Part<'a> {
    Text {
        lines: Vec<Vec<Piece<'a>>>,
    },
    /// The six digits.
    Code {
        code: &'a str,
    },
    /// `When: 23 Dec 2026`
    Facts {
        facts: Vec<(&'a str, &'a str)>,
    },
    List {
        items: Vec<Vec<Piece<'a>>>,
    },
    /// `Raise the cap: https://…`: the words become the link.
    Links {
        links: Vec<(&'a str, &'a str)>,
    },
    /// An address that stands alone: a link that works once.
    Address {
        address: &'a str,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Piece<'a> {
    text: &'a str,
    link: bool,
}

/// The HTML of a mail: no picture, no script, nothing from outside, and readable without its styles.
pub fn letter(l: &Letter<'_>) -> Result<String, RenderError> {
    static ENGINE: OnceLock<Result<Environment<'static>, String>> = OnceLock::new();
    let env = ENGINE.get_or_init(|| engine().map_err(|error| error.to_string()));
    let env = env.as_ref().map_err(|error| crate::error::wrong(error.clone()))?;
    let foot = format!("{}\n{}", l.brand, l.home);
    let body = l.text.trim_end();
    let body = body.strip_suffix(foot.as_str()).unwrap_or(body);
    let parts: Vec<Part<'_>> =
        body.split("\n\n").map(str::trim).filter(|p| !p.is_empty()).flat_map(|p| read(p, l.own)).collect();
    // What many mail programs show beside the subject.
    let before = body.split("\n\n").map(str::trim).find(|p| !p.is_empty()).unwrap_or_default();
    let html = env.get_template("ui/layouts/letter.html")?.render(context! {
        language => l.language,
        subject => l.subject,
        head => l.subject,
        before => before,
        site => context! { name => l.brand, url => l.home },
        company => l.company,
        parts => Value::from(Serde(&parts)),
    })?;
    // PAR-353: an amount never breaks across two lines.
    Ok(html.replace("Rp ", "Rp\u{a0}"))
}

fn engine() -> Result<Environment<'static>, minijinja::Error> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| AutoEscape::Html);
    env.set_syntax(SyntaxConfig::builder().trim_blocks(true).lstrip_blocks(true).build()?);
    for (name, text) in crate::TEMPLATES.files {
        if ["ui/layouts/letter.html", "ui/layouts/mail.html"].contains(name) {
            env.add_template(name, text)?;
        }
    }
    Ok(env)
}

/// One paragraph. Lines of the same sort that follow each other belong together.
fn read<'a>(paragraph: &'a str, own: &[&str]) -> Vec<Part<'a>> {
    if paragraph.len() == 6 && paragraph.bytes().all(|b| b.is_ascii_digit()) {
        return vec![Part::Code { code: paragraph }];
    }
    if is_own(paragraph, own) && !paragraph.contains(char::is_whitespace) {
        return vec![Part::Address { address: paragraph }];
    }
    let is_fact = |line: &&str| fact(line).is_some_and(|(_, value)| !is_own(value, own));
    // One such line alone is a sentence with a colon.
    let has_facts = paragraph.lines().filter(is_fact).count() >= 2;
    let mut out: Vec<Part<'a>> = Vec::new();
    for line in paragraph.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let next = match (line.strip_prefix("- "), fact(line)) {
            (Some(item), _) => Part::List { items: vec![pieces(item, own)] },
            (None, Some((words, address))) if is_own(address, own) => Part::Links { links: vec![(words, address)] },
            (None, Some(fact)) if has_facts => Part::Facts { facts: vec![fact] },
            _ => Part::Text { lines: vec![pieces(line, own)] },
        };
        match (out.last_mut(), next) {
            (Some(Part::List { items }), Part::List { items: more }) => items.extend(more),
            (Some(Part::Links { links }), Part::Links { links: more }) => links.extend(more),
            (Some(Part::Facts { facts }), Part::Facts { facts: more }) => facts.extend(more),
            (Some(Part::Text { lines }), Part::Text { lines: more }) => lines.extend(more),
            (_, next) => out.push(next),
        }
    }
    out
}

/// `Name: value`, when the name is short and no sentence.
fn fact(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.split_once(": ")?;
    let is_name = name.chars().count() <= 40 && !name.contains(['.', ',', '"', '(']);
    (is_name && !value.is_empty()).then_some((name, value))
}

fn is_own(text: &str, own: &[&str]) -> bool {
    // The next letter ends the name of the host, so `https://example.com.evil.test` is not ours.
    own.iter().any(|home| {
        text.strip_prefix(home).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?']))
            && !text.contains(char::is_whitespace)
    })
}

fn pieces<'a>(line: &'a str, own: &[&str]) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find("http") {
        let end = rest[at..].find(char::is_whitespace).map_or(rest.len(), |length| at + length);
        let word = rest[at..end].trim_end_matches(['.', ',', ')', ';']);
        let stop = at + word.len().max(4);
        if is_own(word, own) {
            out.push(Piece { text: &rest[..at], link: false });
            out.push(Piece { text: word, link: true });
        } else {
            out.push(Piece { text: &rest[..stop], link: false });
        }
        rest = &rest[stop..];
    }
    out.push(Piece { text: rest, link: false });
    out.retain(|piece| !piece.text.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "https://example.com";

    fn html(text: &str) -> String {
        let all = Letter {
            language: "en",
            subject: "A <subject>",
            text,
            brand: "Shop",
            home: HOME,
            own: &[HOME],
            company: "PT Contoh, Jakarta",
        };
        letter(&all).unwrap()
    }

    #[test]
    fn a_text_gets_a_large_code_facts_a_list_and_links_with_words() {
        let page = html(
            "First.\n\n123456\n\nWhen: today\nWhere: Indonesia\nRaise the cap: https://example.com/app/keys/a\n\n\
             - one\n- two\n\nIf not, go here: https://example.com/forgot.\n\nhttps://example.com/reset?t=a&b\n\n\
             Shop\nhttps://example.com",
        );
        for part in [
            "<title>A &lt;subject&gt;</title>",
            "<p class=\"code\">123456</p>",
            "<th scope=\"row\">Where</th><td>Indonesia</td>",
            "<a href=\"https:&#x2f;&#x2f;example.com&#x2f;app&#x2f;keys&#x2f;a\">Raise the cap</a>",
            "<li>two</li>",
            ">https:&#x2f;&#x2f;example.com&#x2f;forgot</a>.</p>",
            "PT Contoh, Jakarta",
        ] {
            assert!(page.contains(part), "{part} in {page}");
        }
        assert_eq!(page.matches("Shop").count(), 2, "brand above and in the foot, not a third time as text");
        assert!(!page.contains("<img") && !page.contains("<script") && !page.contains("src="));
    }

    #[test]
    fn only_our_own_addresses_become_links() {
        for strange in ["https://evil.test/a", "https://example.com.evil.test/", "https://example.community"] {
            for text in [strange.to_owned(), format!("The key \"{strange}\" is new."), format!("Open: {strange}")] {
                assert_eq!(html(&text).matches("<a ").count(), 1, "only the foot: {text}");
            }
        }
        assert!(html("<form action=/logout>").contains("&lt;form action"));
    }

    #[test]
    fn a_sentence_with_a_colon_stays_a_sentence() {
        assert_eq!(read("Reason: it was late", &[]).len(), 1);
        assert!(matches!(read("Reason: it was late", &[])[0], Part::Text { .. }));
        assert!(matches!(read("a: b\nc: d", &[])[0], Part::Facts { .. }));
        assert!(html("").contains("<h1>"));
        assert!(html("Rp 5 left").contains("Rp\u{a0}5 left"), "PAR-353");
    }
}
