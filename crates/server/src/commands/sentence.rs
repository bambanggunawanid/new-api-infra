//! What a command says when it fails: once, in words for the person at the machine.

use blance_store::StoreError;
use rusqlite::ErrorCode;

/// The reason as one text. Errors often repeat what stands in the one below them; only what is new is added.
pub(super) fn of(error: &anyhow::Error) -> String {
    let store = error.chain().find_map(|cause| cause.downcast_ref::<StoreError>());
    if let Some(what) = store.and_then(plain) {
        return what.to_owned();
    }
    let mut said = String::new();
    // The code of SQLite below its own words says nothing new.
    for cause in error.chain().filter(|cause| !cause.is::<rusqlite::ffi::Error>()) {
        let text = cause.to_string();
        if said.contains(text.trim_end_matches('.')) {
            continue;
        }
        if !said.is_empty() {
            said.truncate(said.trim_end_matches(['.', ':']).len());
            said.push_str(": ");
        }
        said.push_str(&text);
    }
    said
}

/// What to do about the troubles that a machine has. `None`: the error speaks for itself.
fn plain(error: &StoreError) -> Option<&'static str> {
    let code = match error {
        StoreError::Busy => {
            return Some("Somebody else has been writing into the database for more than five seconds. Try it again.");
        }
        StoreError::Sqlite(error) => error.sqlite_error_code()?,
        _ => return None,
    };
    Some(match code {
        ErrorCode::DiskFull => "There is no room left on the disk. Make room, then do it again.",
        ErrorCode::ReadOnly | ErrorCode::PermissionDenied | ErrorCode::CannotOpen => {
            "The database cannot be opened or written. Look at the rights of the data folder, and whether the disk is \
             read-only."
        }
        ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => {
            "The database file is damaged. Run `blance-server doctor`. If it says the same, bring back the last good backup."
        }
        ErrorCode::SystemIoFailure => {
            "The disk did not take or give what the database asked for. Look whether it is full or broken."
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use anyhow::Context as _;
    use blance_accounts::OpsError;
    use rusqlite::ffi;

    use super::*;

    fn sqlite(code: i32, text: &str) -> StoreError {
        rusqlite::Error::SqliteFailure(ffi::Error::new(code), Some(text.to_owned())).into()
    }

    #[test]
    fn a_reason_is_said_once_and_in_plain_words() {
        let full = sqlite(ffi::SQLITE_FULL, "database or disk is full");
        let through = anyhow::Error::from(OpsError::Store(full.clone()));
        for error in [through, Err::<(), _>(full).context("The database did not close").unwrap_err()] {
            assert_eq!(of(&error), "There is no room left on the disk. Make room, then do it again.");
        }
        let odd = Err::<(), _>(OpsError::Store(sqlite(ffi::SQLITE_ERROR, "no such table: t")));
        assert_eq!(
            of(&odd.context("It was not done.").unwrap_err()),
            "It was not done: The database could not do this. The log says why: the database failed: no such table: t"
        );
        let settings = anyhow::anyhow!("One setting is wrong.\n  TZ: is set twice");
        assert_eq!(of(&settings), "One setting is wrong.\n  TZ: is set twice");
    }
}
