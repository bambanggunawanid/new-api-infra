//! The finished text of a mail as HTML, in the layout of all mails. The text stays the one source: whoever writes a mail
//! writes no HTML, and the two parts can never say different things.

use std::sync::OnceLock;

use blance_money::{Micros, text};
use minijinja::syntax::SyntaxConfig;
use minijinja::value::Serde;
use minijinja::{AutoEscape, Environment, UndefinedBehavior, Value, context};
use serde::Serialize;

use crate::RenderError;

/// What the layout needs besides the text.
#[derive(Clone, Debug)]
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
    /// The number that a mail about money is about.
    pub amount: Option<Amount>,
}

/// One large number, the words behind it, and a bar of ten pieces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Amount {
    number: String,
    words: String,
    /// How many of the ten are gold.
    left: Option<u8>,
}

impl Amount {
    /// `bar`: what is left, of how much. A little that is left is never drawn as nothing.
    pub fn new(number: Micros, words: String, bar: Option<(Micros, Micros)>) -> Self {
        let left = bar.map(|(left, whole)| {
            let (left, whole) = (i128::from(left.get().max(0)), i128::from(whole.get().max(1)));
            u8::try_from((left * 10 + whole - 1) / whole).unwrap_or(10).min(10)
        });
        Self { number: text::rupiah(number), words, left }
    }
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
    /// `To go on now, raise the cap: https://…`: "raise the cap" becomes the link.
    Link {
        link: Link<'a>,
    },
    /// The first link of a mail, when it stands alone.
    Button {
        lead: &'a str,
        words: String,
        address: &'a str,
    },
    /// `1. Create a new key: https://…`
    Steps {
        steps: Vec<Step<'a>>,
    },
    /// An address that stands alone: a link that works once.
    Address {
        address: &'a str,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Link<'a> {
    before: &'a str,
    words: &'a str,
    address: &'a str,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Step<'a> {
    text: Vec<Piece<'a>>,
    link: Option<Link<'a>>,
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
    let paragraphs: Vec<&str> = body.split("\n\n").map(str::trim).filter(|p| !p.is_empty()).collect();
    let mut parts: Vec<Part<'_>> = paragraphs.iter().flat_map(|p| read(p, l.own)).collect();
    let choice = take_choice(&mut parts);
    press_first(&mut parts);
    let html = env.get_template("ui/layouts/letter.html")?.render(context! {
        language => l.language,
        subject => l.subject,
        head => l.subject,
        before => first_words(&paragraphs, l.language),
        choice => choice.map(|choice| Value::from(Serde(choice))),
        amount => l.amount.as_ref().map(|amount| Value::from(Serde(amount))),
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

/// What many mail programs show beside the subject: the code, so that nobody has to open the mail for it.
fn first_words(paragraphs: &[&str], language: &str) -> String {
    let Some(at) = paragraphs.iter().position(|p| is_code(p)) else {
        return paragraphs.first().copied().unwrap_or_default().to_owned();
    };
    let is = if language == "id" { "adalah kodemu" } else { "is your code" };
    format!("{} {is}. {}", paragraphs[at], paragraphs.get(at + 1).copied().unwrap_or_default())
}

fn is_code(paragraph: &str) -> bool {
    paragraph.len() == 6 && paragraph.bytes().all(|b| b.is_ascii_digit())
}

/// The way to turn this mail off belongs into the foot: among the actions it looks like the thing to do.
fn take_choice<'a>(parts: &mut Vec<Part<'a>>) -> Option<Link<'a>> {
    let is_choice = |part: &Part<'_>| matches!(part, Part::Link { link } if link.address.ends_with("/account/notices"));
    let at = parts.iter().position(is_choice)?;
    match parts.remove(at) {
        Part::Link { link } => Some(link),
        _ => None,
    }
}

/// The first link is what the mail is for, so it becomes a button, unless it stands inside a longer text or is a sentence.
fn press_first(parts: &mut [Part<'_>]) {
    let Some(part) = parts.iter_mut().find(|p| matches!(p, Part::Link { .. })) else { return };
    if let Part::Link { link } = part
        && !link.before.contains(". ")
        && link.before.chars().count() <= 90
        && link.words.chars().count() <= 40
    {
        let mut letters = link.words.chars();
        let words = letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default();
        *part = Part::Button { lead: link.before.trim_end(), words, address: link.address };
    }
}

/// One paragraph. Lines of the same sort that follow each other belong together.
fn read<'a>(paragraph: &'a str, own: &[&str]) -> Vec<Part<'a>> {
    if is_code(paragraph) {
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
        let next = if let Some(item) = line.strip_prefix("- ") {
            Part::List { items: vec![pieces(item, own)] }
        } else if let Some(item) = step(line) {
            let link = link(item, own);
            let text = if link.is_none() { pieces(item, own) } else { Vec::new() };
            Part::Steps { steps: vec![Step { text, link }] }
        } else if let Some(link) = link(line, own) {
            Part::Link { link }
        } else if let Some(fact) = fact(line).filter(|_| has_facts) {
            Part::Facts { facts: vec![fact] }
        } else {
            Part::Text { lines: vec![pieces(line, own)] }
        };
        match (out.last_mut(), next) {
            (Some(Part::List { items }), Part::List { items: more }) => items.extend(more),
            (Some(Part::Steps { steps }), Part::Steps { steps: more }) => steps.extend(more),
            (Some(Part::Facts { facts }), Part::Facts { facts: more }) => facts.extend(more),
            (Some(Part::Text { lines }), Part::Text { lines: more }) => lines.extend(more),
            (_, next) => out.push(next),
        }
    }
    out
}

/// `2. Delete the old key`, without its number: the list counts by itself.
fn step(line: &str) -> Option<&str> {
    let (number, rest) = line.split_once(". ")?;
    (number.len() == 1 && number.bytes().all(|b| b.is_ascii_digit())).then_some(rest)
}

/// A line that ends with `: ` and an address of ours. The words of the link begin after the last full stop or comma.
fn link<'a>(line: &'a str, own: &[&str]) -> Option<Link<'a>> {
    let (said, address) = line.trim_end_matches('.').rsplit_once(": ")?;
    if !is_own(address, own) || said.is_empty() {
        return None;
    }
    let at = [". ", ", "].iter().filter_map(|sign| said.rfind(sign)).max().map_or(0, |at| at + 2);
    Some(Link { before: &said[..at], words: &said[at..], address })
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
            amount: None,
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
            "<a class=\"button\" href=\"https:&#x2f;&#x2f;example.com&#x2f;app&#x2f;keys&#x2f;a\">Raise the cap</a>",
            "<li>two</li>",
            "<p>If not, <a href=\"https:&#x2f;&#x2f;example.com&#x2f;forgot\">go here</a></p>",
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
    fn the_first_link_is_the_button_and_the_way_to_turn_a_mail_off_stands_in_the_foot() {
        let page = html(
            "Stopped.\n\nTo go on now, raise the cap: https://example.com/app/keys/a\n\
             This stops it. Then choose a password: https://example.com/forgot\n\
             You can turn this off: https://example.com/app/account/notices",
        );
        let link = |class: &str, path: &str| format!("<a{class} href=\"https:&#x2f;&#x2f;example.com&#x2f;{path}\">");
        for part in [
            "<p>To go on now,</p>".to_owned(),
            format!("{}Raise the cap</a>", link(" class=\"button\"", "app&#x2f;keys&#x2f;a")),
            format!("This stops it. {}Then choose a password</a>", link("", "forgot")),
        ] {
            assert!(page.contains(&part), "{part} in {page}");
        }
        assert_eq!(page.matches("class=\"button\"").count(), 1);
        let foot = page.split("class=\"foot\"").nth(1).unwrap();
        assert!(foot.contains("You can turn this off</a>"), "{foot}");
    }

    #[test]
    fn a_whole_sentence_is_a_link_and_no_button() {
        let page = html("Erased.\n\nThe privacy policy lists everything that stays: https://example.com/privacy");
        assert!(page.contains("everything that stays</a>") && !page.contains("class=\"button\""), "{page}");
    }

    #[test]
    fn steps_are_numbered_by_the_list_and_keep_their_links() {
        let page = html("1. Make a new key: https://example.com/app/keys/new\n2. Delete the old one.");
        assert!(page.contains("<ol><li><a href=") && page.contains("<li>Delete the old one.</li></ol>"), "{page}");
        assert!(!page.contains("class=\"button\""));
    }

    #[test]
    fn a_code_stands_beside_the_subject() {
        let before =
            |page: &str| page.split("class=\"before\">").nth(1).unwrap().split("</div>").next().unwrap().to_owned();
        let code = html("Enter this code:\n\n482913\n\nIt works once, for 15 minutes.");
        assert_eq!(before(&code), "482913 is your code. It works once, for 15 minutes.");
        assert_eq!(before(&html("First.\n\nSecond.")), "First.");
    }

    #[test]
    fn a_little_that_is_left_is_drawn_and_nothing_is_not() {
        let left = |left, whole| {
            Amount::new(Micros::ZERO, String::new(), Some((Micros::rupiah(left), Micros::rupiah(whole)))).left
        };
        assert_eq!((left(0, 100), left(1, 100), left(50, 100), left(100, 100)), (Some(0), Some(1), Some(5), Some(10)));
        assert_eq!((left(500, 100), left(5, 0), left(-5, 100)), (Some(10), Some(10), Some(0)));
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
