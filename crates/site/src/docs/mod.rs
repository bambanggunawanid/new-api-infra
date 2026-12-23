//! The documentation: twenty pages of Markdown with tabs of code, prices and errors of this very server, and a search.

mod book;
mod code;
mod files;
mod pages;
mod search;
mod tables;

pub(crate) use book::{Book, changes, drafts, withheld};
pub(crate) use code::diff;
pub(crate) use pages::{index, old_address, page, search};
pub(crate) use tables::Change;
