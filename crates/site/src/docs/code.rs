//! Code samples. Samples that stand directly behind each other and say the same in several languages become tabs; the
//! language somebody chose is remembered for every block of every page (PAR-185).

use blance_markdown::{Block, Document, escape, highlight, to_html};
use serde::Serialize;

/// The languages a visitor can choose, in the order of the tabs: id, name on the tab, language, kit.
const CHOICES: &[(&str, &str, &str, &str)] = &[
    ("curl", "curl", "curl", ""),
    ("python-openai", "Python", "python", "openai"),
    ("javascript-openai", "Node.js", "javascript", "openai"),
    ("python-anthropic", "Python", "python", "anthropic"),
    ("javascript-anthropic", "Node.js", "javascript", "anthropic"),
    ("python", "Python", "python", ""),
    ("javascript", "Node.js", "javascript", ""),
    ("openai", "OpenAI SDK", "", "openai"),
    ("anthropic", "Anthropic SDK", "", "anthropic"),
    ("unix", "macOS and Linux", "unix", ""),
    ("windows", "Windows PowerShell", "windows", ""),
];

/// A choice that somebody may send us; anything else is no choice.
pub(super) fn choice(text: &str) -> Option<&'static str> {
    CHOICES.iter().map(|c| c.0).find(|id| *id == text)
}

/// One block on the page, with one tab or several.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Sample {
    /// `code-3`
    pub id: String,
    /// What the block is when it has no tabs: `config.toml`, `Example answer`.
    pub title: String,
    pub tabs: Vec<Tab>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Tab {
    pub id: &'static str,
    pub name: String,
    pub html: String,
    /// What the button copies when that is not the whole text: new code without the old lines.
    pub copy: Option<String>,
}

impl Sample {
    /// The tab for a choice: the same, or else the same language, or else the same kit, or else the first one.
    pub fn chosen(&self, choice: Option<&str>) -> usize {
        let find = |id: &str| CHOICES.iter().find(|c| c.0 == id);
        let Some(wanted) = choice.and_then(find) else { return 0 };
        let fit = |tab: &Tab| match find(tab.id) {
            Some(c) if c.0 == wanted.0 => 3,
            Some(c) if !c.2.is_empty() && c.2 == wanted.2 => 2,
            Some(c) if !c.3.is_empty() && c.3 == wanted.3 => 1,
            _ => 0,
        };
        let best = self.tabs.iter().map(fit).max().unwrap_or(0);
        self.tabs.iter().position(|tab| fit(tab) == best).unwrap_or(0)
    }
}

/// The words behind the fences of a text, in order: `python openai`.
pub(super) fn fences(text: &str) -> Vec<&str> {
    let mut inside = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(words) = line.trim_start().strip_prefix("```") {
            if !inside {
                out.push(words.trim());
            }
            inside = !inside;
        }
    }
    out
}

/// Turns code blocks that follow each other into samples.
pub(super) fn samples(blocks: Vec<(String, String, String)>, count: &mut usize) -> Vec<Sample> {
    let mut out: Vec<Sample> = Vec::new();
    let mut open = false;
    for (words, language, text) in blocks {
        let (choice, title) = read_words(&words);
        let tab = tab(choice, &language, &text);
        if let (Some(_), true, Some(last)) = (choice, open, out.last_mut()) {
            last.tabs.push(tab);
            continue;
        }
        open = choice.is_some();
        *count += 1;
        out.push(Sample { id: format!("code-{count}"), title, tabs: vec![tab] });
    }
    for sample in &mut out {
        name_tabs(sample);
    }
    out
}

/// The choice that a fence stands for, or its title.
fn read_words(words: &str) -> (Option<&'static str>, String) {
    let mut words: Vec<&str> = words.split_whitespace().collect();
    // "bash python openai" and "diff python openai" are for people who write Python.
    if words.len() > 1 && matches!(words[1], "python" | "javascript") {
        words.remove(0);
    }
    let language = words.first().copied().unwrap_or_default();
    let rest = words.get(1..).unwrap_or_default().join(" ");
    let id = match (language, rest.as_str()) {
        ("python", "openai") => "python-openai",
        ("python", "anthropic") => "python-anthropic",
        ("python", "requests") => "python",
        ("javascript", "openai") => "javascript-openai",
        ("javascript", "anthropic") => "javascript-anthropic",
        ("javascript", "fetch") => "javascript",
        ("bash", "curl") => "curl",
        ("bash", "openai") => "openai",
        ("bash", "anthropic") => "anthropic",
        ("bash", "macOS and Linux") => "unix",
        ("powershell", _) => "windows",
        _ => return (None, rest),
    };
    (Some(id), String::new())
}

fn tab(choice: Option<&'static str>, language: &str, text: &str) -> Tab {
    let (html, copy) = if language == "diff" {
        let (html, copy) = diff(text);
        (html, Some(copy))
    } else {
        (block(language, text), None)
    };
    Tab { id: choice.unwrap_or_default(), name: String::new(), html, copy }
}

fn block(language: &str, text: &str) -> String {
    // PowerShell has no colours of its own; those of a shell are right for one line.
    let language = if language == "powershell" { "bash" } else { language };
    to_html(&Document { blocks: vec![Block::Code { language: language.to_owned(), text: text.to_owned() }] })
}

/// A change: lines that go, lines that come, and what is left of it for the clipboard.
pub(crate) fn diff(text: &str) -> (String, String) {
    let mut html = String::from("<pre tabindex=\"0\"><code>");
    let mut copy = Vec::new();
    for line in text.lines() {
        let mut signs = line.chars();
        let (sign, rest) = (signs.next().unwrap_or(' '), signs.as_str());
        let coloured = coloured(rest);
        match sign {
            '+' => html.push_str(&format!("<ins>{coloured}</ins>\n")),
            '-' => html.push_str(&format!("<del>{coloured}</del>\n")),
            _ => html.push_str(&format!("{coloured}\n")),
        }
        if sign != '-' {
            copy.push(rest);
        }
    }
    html.push_str("</code></pre>");
    (html, copy.join("\n"))
}

/// Strings only: a piece of a program has too little around it for more.
fn coloured(line: &str) -> String {
    let mut out = String::new();
    for piece in highlight("python", line) {
        if piece.colour == blance_markdown::Colour::String {
            out.push_str(&format!("<span class=\"s\">{}</span>", escape(piece.text)));
        } else {
            out.push_str(&escape(piece.text));
        }
    }
    out
}

/// The name of the language, and of the kit where a block has both.
fn name_tabs(sample: &mut Sample) {
    let known = |id: &str| CHOICES.iter().find(|c| c.0 == id);
    let kits: std::collections::BTreeSet<&str> = sample
        .tabs
        .iter()
        .filter_map(|t| known(t.id))
        .filter(|c| !c.2.is_empty())
        .map(|c| c.3)
        .filter(|k| !k.is_empty())
        .collect();
    for tab in &mut sample.tabs {
        let Some((_, name, language, kit)) = known(tab.id) else { continue };
        let kit = match *kit {
            "openai" if kits.len() > 1 && !language.is_empty() => "OpenAI ",
            "anthropic" if kits.len() > 1 && !language.is_empty() => "Anthropic ",
            _ => "",
        };
        tab.name = format!("{kit}{name}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(fences: &[&str]) -> Vec<Sample> {
        let blocks =
            fences.iter().map(|f| ((*f).to_owned(), f.split(' ').next().unwrap().to_owned(), "x = 1".to_owned()));
        samples(blocks.collect(), &mut 0)
    }

    fn names(sample: &Sample) -> Vec<&str> {
        sample.tabs.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn blocks_in_several_languages_become_tabs() {
        let all = made(&["bash curl", "python openai", "javascript openai", "json Answer"]);
        assert_eq!(all.len(), 2, "an answer is no language");
        assert_eq!(names(&all[0]), ["curl", "Python", "Node.js"]);
        assert_eq!((all[1].title.as_str(), all[1].id.as_str()), ("Answer", "code-2"));
        let both = made(&["bash curl", "python openai", "python anthropic"]);
        assert_eq!(names(&both[0]), ["curl", "OpenAI Python", "Anthropic Python"]);
        assert_eq!(
            names(&made(&["bash python openai", "bash javascript anthropic"])[0]),
            ["OpenAI Python", "Anthropic Node.js"]
        );
        assert_eq!(made(&["toml config.toml", "bash"]).len(), 2);
        assert_eq!(names(&made(&["bash openai", "bash anthropic"])[0]), ["OpenAI SDK", "Anthropic SDK"]);
    }

    #[test]
    fn par_185_the_nearest_language_is_shown_where_the_chosen_one_is_missing() {
        let all =
            made(&["bash curl", "python openai", "javascript openai", "python anthropic", "javascript anthropic"]);
        let chosen = |choice| all[0].tabs[all[0].chosen(choice)].id;
        assert_eq!(chosen(Some("javascript-anthropic")), "javascript-anthropic");
        assert_eq!(chosen(Some("python")), "python-openai");
        assert_eq!(chosen(Some("anthropic")), "python-anthropic");
        assert_eq!((chosen(None), chosen(Some("windows"))), ("curl", "curl"));
        assert_eq!((choice("curl"), choice("<b>")), (Some("curl"), None));
    }

    #[test]
    fn a_change_is_copied_without_its_old_lines() {
        let (html, copy) = diff(" a = B(\n-    k=\"<old>\",\n+    k=\"new\",\n )");
        assert_eq!(copy, "a = B(\n    k=\"new\",\n)");
        assert!(html.contains("<del>    k=<span class=\"s\">&quot;&lt;old&gt;&quot;</span>,</del>\n"), "{html}");
        assert_eq!(html.matches("<ins>").count(), 1);
    }

    #[test]
    fn fences_are_read_in_order() {
        assert_eq!(fences("a\n```python openai\n```\n\n```json Answer\nx\n```\n"), ["python openai", "json Answer"]);
    }
}
