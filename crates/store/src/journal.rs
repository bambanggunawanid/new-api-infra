//! What was closed must stay closed, also after an older copy of the database was restored (35-security.md 10).
//!
//! A closure that closes something says so with [`Tx::closed`](crate::Tx::closed). After the commit, before anybody is
//! told, the hook given to [`Store::on_closed`](crate::Store::on_closed) receives it; the server appends it to a file
//! that no restore overwrites. After a restore the lines are read again.

use blance_common::Ms;
use serde::{Deserialize, Serialize};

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
