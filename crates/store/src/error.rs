use std::sync::Arc;

use blance_vault::VaultError;
use rusqlite::ErrorCode;

/// Why the database could not do something.
///
/// It can be cloned, because a failed commit is reported to everybody whose work was in it. Its text is for the log and
/// for host commands; a page or an API answer never shows it.
#[derive(Clone, Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the database failed: {0}")]
    Sqlite(#[source] Arc<rusqlite::Error>),
    /// Somebody else held the write lock for more than five seconds.
    #[error("the database is busy")]
    Busy,
    /// The store was closed, or is closing and takes nothing new.
    #[error("the database is closed")]
    Closed,
    /// The closure panicked. It was rolled back and changed nothing.
    #[error("a database operation ended unexpectedly")]
    Panicked,
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error("{0} was not found")]
    NotFound(&'static str),
    /// The caller asked for something that must not be, for example a cap of 0. Nothing was changed.
    #[error("refused: {0}")]
    Refused(&'static str),
    /// A row holds something that this version cannot read.
    #[error("unreadable value in {0}")]
    Unreadable(String),
    #[error("This database needs version {needs} or newer. Nothing was changed.")]
    TooOld { needs: String },
    #[error("This database must be upgraded first: run `blance-server migrate`. Nothing was changed.")]
    NotUpgraded,
    #[error("There is no database at {0}.")]
    Missing(String),
    /// Settlements that could not be stored before the store had to close. Each one is in the log with its numbers.
    #[error("{0} settlements could not be stored")]
    Unsettled(usize),
    #[error("{0}")]
    Io(String),
}

impl StoreError {
    /// Whether a UNIQUE rule refused the change, for example a user name that is taken. `column` is `table.column`.
    pub fn is_duplicate(&self, column: &str) -> bool {
        self.constraint().is_some_and(|text| {
            text.strip_prefix("UNIQUE constraint failed: ").is_some_and(|names| names.split(", ").any(|n| n == column))
        })
    }

    /// The database's own words when one of its rules refused the change.
    pub fn constraint(&self) -> Option<&str> {
        match self {
            Self::Sqlite(error) => match error.as_ref() {
                rusqlite::Error::SqliteFailure(failure, text) if failure.code == ErrorCode::ConstraintViolation => {
                    Some(text.as_deref().unwrap_or("a rule of the database"))
                }
                _ => None,
            },
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::Busy,
            _ => Self::Sqlite(Arc::new(error)),
        }
    }
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}
