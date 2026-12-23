//! The tree, reading in pieces, and speed.

use std::time::{Duration, Instant};

use blance_markdown::{Block, Document, Item, Run, Stream, lines, parse, runs_text, to_html, to_plain, to_telegram};
use proptest::prelude::*;

fn run(text: &str) -> Run {
    Run { text: text.to_owned(), ..Run::default() }
}

fn words(text: &str) -> Block {
    Block::Paragraph(vec![run(text)])
}

#[test]
fn inline_styles_are_flat_runs() {
    let document = parse("a **b *c* `d`** ~~e~~ [f **g**](https://a.example) ![a cat](https://evil.example/x.png)");
    let strong = |text: &str| Run { strong: true, ..run(text) };
    let link = Some("https://a.example".into());
    assert_eq!(
        document.blocks,
        [Block::Paragraph(vec![
            run("a "),
            strong("b "),
            Run { emphasis: true, ..strong("c") },
            strong(" "),
            Run { code: true, ..strong("d") },
            run(" "),
            Run { strike: true, ..run("e") },
            run(" "),
            Run { link: link.clone(), ..run("f ") },
            Run { link, ..strong("g") },
            run(" a cat"),
        ])]
    );
}

#[test]
fn lists_nest_and_hold_tasks() {
    let document = parse("- [x] a\n  1. b\n  2. c\n- [ ] d\n\n7. e\n\n   f\n");
    let item = |task, blocks| Item { task, blocks };
    let inner = Block::List {
        start: Some(1),
        tight: true,
        items: vec![item(None, vec![words("b")]), item(None, vec![words("c")])],
    };
    assert_eq!(
        document.blocks,
        [
            Block::List {
                start: None,
                tight: true,
                items: vec![item(Some(true), vec![words("a"), inner]), item(Some(false), vec![words("d")])]
            },
            Block::List { start: Some(7), tight: false, items: vec![item(None, vec![words("e"), words("f")])] },
        ]
    );
}

#[test]
fn raw_html_is_text() {
    assert_eq!(
        parse("a <b onclick=x>c</b>\n\n<script>\nalert(1)\n\n</script>\n\nz").blocks,
        [words("a <b onclick=x>c</b>"), words("<script>\nalert(1)\n\n</script>"), words("z")]
    );
}

#[test]
fn character_codes_cannot_bring_back_what_was_removed() {
    let text =
        "a&#27;[31mb&#x202e;c&#8203;d `&#27;` [e](https://a.example/&#x202e;x)\n\n```&#27;x\n\x1b[31mcode\n```\n";
    let plain = to_plain(&parse(text), 80);
    assert!(plain.contains("[31mbcd"), "{plain}");
    assert!(plain.chars().all(|c| !c.is_control() || c == '\n'));
    assert!(!plain.contains('\u{202e}') && !plain.contains('\u{200b}'));
    assert!(plain.contains("e\n"), "the link is gone: {plain}");
}

#[test]
fn an_open_code_fence_is_code() {
    let mut stream = Stream::new();
    stream.push("Look:\n```rust\nfn ma");
    let code = |text: &str| Block::Code { language: "rust".into(), text: text.into() };
    assert_eq!(stream.blocks(), [words("Look:"), code("fn ma")]);
    assert_eq!(stream.finished(), 1);
    stream.push("in() {}\n\n# no heading\n```\nAfter");
    assert_eq!(stream.finished(), 2);
    assert_eq!(stream.blocks(), [words("Look:"), code("fn main() {}\n\n# no heading"), words("After")]);
}

#[test]
fn a_paragraph_is_not_a_heading_while_a_list_begins() {
    let mut stream = Stream::new();
    stream.push("Two ways:\n-");
    assert_eq!(stream.blocks(), [words("Two ways:")]);
    stream.push(" one");
    assert!(matches!(stream.blocks(), [Block::Paragraph(_), Block::List { .. }]));
}

#[test]
fn an_address_defined_at_the_end_reaches_the_link_before() {
    let text = "First\n\nSee [the page][1] and [2].\n\n# About [a][1]\n\n[1]: https://a.example\n[2]: javascript:x\n";
    let mut stream = Stream::new();
    stream.push(text);
    assert_eq!(runs_text(stream.blocks().iter().find_map(paragraph_with_link).unwrap_or(&[])), "");
    assert_eq!(stream.finished(), 3);
    let end = stream.finish();
    assert_eq!(end.changed_from, 1);
    let Block::Paragraph(runs) = &end.document.blocks[1] else { panic!() };
    assert_eq!(runs[1], Run { link: Some("https://a.example".into()), ..run("the page") });
    assert_eq!(runs_text(runs), "See the page and 2.");
    assert_eq!(end.document.headings()[0].anchor, "about-a");
}

fn paragraph_with_link(block: &Block) -> Option<&[Run]> {
    match block {
        Block::Paragraph(runs) if runs.iter().any(|r| r.link.is_some()) => Some(runs),
        _ => None,
    }
}

#[test]
fn one_long_address_cannot_blow_up_the_document() {
    let text = format!("[a]: /{}\n\n{}", "x".repeat(2000), "[a]\n\n".repeat(20_000));
    assert!(to_html(&parse(&text)).len() < 1_000_000);
}

#[test]
fn deep_nesting_is_cut_off() {
    fn depth(blocks: &[Block]) -> usize {
        let inner = |b: &Block| match b {
            Block::Quote(b) => 1 + depth(b),
            Block::List { items, .. } => 1 + items.iter().map(|i| depth(&i.blocks)).max().unwrap_or(0),
            _ => 0,
        };
        blocks.iter().map(inner).max().unwrap_or(0)
    }
    for unit in ["> ", ">", "- ", "1. ", "> - "] {
        let document = parse(&format!("{}end", unit.repeat(5000)));
        assert!(depth(&document.blocks) <= 24);
        assert!(to_plain(&document, 80).contains("end"), "{unit}");
    }
}

/// Texts that look like Markdown, with everything that makes cutting them difficult.
fn markdown() -> impl Strategy<Value = String> {
    markdown_of(|_| true)
}

fn markdown_of(keep: impl Fn(&str) -> bool) -> impl Strategy<Value = String> {
    let mut bits = vec![
        "\n",
        "\n",
        "\n",
        "\n\n",
        "\n\n",
        " ",
        "  ",
        "   ",
        "    ",
        "\t",
        "a",
        "b c",
        "- ",
        "* ",
        "+ ",
        "1. ",
        "2) ",
        "10. ",
        "> ",
        ">",
        "```",
        "```",
        "````",
        "~~~",
        "``` x`",
        "`",
        "***",
        "---",
        "===",
        "# ",
        "## a",
        "<div>",
        "</div>",
        "<pre>",
        "</pre>",
        "<!--",
        "-->",
        "<?",
        "?>",
        "<script>",
        "</script>",
        "<x>",
        "<",
        ">",
        "[a]",
        "[a]: /b",
        "[a]:",
        "[b]: https://c",
        "[a][b]",
        "\"",
        "'",
        "(",
        "|",
        "| a | b |",
        "|--|:-:|",
        "|-",
        "[ ] ",
        "[x] ",
        "**",
        "_",
        "~~",
        "\\",
        "&#27;",
        "\r",
        "\r\n",
        "\x1b[1m",
        "é",
        "語",
        "👩\u{200d}💻",
    ];
    bits.retain(|b| keep(b));
    prop::collection::vec(prop::sample::select(bits), 0..60).prop_map(|v| v.concat())
}

/// The parser's own reading of the whole text, as the kinds and places of its blocks, without the inline part.
fn outline_of_parser(text: &str) -> Vec<String> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut out = Vec::new();
    let mut words = String::new();
    let flush = |out: &mut Vec<String>, words: &mut String| {
        if !words.trim().is_empty() {
            out.push(words.trim().to_owned());
        }
        words.clear();
    };
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. }
                | Tag::Paragraph => {}
                Tag::HtmlBlock => flush(&mut out, &mut words),
                tag => {
                    flush(&mut out, &mut words);
                    let name = match tag {
                        Tag::Heading { level, .. } => format!("h{}", level as u8),
                        Tag::BlockQuote(_) => "quote".into(),
                        Tag::CodeBlock(_) => "code".into(),
                        Tag::List(start) => format!("list {start:?}"),
                        Tag::Item => "item".into(),
                        Tag::Table(_) => "table".into(),
                        Tag::TableHead | Tag::TableRow => "row".into(),
                        _ => continue,
                    };
                    out.push(name);
                }
            },
            Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock | TagEnd::TableCell,
            ) => {
                flush(&mut out, &mut words);
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flush(&mut out, &mut words);
                out.push("end".into());
            }
            Event::End(TagEnd::List(_)) => {
                flush(&mut out, &mut words);
                out.push("end".into());
            }
            Event::End(TagEnd::HtmlBlock) => {
                flush(&mut out, &mut words);
            }
            Event::Text(t) | Event::Code(t) | Event::Html(t) => words.push_str(&t),
            Event::InlineHtml(t) => words.push_str(&t.replace('\n', " ")),
            Event::SoftBreak => words.push(' '),
            Event::HardBreak => words.push('\n'),
            Event::Rule => {
                flush(&mut out, &mut words);
                out.push("rule".into());
            }
            _ => {}
        }
    }
    out
}

fn outline_of_tree(blocks: &[Block], out: &mut Vec<String>) {
    let words = |out: &mut Vec<String>, text: &str| {
        if !text.trim().is_empty() {
            out.push(text.trim().to_owned());
        }
    };
    for block in blocks {
        match block {
            Block::Heading(h) => {
                out.push(format!("h{}", h.level));
                words(out, &runs_text(&h.text));
            }
            Block::Paragraph(runs) => words(out, &runs_text(runs)),
            Block::List { start, items, .. } => {
                out.push(format!("list {start:?}"));
                for item in items {
                    out.push("item".into());
                    outline_of_tree(&item.blocks, out);
                }
                out.push("end".into());
            }
            Block::Quote(inner) => {
                out.push("quote".into());
                outline_of_tree(inner, out);
                out.push("end".into());
            }
            Block::Code { text, .. } => {
                out.push("code".into());
                words(out, text);
            }
            Block::Table(t) => {
                out.push("table".into());
                for row in std::iter::once(&t.header).chain(&t.rows) {
                    out.push("row".into());
                    row.iter().for_each(|c| words(out, &runs_text(c)));
                }
            }
            Block::Rule => out.push("rule".into()),
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn any_split_gives_the_same_document(
        text in prop_oneof![4 => markdown(), 1 => any::<String>()],
        cuts in prop::collection::vec((any::<prop::sample::Index>(), any::<bool>()), 0..12),
    ) {
        let whole = parse(&text);
        let mut places: Vec<(usize, bool)> = cuts.iter().map(|(i, look)| (i.index(text.len() + 1), *look)).collect();
        places.sort_unstable();
        let mut stream = Stream::new();
        let mut from = 0;
        let mut kept: Vec<Block> = Vec::new();
        for (mut to, look) in places {
            while !text.is_char_boundary(to) {
                to -= 1;
            }
            stream.push(&text[from.min(to)..to]);
            from = from.max(to);
            if look {
                let finished = stream.finished();
                let blocks = stream.blocks();
                prop_assert_eq!(&blocks[..kept.len()], &kept[..], "a finished block changed");
                kept = blocks[..finished].to_vec();
            }
        }
        stream.push(&text[from..]);
        let end = stream.finish();
        let same = kept.len().min(end.changed_from);
        prop_assert_eq!(&end.document.blocks[..same], &kept[..same]);
        prop_assert_eq!(end.document, whole);
    }

    /// Cutting the text into parts must not change its meaning.
    #[test]
    fn the_tree_is_what_the_parser_reads(
        // Left out: what is changed on purpose, which is hidden characters and definitions (their place decides here).
        text in markdown_of(|bit| !bit.contains(['&', '\r', '\x1b', '\u{200d}', '\t']) && !bit.starts_with("[a") && !bit.starts_with("[b")),
    ) {
        let mut tree = Vec::new();
        outline_of_tree(&parse(&text).blocks, &mut tree);
        prop_assert_eq!(tree, outline_of_parser(&text));
    }

    #[test]
    fn no_output_breaks(text in prop_oneof![markdown(), any::<String>()], width in 0usize..120) {
        let document = parse(&text);
        to_html(&document);
        to_plain(&document, width);
        to_telegram(&document);
    }
}

/// Unoptimised code gets a smaller text: it is about ten times slower.
const SIZE: usize = if cfg!(debug_assertions) { 10_000 } else { 1_000_000 };

fn heavy() -> Vec<(String, String)> {
    let mut texts: Vec<(String, String)> = [
        ">",
        "> ",
        ">\n",
        "> a\n",
        "- ",
        "- a\n",
        "- a\n\n",
        "1. ",
        "[",
        "]",
        "[a](",
        "[a](b",
        "![",
        "[a]",
        "[a]\n\n",
        "[a][b]",
        "[[a]",
        "`",
        "`` ",
        "`a",
        "`\n",
        "```\n",
        "~~~\n",
        "```\n\n",
        "*",
        "*a ",
        "**a",
        "_a_",
        "*a_ ",
        "a*",
        "~~a",
        "<",
        "<a ",
        "<!--",
        "<?",
        "<![CDATA[",
        "<div>\n\n",
        "<a>\n\na\n\n",
        "&",
        "&#27;",
        "\\",
        "|",
        "|\n",
        "| a ",
        "|-",
        "# a\n",
        "# ",
        "a\n\n",
        "a\n",
        "\n",
        " ",
        "\t",
        "    a\n",
        "\x1b[",
        "\x1b]",
        "\r",
        "語",
        "\u{200d}",
        "👩\u{200d}",
        "\u{301}",
        "***\n",
        "===\n",
        "a  \n",
        "(",
        "[a]: b\n",
        "[a]:",
        "\"",
        "<a@b.c>",
        "http://a.b ",
        "- [ ] a\n",
        "  - a\n   - b\n",
        "a 1. ",
        "```a\nb\n```\n",
        "[^a]",
        "{",
        "$",
    ]
    .iter()
    .map(|unit| (format!("{unit:?}"), unit.repeat(SIZE / unit.len())))
    .collect();
    let half = SIZE / 2;
    let root = SIZE.isqrt();
    let mut add = |name: &str, text: String| texts.push((name.to_owned(), text));
    let definitions = |gap: &str| (0..SIZE / 30).map(|i| format!("[{i}]: /{i}\n{gap}")).collect::<String>();
    let uses: String = (0..SIZE / 18).map(|i| format!("[{i}]\n\n")).collect();
    add("brackets open, then close", "[".repeat(half) + &"]".repeat(half));
    add("quotes deep, then lines", format!("{}a\n{}", ">".repeat(half), "a\n".repeat(half / 2)));
    add("quotes deep on many lines", format!("{}\n", "> ".repeat(root / 2)).repeat(root));
    add("lists deep", (0..root * 7 / 5).map(|i| format!("{}- a\n", " ".repeat(i))).collect());
    add("lists really deep", (0..root).map(|i| format!("{}- a\n", "  ".repeat(i))).collect());
    add("backticks of growing length", (1..root * 7 / 5).map(|n| "`".repeat(n) + " ").collect());
    add("definitions, then uses", definitions("") + &uses);
    add("uses, then definitions", uses + &definitions("\n"));
    add("one long definition used often", format!("[a]: /{}\n\n{}", "x".repeat(1900), "[a]\n".repeat(SIZE / 4)));
    add(
        "many wide tables",
        format!("{}\n{}\n{}\n", "|a".repeat(40), "|-".repeat(40), "|\n".repeat(4000)).repeat(SIZE / 8200 + 1),
    );
    add(
        "too wide tables",
        format!("{}\n{}\n{}\n", "|a".repeat(500), "|-".repeat(500), "|\n".repeat(500)).repeat(SIZE / 3000),
    );
    add("long column name", format!("|{}|b|\n|-|-|\n{}", "x".repeat(half), "|y\n".repeat(half / 3)));
    add("a fence in raw html", "<div>\n```\n\n".repeat(SIZE / 12));
    add("list with fences", "1. a\n   ```\n   b\n   ```\n\nc\n\n".repeat(SIZE / 28));
    add("quote with many styles", format!("> {}", "*a* `b` ".repeat(SIZE / 8)));
    texts
}

/// The time this thread worked. Other tests and programs on the machine do not count where the system can tell.
fn time(work: impl FnOnce()) -> Duration {
    let worked = || {
        std::fs::read_to_string("/proc/thread-self/schedstat")
            .ok()?
            .split(' ')
            .next()?
            .parse()
            .ok()
            .map(Duration::from_nanos)
    };
    let (start, before) = (Instant::now(), worked());
    work();
    match (before, worked()) {
        (Some(before), Some(after)) => after - before,
        _ => start.elapsed(),
    }
}

fn each_under_a_second(work: impl Fn(&str, &Document)) {
    let mut slow = Vec::new();
    for (name, text) in heavy() {
        let document = parse(&text);
        let took = time(|| work(&text, &document));
        println!("{took:>10.1?}  {name}");
        if took > Duration::from_secs(1) {
            slow.push(format!("{took:.1?} {name}"));
        }
    }
    assert!(slow.is_empty(), "{slow:?}");
}

#[test]
fn time_to_parse() {
    each_under_a_second(|text, _| drop(parse(text)));
}

#[test]
fn time_to_parse_in_pieces() {
    each_under_a_second(|text, _| {
        let mut stream = Stream::new();
        let mut from = 0;
        while from < text.len() {
            let mut to = (from + 5).min(text.len());
            while !text.is_char_boundary(to) {
                to += 1;
            }
            stream.push(&text[from..to]);
            from = to;
        }
        drop(stream.finish());
    });
}

#[test]
fn time_to_write_lines() {
    each_under_a_second(|_, document| drop(lines(&document.blocks, 80)));
}

#[test]
fn time_to_write_messages() {
    each_under_a_second(|_, document| drop(to_telegram(document)));
}

#[test]
fn time_to_write_html() {
    each_under_a_second(|_, document| drop(to_html(document)));
}

#[test]
fn a_megabyte_of_quotes_brackets_and_backticks() {
    for text in [">", "[", "]", "`"].map(|unit| unit.repeat(1_000_000 / unit.len())) {
        let took = time(|| drop(parse(&text)));
        let limit = Duration::from_secs(if cfg!(debug_assertions) { 5 } else { 1 });
        assert!(took < limit, "{took:?} {:?}", &text[..1]);
    }
}
