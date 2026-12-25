//! Places in a list that is sorted by time, the newest first.
//!
//! A cursor names the last row that was shown: its time, and an id for rows with the same time. New rows come before it
//! and old ones stay where they are, so paging neither loses nor repeats a row, however many arrive meanwhile.

use std::fmt;

use blance_common::Ms;

/// The place after which the next page begins. In an address it is `1798009200000~req_7Kq2mZ0aBcDeFgHi`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub at: Ms,
    pub tie: String,
}

impl Cursor {
    pub(crate) fn new(at: Ms, tie: impl Into<String>) -> Self {
        Self { at, tie: tie.into() }
    }

    /// Reads what [`Cursor`] writes. `None`: somebody changed the address.
    pub fn parse(text: &str) -> Option<Self> {
        let (at, tie) = text.split_once('~')?;
        let fits = (1..=200).contains(&tie.len()) && tie.chars().all(|c| c.is_ascii_graphic());
        let at = at.parse().ok().filter(|at: &i64| (0..1 << 53).contains(at))?;
        fits.then(|| Self::new(Ms::new(at), tie))
    }

    /// Whether a row comes after this place.
    pub(crate) fn is_before(&self, at: Ms, tie: &str) -> bool {
        (at, tie) < (self.at, self.tie.as_str())
    }
}

impl fmt::Display for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}~{}", self.at.get(), self.tie)
    }
}

/// Part of a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part<T> {
    pub rows: Vec<T>,
    /// Where the next part begins. `None`: this was the last one.
    pub next: Option<Cursor>,
}

impl<T> Part<T> {
    /// Makes a part from one row more than fits.
    pub(crate) fn cut(mut rows: Vec<T>, limit: usize, place: impl Fn(&T) -> Cursor) -> Self {
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next = if more { rows.last().map(place) } else { None };
        Self { rows, next }
    }
}

/// Rows of one page, at most: a page of a person has 25 to 200, the account API may ask for as many.
pub(crate) const MOST_ROWS: usize = 200;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_reads_back_and_a_changed_one_does_not() {
        let cursor = Cursor::new(Ms::new(1_798_009_200_000), "req_7Kq2mZ0aBcDeFgHi");
        assert_eq!(Cursor::parse(&cursor.to_string()), Some(cursor));
        for wrong in ["", "~", "1~", "x~y", "-5~y", "99999999999999999999~y", "1 ~y", "1~a b", "1798009200000"] {
            assert_eq!(Cursor::parse(wrong), None, "{wrong}");
        }
        assert_eq!(Cursor::parse(&format!("1~{}", "a".repeat(201))), None);
    }

    #[test]
    fn rows_with_the_same_time_are_in_the_order_of_their_ids() {
        let cursor = Cursor::new(Ms::new(5), "b");
        assert!(cursor.is_before(Ms::new(5), "a") && cursor.is_before(Ms::new(4), "z"));
        assert!(!cursor.is_before(Ms::new(5), "b") && !cursor.is_before(Ms::new(6), "a"));
    }

    #[test]
    fn a_part_has_a_next_one_only_when_a_row_is_left_over() {
        let cut = |n: i64| Part::cut((0..n).collect(), 3, |n| Cursor::new(Ms::new(*n), "x"));
        assert_eq!(cut(3), Part { rows: vec![0, 1, 2], next: None });
        assert_eq!(cut(4), Part { rows: vec![0, 1, 2], next: Some(Cursor::new(Ms::new(2), "x")) });
        assert_eq!(cut(0), Part { rows: Vec::new(), next: None });
    }
}
