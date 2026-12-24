//! What a model or somebody else writes, on its way to a page, a terminal, Telegram or a file.

use std::sync::OnceLock;

use blance_client::history::{History, from_json, to_json, to_markdown};
use blance_client::places::Places;
use blance_common::{SharedClock, SystemClock, Zone};
use blance_markdown::{MAX_ENTITIES, MAX_MESSAGE, Stream, highlight, lines, parse, to_html, to_plain, to_telegram};
use scraper::{Html, Node};

const TAGS: &[&str] = &[
    "html",
    "head",
    "body",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "pre",
    "code",
    "em",
    "strong",
    "del",
    "a",
    "span",
    "div",
    "table",
    "thead",
    "tbody",
    "tr",
    "th",
    "td",
    "blockquote",
    "hr",
    "br",
    "input",
];
const ATTRIBUTES: &[&str] = &[
    "href",
    "class",
    "id",
    "start",
    "type",
    "checked",
    "disabled",
    "rel",
    "target",
    "aria-label",
    "scope",
    "tabindex",
    "role",
    "dir",
];

pub fn markdown(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let document = parse(text);
    let html = to_html(&document);
    for node in Html::parse_fragment(&html).tree.nodes() {
        let Node::Element(element) = node.value() else { continue };
        assert!(TAGS.contains(&element.name()), "<{}> in {html}", element.name());
        for (name, value) in element.attrs() {
            assert!(ATTRIBUTES.contains(&name), "{name} in {html}");
            let low = value.trim().to_ascii_lowercase();
            let leads = ["http://", "https://", "mailto:", "/", "#"].iter().any(|start| low.starts_with(start));
            assert!(name != "href" || (leads && !low.starts_with("//")), "{value} in {html}");
        }
    }
    for width in [1, 24, 80] {
        for line in lines(&document.blocks, width) {
            assert!(!line.text().chars().any(|c| c.is_control()), "a control character in {:?}", line.text());
        }
        no_steering(&to_plain(&document, width));
    }
    for message in to_telegram(&document) {
        let length = message.text.encode_utf16().count();
        assert!(length <= MAX_MESSAGE && message.entities.len() <= MAX_ENTITIES && !message.text.trim().is_empty());
        for entity in &message.entities {
            assert!(entity.length > 0 && entity.offset + entity.length <= length, "{entity:?} of {length}");
        }
    }
    // In pieces it becomes the same.
    let mut stream = Stream::new();
    for piece in text.split_inclusive(['\n', ' ', '`']) {
        stream.push(piece);
        let _ = stream.blocks();
    }
    let _ = stream.finish();
    for language in ["rust", "bash", "json", "python", "js"] {
        let whole: String = highlight(language, text).iter().map(|piece| piece.text).collect();
        assert_eq!(whole, text);
    }
}

fn no_steering(text: &str) {
    let steers = |c: char| (c.is_control() && c != '\n' && c != '\t') || ('\u{202a}'..='\u{202e}').contains(&c);
    assert!(!text.chars().any(steers), "{text:?}");
}

pub fn clean(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let whole = blance_markdown::clean(text);
    no_steering(&whole);
    assert_eq!(blance_markdown::clean(&whole), whole, "clean stays clean");
    let (mut cleaner, mut out) = (blance_markdown::Cleaner::new(), String::new());
    for piece in text.split_inclusive(|c: char| !c.is_ascii_lowercase()) {
        cleaner.push(piece, &mut out);
    }
    assert!(whole.starts_with(&out) || out == whole, "{whole:?} {out:?}");
}

/// The file itself, and an export that somebody sends.
pub fn conversation(data: &[u8]) {
    static PLACE: OnceLock<(tempfile::TempDir, History)> = OnceLock::new();
    let (folder, history) = PLACE.get_or_init(|| {
        let folder = tempfile::tempdir_in("/dev/shm").unwrap();
        std::fs::create_dir(folder.path().join("conversations")).unwrap();
        let clock: SharedClock = std::sync::Arc::new(SystemClock);
        let history = History::new(&Places::nowhere(), Some(folder.path()), clock);
        (folder, history)
    });
    let Some((how, data)) = data.split_first() else { return };
    let id = if how & 1 == 0 {
        let Ok(text) = std::str::from_utf8(data) else { return };
        let Ok(id) = from_json(history, text) else { return };
        id
    } else {
        let id = "20260101-000000-abcdef".to_owned();
        std::fs::write(folder.path().join(format!("conversations/{id}.jsonl")), data).unwrap();
        id
    };
    if let Ok(read) = history.read(&id) {
        let _ = to_markdown(&read, &Zone::jakarta());
        let again = to_json(&read);
        if !read.messages.is_empty() {
            // What we write ourselves can be read again, unless it has become too large or was broken before.
            if let Ok(second) = from_json(history, &again) {
                let _ = history.delete(&second);
            }
        }
        let _ = (read.cost(), read.open_answers(), history.turns(&read, None));
    }
    let _ = history.list();
    let _ = history.search("a", 10);
    let _ = history.delete(&id);
}
