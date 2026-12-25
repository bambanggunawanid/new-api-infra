//! The half beside a form: what the form changes, as courses of large tiles with words on them. What stays is laid, what
//! stops or is still to come is bare.

use blance_common::{Id, Key};
use blance_money::text::plural;
use blance_store::StoreError;
use blance_views::{KeyFilter, KeyRow};
use serde::Serialize;

use crate::base::Console;

/// Keys that get a course of their own. More are counted.
const SHOWN: usize = 3;

/// One course: `account.half(courses)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Course {
    pub tile: Pattern,
    /// `laid`, `now` or `bare`
    pub how: &'static str,
    pub words: String,
    pub note: &'static str,
}

/// The pattern of a key, or gold for money.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub(super) enum Pattern {
    Key(u32),
    Named(&'static str),
}

impl Course {
    pub fn new(tile: Pattern, how: &'static str, words: impl Into<String>, note: &'static str) -> Self {
        Self { tile, how, words: words.into(), note }
    }
}

/// Every key of an account that is not deleted, whoever made it.
pub(super) async fn keys(who: &Console) -> Result<Vec<KeyRow>, StoreError> {
    let customer = who.customer().clone();
    let read = who.web().store.read(move |c| {
        let filter = KeyFilter { per_page: 1_000, ..KeyFilter::default() };
        Ok::<_, StoreError>(blance_views::keys(c, &customer, &filter)?.rows)
    });
    read.await
}

/// Those that take requests now.
pub(super) async fn working_keys(who: &Console) -> Result<Vec<KeyRow>, StoreError> {
    Ok(keys(who).await?.into_iter().filter(KeyRow::works).collect())
}

/// The first keys one by one and the rest as a number, all with the same fate, in words for one and for more.
pub(super) fn of_keys(keys: &[KeyRow], how: &'static str, (note, notes): (&'static str, &'static str)) -> Vec<Course> {
    // One more fits instead of "and 1 more key".
    let shown = if keys.len() <= SHOWN + 1 { keys.len() } else { SHOWN };
    let mut out: Vec<Course> = keys
        .iter()
        .take(shown)
        .map(|row| Course::new(Pattern::Key(row.key.tile), how, row.key.name.clone(), note))
        .collect();
    if let Some(next) = keys.get(shown) {
        let more = plural((keys.len() - shown) as u64, "more key", "more keys");
        out.push(Course::new(
            Pattern::Key(next.key.tile),
            how,
            format!("and {more}"),
            if keys.len() - shown == 1 { note } else { notes },
        ));
    }
    out
}

/// The pattern of a key that a question is about. A key that is gone has none.
pub(super) async fn pattern_of(who: &Console, key: Option<Id<Key>>) -> Result<Option<u32>, StoreError> {
    let Some(key) = key else { return Ok(None) };
    Ok(keys(who).await?.into_iter().find(|row| row.key.id == key).map(|row| row.key.tile))
}
