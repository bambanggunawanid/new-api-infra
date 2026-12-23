//! Messages for Telegram.
#![allow(clippy::expect_used)]

use blance_markdown::{EntityKind, MAX_ENTITIES, MAX_MESSAGE, Message, parse, to_telegram};
use proptest::prelude::*;

/// The text a message's entities cover.
fn covered(message: &Message) -> Vec<(&'static str, String)> {
    let units: Vec<u16> = message.text.encode_utf16().collect();
    let text = |from: usize, length: usize| String::from_utf16(&units[from..from + length]).expect("whole characters");
    message.entities.iter().map(|e| (e.kind.name(), text(e.offset, e.length))).collect()
}

fn check(messages: &[Message]) {
    for message in messages {
        let length = message.text.encode_utf16().count();
        assert!(length <= MAX_MESSAGE && message.entities.len() <= MAX_ENTITIES);
        assert!(!message.text.trim().is_empty());
        for (_, text) in covered(message) {
            assert!(!text.is_empty());
        }
        for e in &message.entities {
            assert!(e.offset + e.length <= length);
            // Entities lie inside each other or apart, and code holds nothing.
            for other in &message.entities {
                let apart = e.offset + e.length <= other.offset || other.offset + other.length <= e.offset;
                let inside = (e.offset <= other.offset && other.offset + other.length <= e.offset + e.length)
                    || (other.offset <= e.offset && e.offset + e.length <= other.offset + other.length);
                assert!(apart || inside);
            }
        }
        assert!(message.entities.is_sorted_by_key(|e| e.offset));
    }
}

#[test]
fn styles_become_entities() {
    let text = "# Judul 👍\n\nA **tebal** dan `kode` [sini](https://a.example) [x](/y).\n\n> kutip *a*\n>\n> > dalam\n\n- satu\n- [x] dua\n   - tiga\n\n```py\nx = 1\n```\n\n| A | B |\n|---|--:|\n| 1 | 20 |\n\n---";
    let messages = to_telegram(&parse(text));
    check(&messages);
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].text,
        "Judul 👍\n\nA tebal dan kode sini x.\n\nkutip a\n\ndalam\n\n• satu\n[x] dua\n   • tiga\n\nx = 1\n\nA   B\n─  ──\n1  20\n\n──────────"
    );
    assert_eq!(
        covered(&messages[0]),
        [
            ("bold", "Judul 👍".to_owned()),
            ("bold", "tebal".to_owned()),
            ("code", "kode".to_owned()),
            ("text_link", "sini".to_owned()),
            ("blockquote", "kutip a\n\ndalam".to_owned()),
            ("italic", "a".to_owned()),
            ("pre", "x = 1".to_owned()),
            ("pre", "A   B\n─  ──\n1  20".to_owned()),
        ]
    );
    assert_eq!(messages[0].entities[6].kind, EntityKind::Pre("py".to_owned()));
}

#[test]
fn a_code_block_moves_to_the_next_message_whole() {
    let code = "let x = 1;\n".repeat(300);
    let text = format!("{}\n\n```rust\n{code}```\n\nEnd", "word ".repeat(300));
    let messages = to_telegram(&parse(&text));
    check(&messages);
    assert_eq!(messages.len(), 2);
    assert_eq!(covered(&messages[1])[0].1, code.trim_end());
    assert!(messages[1].text.ends_with("\n\nEnd"));
}

#[test]
fn a_very_long_code_block_is_cut_between_lines() {
    let code: Vec<String> = (0..1000).map(|i| format!("    line {i};")).collect();
    let messages = to_telegram(&parse(&format!("```c\n{}\n```", code.join("\n"))));
    check(&messages);
    let mut back = Vec::new();
    for message in &messages {
        assert_eq!(message.entities.len(), 1);
        assert_eq!(message.entities[0].kind, EntityKind::Pre("c".to_owned()));
        assert_eq!(message.entities[0].length, message.text.encode_utf16().count());
        back.push(message.text.clone());
    }
    assert_eq!(back.join("\n"), code.join("\n"));
}

#[test]
fn words_and_entities_are_not_cut() {
    let text = "**dua kata** dan 👍👍 biasa ".repeat(700);
    let messages = to_telegram(&parse(&text));
    check(&messages);
    for message in &messages {
        for (_, bold) in covered(message) {
            assert_eq!(bold, "dua kata");
        }
        assert!(message.text.len() > 1000);
    }
}

#[test]
fn an_endless_word_and_an_endless_cluster_are_cut() {
    for text in [
        "a".repeat(10_000),
        "👍".repeat(5000),
        format!("a{}", "\u{301}".repeat(10_000)),
        format!("*{}*", "b".repeat(9000)),
    ] {
        let messages = to_telegram(&parse(&text));
        check(&messages);
        let back: String = messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(back, text.trim_matches('*'));
    }
}

proptest! {
    #[test]
    fn nothing_is_lost(
        parts in prop::collection::vec((0usize..9, prop_oneof![9 => 0usize..40, 1 => 0usize..6000]), 0..60),
    ) {
        let mut text = String::new();
        let mut words = 0;
        for (kind, length) in parts {
            let body: String = (0..length).map(|i| if i % 7 == 3 { ' ' } else if i % 11 == 0 { '👍' } else { 'a' }).collect();
            let body = body.trim();
            words += body.chars().filter(|c| *c != ' ').count();
            text.push_str(&match kind {
                0 => format!("{body}\n\n"),
                1 => format!("**{body}** "),
                2 => format!("```\n{}\n```\n", body.replace(' ', "\n")),
                3 => format!("\n\n> {body}\n> *b*\n\n"),
                4 => format!("\n- {body}\n"),
                5 => format!("[{body}](https://b.test) "),
                6 => format!("`{body}` "),
                7 => format!("\n\n# {body}\n\n"),
                _ => format!("{body} "),
            });
        }
        let messages = to_telegram(&parse(&text));
        check(&messages);
        let found: usize = messages.iter().map(|m| m.text.chars().filter(|c| matches!(c, 'a' | '👍')).count()).sum();
        prop_assert_eq!(found, words);
    }
}
