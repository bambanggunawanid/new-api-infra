//! A page as somebody hears it: headings, sentences, links with their addresses, fields, buttons. Snapshots of this text
//! show in a review what changed for people, and stay the same when only styles or drawings change.

use scraper::node::Node;
use scraper::{ElementRef, Html};

/// The page as lines of text.
pub fn reading(html: &str) -> String {
    let doc = Html::parse_document(html);
    let mut out = Lines::default();
    for child in doc.root_element().children().filter_map(ElementRef::wrap).filter(|e| e.value().name() == "body") {
        walk(child, &mut out);
    }
    out.end();
    out.done.join("\n") + "\n"
}

#[derive(Default)]
struct Lines {
    done: Vec<String>,
    now: String,
}

impl Lines {
    fn add(&mut self, words: &str) {
        for word in words.split([' ', '\n', '\t']).filter(|w| !w.is_empty()) {
            let tight = self.now.is_empty() || word.starts_with([',', '.', ')', ']', ':', ';', '?']) && word.len() < 3;
            if !tight {
                self.now.push(' ');
            }
            self.now.push_str(word);
        }
    }

    fn end(&mut self) {
        let line = std::mem::take(&mut self.now);
        if !line.trim().is_empty() {
            self.done.push(line);
        }
    }

    fn line(&mut self, line: &str) {
        self.end();
        self.now = line.to_owned();
        self.end();
    }
}

/// Elements that begin a line of their own.
const BLOCKS: [&str; 22] = [
    "p",
    "div",
    "section",
    "header",
    "footer",
    "main",
    "nav",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "form",
    "fieldset",
    "table",
    "tr",
    "pre",
    "aside",
    "figure",
    "figcaption",
    "details",
    "label",
];

fn walk(element: ElementRef, out: &mut Lines) {
    let value = element.value();
    let name = value.name();
    let hidden = value.attr("aria-hidden") == Some("true") || value.attr("type") == Some("hidden");
    if hidden || matches!(name, "script" | "noscript" | "template") {
        return;
    }
    let label = value.attr("aria-label").unwrap_or_default();
    match name {
        "svg" => {
            if !label.is_empty() {
                out.line(&format!("[picture: {label}]"));
            }
        }
        "h1" | "h2" | "h3" | "h4" => {
            let level = name.as_bytes().get(1).map_or(1, |digit| usize::from(digit - b'0'));
            out.line(&format!("{} {}", "#".repeat(level), said(element)));
        }
        "a" => {
            let words = if label.is_empty() { said(element) } else { label.to_owned() };
            out.add(&format!("[{words}]({})", value.attr("href").unwrap_or_default()));
        }
        "button" => {
            let words = if label.is_empty() { said(element) } else { format!("{label}: {}", said(element)) };
            out.add(&format!("<{words}>"));
        }
        "input" => {
            let kind = value.attr("type").unwrap_or("text");
            let chosen = if value.attr("checked").is_some() { "(x)" } else { "( )" };
            match kind {
                "radio" | "checkbox" => out.add(chosen),
                _ => out.add(&format!(
                    "{label} [{kind}: {}]",
                    value.attr("value").or(value.attr("placeholder")).unwrap_or_default()
                )),
            }
        }
        "select" => {
            let options = element.descendants().filter_map(ElementRef::wrap).filter(|e| e.value().name() == "option");
            let shown: Vec<_> = options.collect();
            let chosen = shown
                .iter()
                .find(|o| o.attr("selected").is_some())
                .or(shown.first())
                .map(|o| said(*o))
                .unwrap_or_default();
            out.add(&format!("{label} [choice of {}: {chosen}]", shown.len()));
        }
        _ => {
            let block = BLOCKS.contains(&name);
            if block {
                out.end();
            }
            for child in element.children() {
                match child.value() {
                    Node::Text(text) => out.add(text),
                    Node::Element(_) => ElementRef::wrap(child).into_iter().for_each(|e| walk(e, out)),
                    _ => {}
                }
            }
            if block {
                out.end();
            }
        }
    }
}

/// The words of an element without those that are hidden from readers.
fn said(element: ElementRef) -> String {
    let mut inner = Lines::default();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => inner.add(text),
            Node::Element(_) => ElementRef::wrap(child).into_iter().for_each(|e| walk(e, &mut inner)),
            _ => {}
        }
    }
    inner.end();
    inner.done.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_reads_like_a_text() {
        let html = "<!doctype html><html><head><title>x</title></head><body><h1>6 keys. <span>1 stopped</span></h1>\
            <p>It has <b>stopped</b>, see <a href=\"/a\">why</a>.</p><svg aria-label=\"Rp 5 left\"></svg><svg aria-hidden=\"true\"></svg>\
            <form><input type=\"hidden\" value=\"t\"><label>Cap <input name=\"c\" value=\"5\"></label><button>Raise</button></form></body></html>";
        assert_eq!(
            reading(html),
            "# 6 keys. 1 stopped\nIt has stopped, see [why](/a).\n[picture: Rp 5 left]\nCap [text: 5]\n<Raise>\n"
        );
    }
}
