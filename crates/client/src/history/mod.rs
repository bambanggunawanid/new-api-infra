//! Conversations on the customer's own computer: one JSON Lines file for each, shared by the command line and the desktop
//! app. Nothing here talks to a server.
//!
//! A file only grows. Its last line can be cut by a crash, and only that line is lost. A program that writes holds the
//! lock of the conversation; reading needs none. Line types that this version does not know are kept.
//!
//! All calls read or write files at once. Do not make them on an async thread.

mod blobs;
mod conversation;
mod export;
mod folder;
mod line;
mod search;
mod writer;

pub use blobs::FileRef;
pub use conversation::{Conversation, End, Message, OpenAnswer, ReadOnly, Said, stop};
pub use export::{export_all, from_json, to_json, to_markdown};
pub use folder::{Head, History};
pub use line::{Line, Meta};
pub use search::Hit;
pub use writer::{Ask, NewQuestion, Writer};

use crate::text::{one_line, short_line};

/// Why a conversation cannot be read or written.
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("There is no conversation {0}.")]
    Missing(String),
    #[error("More than one conversation begins with {0}.")]
    Ambiguous(String),
    #[error("Another program is writing in this conversation. Try again when its answer is finished.")]
    Busy,
    #[error("{0}")]
    ReadOnly(ReadOnly),
    #[error("This conversation is too large. Begin a new one.")]
    TooLarge,
    #[error("This is not a conversation that was exported here.")]
    NotAnExport,
    #[error("The conversations cannot be used: {0}.")]
    Files(String),
}

impl From<std::io::Error> for HistoryError {
    fn from(error: std::io::Error) -> Self {
        Self::Files(one_line(&error.to_string()))
    }
}

/// A title from the first question: its beginning, up to a word's end.
pub fn title_from(question: &str) -> String {
    let line = question.lines().map(one_line).find(|line| !line.is_empty()).unwrap_or_default();
    const LONGEST: usize = 60;
    if line.chars().count() <= LONGEST {
        return if line.is_empty() { "New conversation".to_owned() } else { line };
    }
    let cut: String = line.chars().take(LONGEST - 1).collect();
    let at_word = cut.rfind(' ').filter(|at| *at > LONGEST / 2).map_or(cut.as_str(), |at| &cut[..at]);
    format!("{}…", at_word.trim_end_matches([' ', ',', '.', ':', ';']))
}

/// An id that can be a file name on every system.
fn is_id(text: &str) -> bool {
    (1..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// A title as people may type it: one line of a sensible length.
fn safe_title(text: &str) -> String {
    short_line(text, 200)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_the_beginning_of_the_question() {
        assert_eq!(title_from("\n  Cara hemat?\nBaris dua"), "Cara hemat?");
        assert_eq!(title_from(" \n "), "New conversation");
        let long = "Please explain how the borrow checker decides, when two references overlap in a loop";
        assert_eq!(title_from(long), "Please explain how the borrow checker decides, when two…");
        assert_eq!(title_from(&"x".repeat(100)).chars().count(), 60);
        assert_eq!(title_from("\u{1b}]0;evil\u{7}hello"), "hello");
    }

    #[test]
    fn an_id_cannot_leave_the_folder() {
        assert!(is_id("20261223-k3f9qz") && is_id("cAb_1"));
        for bad in ["", "../x", "a/b", "a.b", "a b", "a\0", &"x".repeat(65)] {
            assert!(!is_id(bad), "{bad}");
        }
    }
}
