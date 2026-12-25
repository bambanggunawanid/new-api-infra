//! What a page writes without escaping it (35-security.md 6): looked for in the templates of every crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends with the reason")]

use std::path::{Path, PathBuf};

/// Written from Markdown files that are part of the program.
const OUR_OWN_TEXTS: &[&str] = &[
    "site/templates/legal.html",
    "site/templates/landing/page.html",
    "site/templates/error.html",
    "site/templates/docs/page.html",
];

fn templates(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            templates(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Every place where the filter `safe` stands, with what it is applied to.
fn unescaped(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices('|') {
        let name = text[at + 1..].trim_start();
        let is_whole = |rest: &str| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_');
        if name.strip_prefix("safe").is_some_and(is_whole) {
            let begin = text[..at].rfind(['{', '\n']).map_or(0, |begin| begin + 1);
            found.push(text[begin..at].trim());
        }
    }
    found
}

/// `"</div>"`, also behind `… if many else`.
fn is_a_literal(value: &str) -> bool {
    let last = value.rsplit(" else ").next().unwrap_or_default().trim();
    let inner = last.strip_prefix('"').and_then(|rest| rest.strip_suffix('"'));
    inner.is_some_and(|inner| !inner.contains('"'))
}

#[test]
fn security_6_only_our_own_texts_reach_a_page_without_being_escaped() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut all = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let folder = entry.unwrap().path().join("templates");
        if folder.is_dir() {
            templates(&folder, &mut all);
        }
    }
    assert!(all.len() > 100, "{} templates", all.len());
    for path in all {
        let name = path.strip_prefix(crates).unwrap().to_str().unwrap().replace('\\', "/");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("autoescape"), "{name} switches escaping off");
        if !OUR_OWN_TEXTS.contains(&name.as_str()) {
            for value in unescaped(&text) {
                assert!(is_a_literal(value), "{name} does not escape {value}");
            }
        }
        // A value without quotes ends at the first space, and what follows is an attribute of its own.
        if Path::new(&name).extension().is_some_and(|kind| kind == "html") {
            for (at, _) in text.match_indices("={{") {
                let tag = &text[text[..at].rfind(['<', '>', '}']).unwrap_or(0)..at];
                assert!(!tag.starts_with('<') || tag.contains('"'), "{name}: an attribute without quotes in {tag}");
            }
        }
    }
}

#[test]
fn what_is_not_escaped_is_found() {
    assert_eq!(unescaped("a {{ name|safe }} b"), ["name"]);
    assert_eq!(unescaped("{{ x.html | safe }}{{ \"</a>\"|safe if a else \"</b>\"|safe }}").len(), 3);
    assert!(unescaped("{{ name|safely }} | unsafe").is_empty());
    assert!(is_a_literal("\"</a>\"") && is_a_literal("\"</div>\"|safe if many else \"</a>\""));
    assert!(!is_a_literal("name") && !is_a_literal("name ~ \"x\"") && !is_a_literal("\"<b>\" ~ name ~ \"</b>\""));
}
