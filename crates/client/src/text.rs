//! Texts from outside are made safe in one place, before anybody can print them.

use blance_markdown::clean;
use serde_json::Value;

/// No field of an account answer is longer. What is longer is cut.
const LONGEST_FIELD: usize = 16 * 1024;

/// One safe line: no escape sequences, no hidden characters, line breaks and tabs as spaces.
pub fn one_line(text: &str) -> String {
    let safe = clean(text);
    let mut out = String::with_capacity(safe.len());
    for word in safe.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// [`one_line`], at most `most` characters, with `…` when something is missing.
pub(crate) fn short_line(text: &str, most: usize) -> String {
    let line = one_line(text);
    match line.char_indices().nth(most) {
        None => line,
        Some(_) => {
            let end = line.char_indices().nth(most.saturating_sub(1)).map_or(0, |(at, _)| at);
            format!("{}…", line[..end].trim_end())
        }
    }
}

/// A text with the line ends that most lines of another one have. The TOML library writes only the short ones.
pub(crate) fn line_ends_like(old: &str, new: &str) -> String {
    let short = new.replace("\r\n", "\n");
    if old.matches("\r\n").count() * 2 > old.matches('\n').count() { short.replace('\n', "\r\n") } else { short }
}

/// Makes every text inside a JSON value safe, however deep it lies. The parser has limited the depth.
pub(crate) fn clean_value(value: &mut Value) {
    match value {
        Value::String(text) => {
            let plain = text.len() <= LONGEST_FIELD && text.bytes().all(|b| matches!(b, b' '..=b'~'));
            if !plain {
                *text = short_line(text, LONGEST_FIELD);
            }
        }
        Value::Array(list) => list.iter_mut().for_each(clean_value),
        Value::Object(fields) => fields.values_mut().for_each(clean_value),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Whether a text can stand in a header and in a terminal: visible ASCII without spaces.
pub(crate) fn is_plain_token(text: &str) -> bool {
    !text.is_empty() && text.len() <= 512 && text.bytes().all(|b| b.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_line_stays_one_line() {
        assert_eq!(one_line(" a\u{1b}[31m red\u{1b}[0m\r\n\tb\u{202e}c "), "a red bc");
        assert_eq!(one_line("\u{1b}]0;title\u{7}ok"), "ok");
        assert_eq!(short_line("satu dua tiga", 9), "satu dua…");
        assert_eq!(short_line("satu dua", 8), "satu dua");
        assert_eq!(short_line("🙂🙂🙂", 2), "🙂…");
    }

    #[test]
    fn line_ends_follow_the_old_text() {
        assert_eq!(line_ends_like("a\r\nb\r\n", "x\ny\r\n"), "x\r\ny\r\n");
        assert_eq!(line_ends_like("a\nb\r\nc\n", "x\r\n"), "x\n");
        assert_eq!(line_ends_like("", "x\n"), "x\n");
    }

    #[test]
    fn every_text_in_a_value_is_cleaned() {
        let mut value = json!({"a": ["\u{1b}[2Jx", {"b": "y\nz", "n": 1}], "c": "plain"});
        clean_value(&mut value);
        assert_eq!(value, json!({"a": ["x", {"b": "y z", "n": 1}], "c": "plain"}));
        let mut long = Value::from("w".repeat(100_000));
        clean_value(&mut long);
        assert!(long.as_str().unwrap().len() <= LONGEST_FIELD + 3);
    }

    #[test]
    fn tokens_are_plain() {
        assert!(is_plain_token("blc_at_abc"));
        for bad in ["", "a b", "a\nb", "ä", &"x".repeat(600)] {
            assert!(!is_plain_token(bad), "{bad}");
        }
    }
}
