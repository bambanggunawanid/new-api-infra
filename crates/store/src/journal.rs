//! What was closed must stay closed, also after an older copy of the database was restored (35-security.md 10).
//!
//! A closure that closes something says so with [`Tx::closed`](crate::Tx::closed). The line is written into the table
//! `journal_lines` by the same transaction. After the commit, before anybody is told, the hook given to
//! [`Store::on_closed`](crate::Store::on_closed) receives it; the server appends it to a file that no restore overwrites,
//! and only then the row goes. A line that a dead server or a host command left behind is handed over by any server that
//! runs, within two seconds or at its start. So a line can arrive twice, which changes nothing, but it is never missing.
//! After a restore the lines are read again.

use blance_common::Ms;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::StoreError;

/// What happened. Reopening is not written down: after a restore the safe state wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosedKind {
    KeyDeleted,
    KeyPaused,
    KeyBlocked,
    AccountFrozen,
    AccountErased,
    OperatorOff,
    /// The id is the start of the code's hash.
    CodeOff,
    /// The id is `<scope>|<target>`.
    SwitchSet,
}

/// One line of the journal. It holds nothing personal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closed {
    pub at: Ms,
    pub kind: ClosedKind,
    pub id: String,
}

impl Closed {
    /// The line without its line break.
    pub fn line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// `None`: not a whole line, for example because the machine stopped while it was written.
    pub fn parse(line: &str) -> Option<Self> {
        serde_json::from_str(line).ok()
    }
}

/// What a hook for [`Store::on_closed`](crate::Store::on_closed) may return: nothing, or a result. With an error the
/// lines are handed over again a second later, and the operators are told.
pub trait Written {
    fn written(self) -> Result<(), String>;
}

impl Written for () {
    fn written(self) -> Result<(), String> {
        Ok(())
    }
}

impl<E: std::fmt::Display> Written for Result<(), E> {
    fn written(self) -> Result<(), String> {
        self.map_err(|error| error.to_string())
    }
}

/// Lines that are handed over at once, at most.
const PORTION: u32 = 500;

/// Puts a line into the table until the journal has it. Returns its row number.
pub(crate) fn write(c: &Connection, closed: &Closed) -> Result<i64, StoreError> {
    Ok(c.prepare_cached("INSERT INTO journal_lines (line) VALUES (?1)")?.insert([closed.line()])?)
}

/// The number of the newest line that is not in the journal yet. `None`: there is none.
pub(crate) fn newest(c: &Connection) -> Result<Option<i64>, StoreError> {
    Ok(c.prepare_cached("SELECT max(id) FROM journal_lines")?.query_row((), |r| r.get(0))?)
}

/// The oldest lines after row `after`, up to row `until`.
pub(crate) fn waiting(c: &Connection, after: i64, until: i64) -> Result<Vec<(i64, Closed)>, StoreError> {
    let sql = "SELECT id, line FROM journal_lines WHERE id > ?1 AND id <= ?2 ORDER BY id LIMIT ?3";
    let mut statement = c.prepare_cached(sql)?;
    let mut rows = statement.query((after, until, PORTION))?;
    let mut lines = Vec::new();
    while let Some(row) = rows.next()? {
        let (id, line): (i64, String) = (row.get(0)?, row.get(1)?);
        match Closed::parse(&line) {
            Some(closed) => lines.push((id, closed)),
            None => tracing::error!(line, "a line for the journal cannot be read here"),
        }
    }
    Ok(lines)
}

/// The journal has them.
pub(crate) fn remove(c: &Connection, rows: &[i64]) -> Result<(), StoreError> {
    let mut statement = c.prepare_cached("DELETE FROM journal_lines WHERE id = ?1")?;
    for row in rows {
        statement.execute([row])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_reads_back_and_a_torn_one_is_skipped() {
        let closed = Closed {
            at: Ms::parse("2026-12-23T07:00:00Z").unwrap(),
            kind: ClosedKind::KeyDeleted,
            id: "key_7Kq2mZ0aBcDeFgHi".to_owned(),
        };
        let line = closed.line();
        assert_eq!(line, r#"{"at":"2026-12-23T07:00:00.000Z","kind":"key_deleted","id":"key_7Kq2mZ0aBcDeFgHi"}"#);
        assert_eq!(Closed::parse(&line), Some(closed));
        assert_eq!(Closed::parse(&line[..40]), None);
    }
}
