use std::path::PathBuf;
use std::time::SystemTime;

use regex::bytes::{Regex, RegexBuilder};

use super::folder::{in_parts, read_file};
use super::line::parse;
use super::{Conversation, History, HistoryError};
use crate::text::one_line;

/// Characters shown on each side of a hit.
const AROUND: usize = 40;
const LONGEST_WORDS: usize = 200;

/// A message with the words that were looked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub conversation: String,
    pub title: String,
    /// `None`: the words stand in the title.
    pub message: Option<String>,
    /// The words with a little of the text around them, as one safe line.
    pub around: String,
}

impl History {
    /// Looks for words in all titles, questions and answers, without a difference between large and small letters. The
    /// conversation that was changed last comes first; each message counts once.
    ///
    /// # Errors
    /// The folder cannot be read.
    pub fn search(&self, words: &str, most: usize) -> Result<Vec<Hit>, HistoryError> {
        let words = words.trim();
        if words.is_empty() || words.len() > LONGEST_WORDS {
            return Ok(Vec::new());
        }
        let pattern = |text: &str| {
            RegexBuilder::new(&regex::escape(text)).case_insensitive(true).build().map_err(std::io::Error::other)
        };
        let plain = pattern(words)?;
        // The raw file is searched first, in the way the words are written in JSON. Few files are left to be read.
        let encoded = serde_json::to_string(words).map_err(std::io::Error::other)?;
        let raw_words = pattern(encoded.trim_matches('"').trim_end_matches('\\'))?;
        let files = self.files()?;
        let look = |part: &[(String, PathBuf, SystemTime)]| {
            let mut hits = Vec::new();
            for (id, path, _) in part {
                if hits.len() >= most {
                    break;
                }
                if let Ok(raw) = read_file(path, id)
                    && raw_words.is_match(&raw)
                {
                    hits_in(&Conversation::build(id, &parse(&raw, false)), &plain, &mut hits);
                }
            }
            hits
        };
        let mut hits = in_parts(&files, look);
        hits.truncate(most);
        Ok(hits)
    }
}

fn hits_in(all: &Conversation, words: &Regex, hits: &mut Vec<Hit>) {
    let title = &all.meta.title;
    let texts = std::iter::once((None, title)).chain(all.messages.iter().map(|m| (Some(&m.id), &m.text)));
    for (message, text) in texts {
        if let Some(found) = words.find(text.as_bytes()) {
            hits.push(Hit {
                conversation: all.id.clone(),
                title: title.clone(),
                message: message.cloned(),
                around: around(text, found.range()),
            });
        }
    }
}

fn around(text: &str, hit: std::ops::Range<usize>) -> String {
    let (before, rest) = text.split_at(hit.start);
    let after = &rest[hit.len()..];
    let from = before.char_indices().rev().nth(AROUND - 1).map_or(0, |(at, _)| at);
    let to = after.char_indices().nth(AROUND).map_or(after.len(), |(at, _)| at);
    let start = if from > 0 { "…" } else { "" };
    let end = if to < after.len() { "…" } else { "" };
    format!("{start}{}{end}", one_line(&text[from..hit.end + to]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_is_shown_with_its_surroundings() {
        assert_eq!(around("satu dua tiga", 5..8), "satu dua tiga");
        let long = format!("{} dua\n{}", "é".repeat(100), "🙂".repeat(100));
        let at = long.find("dua").unwrap();
        let shown = around(&long, at..at + 3);
        assert!(shown.starts_with("…é") && shown.ends_with("🙂…") && shown.contains(" dua "), "{shown}");
    }
}
