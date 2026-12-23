//! HTML for our own documentation. The page that shows it has to trust it, so give it only text from our own files.

use crate::highlight::{Colour, highlight};
use crate::tree::{Alignment, Block, Cell, Document, Run, Table, runs_text, same_link};

/// Escapes text for use between tags and inside a quoted attribute.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    push_escaped(&mut out, text);
    out
}

fn push_escaped(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

/// Writes the document as HTML without styles and scripts.
///
/// Classes for the style sheet: `anchor` (the link beside a heading), `table-scroll`, `left`, `center`, `right`, `task`,
/// `language-<name>` and, inside code, `k` (keyword), `s` (string), `n` (number), `c` (comment).
pub fn to_html(document: &Document) -> String {
    let mut out = String::new();
    blocks(&mut out, &document.blocks, false);
    out
}

fn blocks(out: &mut String, blocks: &[Block], tight: bool) {
    for block in blocks {
        match block {
            Block::Heading(h) => {
                let (level, anchor) = (h.level, escape(&h.anchor));
                out.push_str(&format!("<h{level} id=\"{anchor}\">"));
                runs(out, &h.text);
                let words = escape(&runs_text(&h.text));
                out.push_str(&format!(
                    " <a class=\"anchor\" href=\"#{anchor}\" aria-label=\"Link to {words}\">#</a></h{level}>\n"
                ));
            }
            Block::Paragraph(text) if tight => runs(out, text),
            Block::Paragraph(text) => {
                out.push_str("<p>");
                runs(out, text);
                out.push_str("</p>\n");
            }
            Block::List { start, tight, items } => list(out, *start, *tight, items),
            Block::Quote(inner) => {
                out.push_str("<blockquote>\n");
                self::blocks(out, inner, false);
                out.push_str("</blockquote>\n");
            }
            Block::Code { language, text } => code(out, language, text),
            Block::Table(t) => table(out, t),
            Block::Rule => out.push_str("<hr>\n"),
        }
    }
}

fn list(out: &mut String, start: Option<u64>, tight: bool, items: &[crate::tree::Item]) {
    match start {
        None => out.push_str("<ul>\n"),
        Some(1) => out.push_str("<ol>\n"),
        Some(n) => out.push_str(&format!("<ol start=\"{n}\">\n")),
    }
    for item in items {
        match item.task {
            None => out.push_str("<li>"),
            Some(done) => {
                let checked = if done { " checked" } else { "" };
                let label = if done { "Done" } else { "Not done" };
                out.push_str(&format!(
                    "<li class=\"task\"><input type=\"checkbox\" disabled{checked} aria-label=\"{label}\"> "
                ));
            }
        }
        blocks(out, &item.blocks, tight);
        out.push_str("</li>\n");
    }
    out.push_str(if start.is_none() { "</ul>\n" } else { "</ol>\n" });
}

fn code(out: &mut String, language: &str, text: &str) {
    // A block that scrolls must be reachable with the keyboard.
    out.push_str("<pre tabindex=\"0\"><code");
    if !language.is_empty() {
        out.push_str(&format!(" class=\"language-{}\"", escape(&language.to_ascii_lowercase())));
    }
    out.push('>');
    for piece in highlight(language, text) {
        let class = match piece.colour {
            Colour::Keyword => "k",
            Colour::String => "s",
            Colour::Number => "n",
            Colour::Comment => "c",
            Colour::Plain => {
                push_escaped(out, piece.text);
                continue;
            }
        };
        out.push_str(&format!("<span class=\"{class}\">"));
        push_escaped(out, piece.text);
        out.push_str("</span>");
    }
    out.push_str("\n</code></pre>\n");
}

fn table(out: &mut String, table: &Table) {
    out.push_str("<div class=\"table-scroll\" role=\"region\" aria-label=\"Table\" tabindex=\"0\"><table>\n<thead>\n");
    row(out, "th scope=\"col\"", "th", table, &table.header);
    out.push_str("</thead>\n<tbody>\n");
    for cells in &table.rows {
        row(out, "td", "td", table, cells);
    }
    out.push_str("</tbody>\n</table></div>\n");
}

fn row(out: &mut String, open: &str, close: &str, table: &Table, cells: &[Cell]) {
    out.push_str("<tr>");
    for (i, alignment) in table.alignments.iter().enumerate() {
        let class = match alignment {
            Alignment::None => "",
            Alignment::Left => " class=\"left\"",
            Alignment::Center => " class=\"center\"",
            Alignment::Right => " class=\"right\"",
        };
        out.push_str(&format!("<{open}{class}>"));
        runs(out, cells.get(i).map_or(&[], Vec::as_slice));
        out.push_str(&format!("</{close}>"));
    }
    out.push_str("</tr>\n");
}

fn runs(out: &mut String, runs: &[Run]) {
    for group in runs.chunk_by(|a, b| same_link(a.link.as_ref(), b.link.as_ref())) {
        let link = group.first().and_then(|r| r.link.as_ref());
        if let Some(link) = link {
            let away = if link.starts_with(['/', '#']) { "" } else { " rel=\"noopener noreferrer\"" };
            out.push_str(&format!("<a href=\"{}\"{away}>", escape(link)));
        }
        for run in group {
            let tags = [(run.strong, "strong"), (run.emphasis, "em"), (run.strike, "del"), (run.code, "code")];
            for (_, tag) in tags.iter().filter(|(on, _)| *on) {
                out.push_str(&format!("<{tag}>"));
            }
            push_escaped_lines(out, &run.text);
            for (_, tag) in tags.iter().rev().filter(|(on, _)| *on) {
                out.push_str(&format!("</{tag}>"));
            }
        }
        if link.is_some() {
            out.push_str("</a>");
        }
    }
}

fn push_escaped_lines(out: &mut String, text: &str) {
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push_str("<br>\n");
        }
        push_escaped(out, line);
    }
}

#[cfg(test)]
mod tests {
    use crate::{parse, to_html};

    #[test]
    fn every_kind_of_block() {
        let text = "## Use *the* `key`\n\nA **bold _both_** ~~no~~ [link `x`](https://a.example/?a=1&b='2') and [here](#x)  \nnext\n\n- one\n- [x] two\n\n3. a\n\n   b\n\n> q\n\n```json\n{\"a\": 1}\n```\n\n| A | B |\n|:-:|--:|\n| 1 |\n\n***\n";
        let want = "<h2 id=\"use-the-key\">Use <em>the</em> <code>key</code> <a class=\"anchor\" href=\"#use-the-key\" aria-label=\"Link to Use the key\">#</a></h2>\n\
<p>A <strong>bold </strong><strong><em>both</em></strong> <del>no</del> <a href=\"https://a.example/?a=1&amp;b=&#39;2&#39;\" rel=\"noopener noreferrer\">link <code>x</code></a> and <a href=\"#x\">here</a><br>\nnext</p>\n\
<ul>\n<li>one</li>\n<li class=\"task\"><input type=\"checkbox\" disabled checked aria-label=\"Done\"> two</li>\n</ul>\n\
<ol start=\"3\">\n<li><p>a</p>\n<p>b</p>\n</li>\n</ol>\n\
<blockquote>\n<p>q</p>\n</blockquote>\n\
<pre tabindex=\"0\"><code class=\"language-json\">{<span class=\"s\">&quot;a&quot;</span>: <span class=\"n\">1</span>}\n</code></pre>\n\
<div class=\"table-scroll\" role=\"region\" aria-label=\"Table\" tabindex=\"0\"><table>\n<thead>\n<tr><th scope=\"col\" class=\"center\">A</th><th scope=\"col\" class=\"right\">B</th></tr>\n</thead>\n<tbody>\n<tr><td class=\"center\">1</td><td class=\"right\"></td></tr>\n</tbody>\n</table></div>\n\
<hr>\n";
        assert_eq!(to_html(&parse(text)), want);
    }

    #[test]
    fn markup_in_the_input_stays_text() {
        for text in [
            "<script>alert(1)</script>",
            "a <img src=x onerror=alert(1)> b",
            "[x](javascript:alert(1))",
            "![\"><script>](https://a.example)",
            "```\"><script>\n</code><script>\n```",
            "# <script> \" onclick=\"x",
            "`<script>`",
            "&lt;script&gt;",
            "[\"onclick=x](https://a.example/\"onclick=\"x)",
        ] {
            let html = to_html(&parse(text));
            assert!(!html.contains("<script") && !html.contains("<img") && !html.contains("javascript:\""), "{html}");
            assert!(!html.contains("\"onclick") && !html.contains("\" onclick"), "{html}");
        }
        assert_eq!(to_html(&parse("[x](javascript:alert(1))")), "<p>x</p>\n");
    }
}
