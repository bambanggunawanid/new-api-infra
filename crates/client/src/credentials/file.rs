use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

use blance_common::Secret;
use serde::{Deserialize, Serialize};

use super::StoreError;
use crate::files::{Lock, read_at_most, write_private};

const LARGEST: u64 = 1024 * 1024;

/// `credentials.json`: entries where there is no keychain, and names of what the keychain holds, because it cannot list
/// that itself and says nothing while it is locked.
pub(super) struct CredentialFile<'a> {
    pub path: &'a Path,
    pub shown: &'a str,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Content {
    /// Account to entry.
    entries: BTreeMap<String, String>,
    /// Accounts of tool keys. Not secret.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    names: Vec<String>,
    /// Accounts whose entry is in the keychain. Not secret.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    in_keychain: BTreeSet<String>,
}

impl CredentialFile<'_> {
    pub fn entry(&self, account: &str) -> Result<Option<Secret<String>>, StoreError> {
        Ok(self.read()?.entries.remove(account).map(Secret::new))
    }

    /// Keeps an entry here, because the keychain did not take it. Two programs can do this at the same time.
    pub fn keep(&self, account: &str, entry: &Secret<String>) -> Result<(), StoreError> {
        self.edit(|content| {
            content.entries.insert(account.to_owned(), entry.expose().clone()).as_ref() != Some(entry.expose())
        })
    }

    /// The keychain has the newest entry now: none may stay here.
    pub fn moved_to_keychain(&self, account: &str) -> Result<(), StoreError> {
        self.edit(|content| {
            let had = content.entries.remove(account).is_some();
            content.in_keychain.insert(account.to_owned()) || had
        })
    }

    /// Removes an entry. `also_keychain`: the keychain has none any more either.
    pub fn remove(&self, account: &str, also_keychain: bool) -> Result<(), StoreError> {
        if !self.path.exists() {
            return Ok(());
        }
        self.edit(|content| {
            let had = content.entries.remove(account).is_some();
            (also_keychain && content.in_keychain.remove(account)) || had
        })
    }

    /// Whether the keychain was given an entry that nobody has removed since.
    pub fn is_in_keychain(&self, account: &str) -> Result<bool, StoreError> {
        Ok(self.read()?.in_keychain.contains(account))
    }

    pub fn remembered(&self) -> Result<Vec<String>, StoreError> {
        Ok(self.read()?.names)
    }

    pub fn remember(&self, account: &str, keep: bool) -> Result<(), StoreError> {
        self.edit(|content| {
            let had = content.names.iter().any(|n| n == account);
            content.names.retain(|n| n != account);
            if keep {
                content.names.push(account.to_owned());
            }
            had != keep
        })
    }

    fn edit(&self, change: impl FnOnce(&mut Content) -> bool) -> Result<(), StoreError> {
        let _lock = Lock::take(&self.path.with_file_name("credentials.lock")).map_err(|e| self.trouble(&e))?;
        let mut content = self.read()?;
        if !change(&mut content) {
            return Ok(());
        }
        let text = serde_json::to_vec_pretty(&content).map(Secret::new).map_err(|_| StoreError::Damaged)?;
        write_private(self.path, text.expose()).map_err(|e| self.trouble(&e))
    }

    fn read(&self) -> Result<Content, StoreError> {
        let Some(raw) = read_at_most(self.path, LARGEST).map_err(|e| self.trouble(&e))? else {
            return Ok(Content::default());
        };
        self.close_to_others();
        let raw = Secret::new(raw);
        serde_json::from_slice(raw.expose()).map_err(|_| StoreError::File {
            path: self.shown.to_owned(),
            why: "it is damaged. Delete it and sign in again".to_owned(),
        })
    }

    /// Somebody may have copied the file with wider rights. It holds a sign-in, so they are taken back at once.
    #[cfg(unix)]
    fn close_to_others(&self) {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(self.path)
            && meta.permissions().mode() & 0o077 != 0
        {
            let _ = std::fs::set_permissions(self.path, std::fs::Permissions::from_mode(0o600));
        }
    }

    #[cfg(not(unix))]
    fn close_to_others(&self) {
        let _ = self.path;
    }

    fn trouble(&self, error: &io::Error) -> StoreError {
        StoreError::File { path: self.shown.to_owned(), why: crate::one_line(&error.to_string()) }
    }
}
