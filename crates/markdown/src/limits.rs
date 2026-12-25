//! What the parser is spared. A few inputs cost it far more time or memory than their length; no honest text needs them.

use std::borrow::Cow;

use pulldown_cmark::Options;

/// A table with more columns stays text: no screen shows it, and the parser fills up short rows with empty cells.
const MAX_COLUMNS: usize = 40;
/// One line opens at most this many quotes and lists. The parser walks through all open ones for every line after it.
/// It is far above the depth of the tree, so nothing that would be shown is lost.
const MAX_MARKERS: usize = 100;

/// Which parts of Markdown are read in this text.
pub(crate) fn options(text: &str) -> Options {
    let plain = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    if text.lines().any(is_wide_delimiter_row) { plain } else { plain | Options::ENABLE_TABLES }
}

/// Whether this could be the row under the header of a table with too many columns.
fn is_wide_delimiter_row(line: &str) -> bool {
    line.len() > MAX_COLUMNS
        && line
            .bytes()
            .all(|b| matches!(b, b'|' | b':' | b'-' | b' ' | b'\t' | b'>' | b'*' | b'+' | b'.' | b')' | b'0'..=b'9'))
        && line.bytes().filter(|b| *b == b'|').count() > MAX_COLUMNS
}

/// The text without the signs for quotes and lists that a line has beyond the limit.
pub(crate) fn shallow(text: &str) -> Cow<'_, str> {
    if !text.lines().any(|line| line.len() > MAX_MARKERS && surplus(line).is_some()) {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (from, to) = surplus(line).unwrap_or_default();
        out.push_str(&line[..from]);
        out.push_str(&line[to..]);
    }
    out.into()
}

/// The part of a line with the signs beyond the limit.
fn surplus(line: &str) -> Option<(usize, usize)> {
    let mut end = 0;
    let mut count = 0;
    let mut from = None;
    loop {
        let rest = line[end..].trim_start_matches([' ', '\t']);
        let Some(length) = marker_length(rest) else { return from.map(|from| (from, end)) };
        if count == MAX_MARKERS {
            from = Some(end);
        }
        count += 1;
        end = line.len() - rest.len() + length;
    }
}

/// The length of the sign for a quote or a list item that this text begins with.
fn marker_length(rest: &str) -> Option<usize> {
    if rest.starts_with('>') { Some(1) } else { item_length(rest) }
}

/// The length of the sign for a list item that this text begins with.
pub(crate) fn item_length(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let length = match bytes.first()? {
        b'-' | b'+' | b'*' => 1,
        _ => match bytes.iter().take_while(|b| b.is_ascii_digit()).count() {
            n @ 1..=9 if matches!(bytes.get(n), Some(b'.' | b')')) => n + 1,
            _ => return None,
        },
    };
    matches!(bytes.get(length), None | Some(b' ' | b'\t' | b'\n')).then_some(length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_surplus_goes() {
        let text = format!("a\n{}x > y\n", "> ".repeat(100));
        assert_eq!(shallow(&text), text);
        assert_eq!(shallow(&format!("a\n{}x > y\n- b", "> ".repeat(5000))), format!("{text}- b"));
        assert_eq!(shallow(&"1. ".repeat(500)).trim_end(), "1. ".repeat(100).trim_end());
    }
}
