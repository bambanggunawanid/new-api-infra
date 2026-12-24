use std::ops::Range;

use super::{Message, MessageId};

/// One place where the words were found: the message, and which one of its hits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub message: MessageId,
    pub nth: usize,
}

/// Every place where `words` stand in `text`, in bytes, without a difference between large and small letters.
pub fn find_all(text: &str, words: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = words.trim().chars().flat_map(char::to_lowercase).collect();
    let mut out = Vec::new();
    let Some(first) = needle.first().copied() else { return out };
    let mut from = 0;
    while let Some(rest) = text.get(from..) {
        let Some((at, c)) = rest.char_indices().find(|(_, c)| c.to_lowercase().next() == Some(first)) else { break };
        let start = from + at;
        match hit(&rest[at..], &needle) {
            Some(length) => {
                out.push(start..start + length);
                from = start + length;
            }
            None => from = start + c.len_utf8(),
        }
    }
    out
}

/// The bytes at the front of `text` that read like `needle`. Lower case can be longer than the letter it came from, so a
/// letter counts as a whole.
fn hit(text: &str, needle: &[char]) -> Option<usize> {
    let mut wanted = needle.iter();
    for (at, c) in text.char_indices() {
        for small in c.to_lowercase() {
            match wanted.next() {
                Some(w) if *w == small => {}
                // The needle ended inside this letter: it is part of the hit.
                None => break,
                _ => return None,
            }
        }
        if wanted.len() == 0 {
            return Some(at + c.len_utf8());
        }
    }
    None
}

/// All hits in the messages of one branch, in reading order.
pub(super) fn hits(path: &[&Message], words: &str) -> Vec<Hit> {
    path.iter()
        .flat_map(|m| (0..find_all(m.text(), words).len()).map(|nth| Hit { message: m.id.clone(), nth }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_words_in_any_case_and_keeps_byte_positions() {
        assert_eq!(find_all("Retry, retry, RETRY", "retry"), [0..5, 7..12, 14..19]);
        assert_eq!(find_all("aaaa", "aa"), [0..2, 2..4], "hits do not overlap");
        assert!(find_all("text", "  ").is_empty());
        // The Turkish capital İ becomes two characters in lower case.
        let text = "İstanbul dan";
        for range in find_all(text, "dan") {
            assert_eq!(&text[range], "dan");
        }
    }
}
