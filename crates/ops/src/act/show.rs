//! What a page says about a thing, with the way it is written.

use blance_common::Ms;
use blance_money::{Micros, text};
use serde::Serialize;

/// A value of a fact. The template writes amounts and times as everywhere else.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "is", content = "of")]
pub(crate) enum Show {
    Text(String),
    /// An id, an address, a key: in the type of code.
    Code(String),
    Rupiah(Micros),
    /// Whole rupiah for a million tokens.
    Rate(i64),
    At(Ms),
    Link(String, String),
}

impl From<&str> for Show {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for Show {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<Micros> for Show {
    fn from(amount: Micros) -> Self {
        Self::Rupiah(amount)
    }
}

impl From<Ms> for Show {
    fn from(at: Ms) -> Self {
        Self::At(at)
    }
}

impl Show {
    /// A number with its dots, or a word when there is none.
    pub fn count(number: Option<u64>, without: &str) -> Self {
        Self::Text(number.map_or_else(|| without.to_owned(), text::count))
    }
}

/// One line of a list of facts.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Fact {
    pub name: String,
    pub value: Show,
    /// What it becomes.
    pub then: Option<Show>,
}

impl Fact {
    pub fn new(name: &str, value: impl Into<Show>) -> Self {
        Self { name: name.to_owned(), value: value.into(), then: None }
    }

    pub fn change(name: &str, before: impl Into<Show>, after: impl Into<Show>) -> Self {
        Self { then: Some(after.into()), ..Self::new(name, before) }
    }
}

/// `Rp 50.000`, which never breaks.
pub(crate) fn rp(amount: Micros) -> String {
    text::no_break(&text::rupiah(amount))
}
