//! Amounts, widths and cuts.

use blance_money::{Micros, text};
use blance_shapes::CapPeriod;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// In a terminal people search and copy, so amounts have ordinary spaces.
fn spaces(text: &str) -> String {
    text.replace('\u{a0}', " ")
}

/// `Rp 162.500`
pub fn rp(amount: Micros) -> String {
    spaces(&text::rupiah(amount))
}

/// `Rp 41,20`, for one request.
pub fn rp_exact(amount: Micros) -> String {
    spaces(&text::rupiah_exact(amount))
}

/// A price for a million tokens.
pub fn rate(rupiah: i64) -> String {
    spaces(&text::rate(rupiah))
}

pub fn count(number: u64) -> String {
    text::count(number)
}

pub fn plural(number: u64, one: &str, many: &str) -> String {
    spaces(&text::plural(number, one, many))
}

pub fn duration(millis: i64) -> String {
    spaces(&text::duration(millis))
}

pub fn seconds(millis: i64) -> String {
    spaces(&text::seconds(millis))
}

/// `Rp 50.000 per month`
pub fn cap(amount: Micros, period: CapPeriod) -> String {
    format!("{} {}", rp(amount), period_words(period))
}

pub const fn period_words(period: CapPeriod) -> &'static str {
    match period {
        CapPeriod::Total => "in total",
        CapPeriod::Day => "per day",
        CapPeriod::Week => "per week",
        CapPeriod::Month => "per month",
    }
}

/// Columns that a text takes.
pub fn width(text: &str) -> usize {
    text.width()
}

/// Cuts at `most` columns and shows with `…` that something is missing.
pub fn cut(text: &str, most: usize) -> String {
    if width(text) <= most {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for piece in text.graphemes(true) {
        let wide = piece.width();
        if used + wide + 1 > most {
            break;
        }
        used += wide;
        out.push_str(piece);
    }
    if most > 0 {
        out.truncate(out.trim_end().len());
        out.push('…');
    }
    out
}

/// Fills up with spaces to a width.
pub fn fill(text: &str, to: usize, right: bool) -> String {
    let missing = " ".repeat(to.saturating_sub(width(text)));
    if right { missing + text } else { text.to_owned() + &missing }
}

/// The pieces between which a line may end. An amount such as `< Rp 1` is one piece.
fn pieces(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut open = false;
    for word in text.split(' ') {
        match out.last_mut().filter(|_| open) {
            Some(amount) => {
                amount.push(' ');
                amount.push_str(word);
            }
            None => out.push(word.to_owned()),
        }
        open = matches!(word, "Rp" | "<" | "+" | "−");
    }
    out
}

/// Breaks a sentence at spaces. A word that is longer than a line stays whole, because it is an address or a command.
pub fn wrap(text: &str, most: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    for part in text.lines() {
        let mut line = String::new();
        for word in pieces(part) {
            if !line.is_empty() && width(&line) + 1 + width(&word) > most {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        lines.push(line);
    }
    lines
}

/// Words of an answer, for "after 212 words".
pub fn words(text: &str) -> u64 {
    text.split_whitespace().count() as u64
}

/// The most similar name, when it is similar enough to be meant.
pub fn meant<'a>(typed: &str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let typed = typed.to_lowercase();
    let near = names.into_iter().map(|name| (steps(&typed, &name.to_lowercase()), name));
    let (steps, name) = near.min_by_key(|(steps, _)| *steps)?;
    (steps <= (typed.chars().count() / 4).clamp(1, 4)).then_some(name)
}

/// How many letters have to be changed, added or left out.
fn steps(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().take(100).collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (at, letter) in a.chars().take(100).enumerate() {
        let mut before = std::mem::replace(&mut row[0], at + 1);
        for (place, other) in b.iter().enumerate() {
            let changed = before + usize::from(letter != *other);
            before = row[place + 1];
            row[place + 1] = changed.min(before + 1).min(row[place] + 1);
        }
    }
    row.last().copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn amounts_have_ordinary_spaces() {
        assert_eq!(rp(Micros::rupiah(202_268)), "Rp 202.268");
        assert_eq!(rp_exact(Micros::new(41_200_000)), "Rp 41,20");
        assert_eq!(cap(Micros::rupiah(50_000), CapPeriod::Month), "Rp 50.000 per month");
    }

    #[test]
    fn a_typing_error_is_recognised() {
        let names = ["claude-sonnet-5-6", "claude-opus-5-6", "claude-haiku-4-5"];
        assert_eq!(meant("claude-sonet-5-6", names), Some("claude-sonnet-5-6"));
        assert_eq!(meant("Claude-Opus-5.6", names), Some("claude-opus-5-6"));
        assert_eq!(meant("gemini", names), None);
        assert_eq!(meant("x", ["y"]), Some("y"));
    }

    #[test]
    fn sentences_break_at_spaces() {
        assert_eq!(wrap("one two three", 8), ["one two", "three"]);
        assert_eq!(wrap("a month, Rp 49.919 left", 12), ["a month,", "Rp 49.919", "left"], "an amount stays whole");
        assert_eq!(wrap("", 8), [""], "an empty line is a line");
        assert_eq!(wrap("a https://example.com/long/address b", 10), ["a", "https://example.com/long/address", "b"]);
    }

    proptest! {
        #[test]
        fn a_cut_text_fits(text in "\\PC{0,40}", most in 0_usize..30) {
            prop_assert!(width(&cut(&text, most)) <= most);
        }
    }
}
