//! Where a sign-in is kept: in the system's keychain, or in a file that only its owner can read.
//!
//! Every entry belongs to one server address. Each program has its own, because each is a device with its own cap.

mod file;
mod keychain;

use std::path::PathBuf;

use blance_common::{Dev, Id, Key, Ms, Origin, Secret};
use serde::{Deserialize, Serialize};

pub use keychain::{Keychain, KeychainError, SystemKeychain};

use crate::places::Places;
use crate::site::trusted_api;
use crate::text::is_plain_token;
use crate::{Error, Program, Site};

/// What signing in gives to a program.
#[derive(Clone, Debug)]
pub struct Credential {
    /// The address it belongs to. It is never sent anywhere else.
    pub site: Origin,
    /// Where model requests go, as the site said at sign-in.
    pub api: Origin,
    /// Opens account data. `None`: only a key was stored, with `--with-key`.
    pub token: Option<Secret<String>>,
    /// Pays for model requests, within its cap.
    pub key: Secret<String>,
    pub device: Option<Id<Dev>>,
    pub key_id: Option<Id<Key>>,
    pub since: Ms,
}

impl Credential {
    /// Compares with what the site says today (35-security.md 12).
    ///
    /// # Errors
    /// [`Error::ApiMoved`]: the address for model requests is another one. That needs a new sign-in, not a new target.
    pub fn check(&self, site: &Site) -> Result<(), Error> {
        if self.site == site.origin && self.api == site.api {
            Ok(())
        } else {
            Err(Error::ApiMoved(self.site.authority()))
        }
    }
}

/// A key that was made for a coding tool.
#[derive(Clone, Debug)]
pub struct ToolKey {
    pub key: Secret<String>,
    pub key_id: Option<Id<Key>>,
}

/// Where something was stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    Keychain,
    /// This path, because there is no keychain that works.
    File(String),
}

impl Kept {
    /// The sentence for the customer.
    pub fn sentence(&self) -> String {
        match self {
            Self::Keychain => "Stored in the system keychain.".to_owned(),
            Self::File(path) => format!("No system keychain here. Stored in {path}, readable only by you."),
        }
    }
}

/// Why something could not be stored or read.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{path} cannot be used: {why}.")]
    File { path: String, why: String },
    #[error("The stored sign-in is damaged. Sign in again with `blance login`.")]
    Damaged,
    /// What is asked for lies in the keychain, and the keychain does not answer.
    #[error("The system keychain is locked. Unlock it and try again.")]
    Locked,
    #[error("A name for a key may have letters, digits, - and _, 40 at most.")]
    WrongName,
}

/// All that one program has stored. Calls can wait for the system's keychain, which may ask the customer for a password:
/// do not make them on an async thread.
pub struct Credentials {
    program: Program,
    keychain: Box<dyn Keychain>,
    path: PathBuf,
    shown: String,
}

/// The form in the keychain and in the file.
#[derive(Serialize, Deserialize)]
struct Entry {
    v: u8,
    site: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    access: Option<String>,
    key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<Ms>,
}

impl Credentials {
    pub fn new(places: &Places, program: Program, keychain: Box<dyn Keychain>) -> Self {
        let path = places.config.join("credentials.json");
        let shown = places.short(&path);
        Self { program, keychain, path, shown }
    }

    /// With the keychain of this system.
    pub fn of_the_system(places: &Places, program: Program) -> Self {
        Self::new(places, program, Box::new(SystemKeychain))
    }

    /// Stores a sign-in and replaces an older one for the same site.
    ///
    /// # Errors
    /// Neither the keychain nor the file can be written.
    pub fn save(&self, credential: &Credential) -> Result<Kept, StoreError> {
        let entry = Entry {
            v: 1,
            site: credential.site.to_string(),
            api: Some(credential.api.to_string()),
            access: credential.token.as_ref().map(|t| t.expose().clone()),
            key: credential.key.expose().clone(),
            device: credential.device.map(|d| d.to_string()),
            key_id: credential.key_id.map(|k| k.to_string()),
            at: Some(credential.since),
        };
        self.put(&self.account(&credential.site), &entry)
    }

    /// The sign-in for a site.
    ///
    /// # Errors
    /// What is stored cannot be read or belongs to another site. [`StoreError::Locked`] does not mean "not signed in".
    pub fn load(&self, site: &Origin) -> Result<Option<Credential>, StoreError> {
        let Some(entry) = self.take(&self.account(site), site)? else { return Ok(None) };
        let api = entry.api.as_deref().and_then(|api| trusted_api(site, api).ok()).ok_or(StoreError::Damaged)?;
        Ok(Some(Credential {
            site: site.clone(),
            api,
            token: entry.access.map(Secret::new),
            key: Secret::new(entry.key),
            device: entry.device.and_then(|d| d.parse().ok()),
            key_id: entry.key_id.and_then(|k| k.parse().ok()),
            since: entry.at.unwrap_or_default(),
        }))
    }

    /// Stores the key of a coding tool under a name, for `blance token NAME`.
    ///
    /// # Errors
    /// The name is wrong, or nothing can be written.
    pub fn save_tool(&self, site: &Origin, name: &str, tool: &ToolKey) -> Result<Kept, StoreError> {
        let entry = Entry {
            v: 1,
            site: site.to_string(),
            api: None,
            access: None,
            key: tool.key.expose().clone(),
            device: None,
            key_id: tool.key_id.map(|k| k.to_string()),
            at: None,
        };
        let account = self.tool_account(site, name)?;
        let kept = self.put(&account, &entry)?;
        self.file().remember(&account, true)?;
        Ok(kept)
    }

    /// The key of a coding tool.
    ///
    /// # Errors
    /// As [`Credentials::load`].
    pub fn tool(&self, site: &Origin, name: &str) -> Result<Option<ToolKey>, StoreError> {
        let entry = self.take(&self.tool_account(site, name)?, site)?;
        Ok(entry.map(|e| ToolKey { key: Secret::new(e.key), key_id: e.key_id.and_then(|k| k.parse().ok()) }))
    }

    /// The names of the tools that have a key for this site.
    ///
    /// # Errors
    /// The file with the names cannot be read.
    pub fn tools(&self, site: &Origin) -> Result<Vec<String>, StoreError> {
        let end = format!("@{}", site.authority());
        let names = self.file().remembered()?;
        let mine = names.iter().filter_map(|n| n.strip_suffix(&end)?.strip_prefix(self.tool_prefix()));
        Ok(mine.map(str::to_owned).collect())
    }

    /// Forgets the key of a tool.
    ///
    /// # Errors
    /// The file cannot be written, or [`StoreError::Locked`]: the key is still in the keychain.
    pub fn forget_tool(&self, site: &Origin, name: &str) -> Result<(), StoreError> {
        let account = self.tool_account(site, name)?;
        self.remove(&account)?;
        self.file().remember(&account, false)
    }

    /// Forgets the sign-in for a site and the keys of its tools, which the server stops together with it. Ending the
    /// sign-in on the server is [`crate::signin::sign_out`].
    ///
    /// # Errors
    /// The file cannot be written, or [`StoreError::Locked`]: the sign-in is still in the keychain.
    pub fn forget(&self, site: &Origin) -> Result<(), StoreError> {
        for tool in self.tools(site)? {
            self.forget_tool(site, &tool)?;
        }
        self.remove(&self.account(site))
    }

    fn account(&self, site: &Origin) -> String {
        format!("{}@{}", self.program.short(), site.authority())
    }

    /// Each program has its own keys: signing out of one must not take away those of the other.
    const fn tool_prefix(&self) -> &'static str {
        match self.program {
            Program::Desktop => "desktop-tool-",
            Program::Cli | Program::Bot => "tool-",
        }
    }

    fn tool_account(&self, site: &Origin, name: &str) -> Result<String, StoreError> {
        let good = !name.is_empty()
            && name.len() <= 40
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if good { Ok(format!("{}{name}@{}", self.tool_prefix(), site.authority())) } else { Err(StoreError::WrongName) }
    }

    fn file(&self) -> file::CredentialFile<'_> {
        file::CredentialFile { path: &self.path, shown: &self.shown }
    }

    fn put(&self, account: &str, entry: &Entry) -> Result<Kept, StoreError> {
        let text = serde_json::to_string(entry).map(Secret::new).map_err(|_| StoreError::Damaged)?;
        // Reading it back proves that this keychain really keeps things: some accept and forget.
        let kept = self.keychain.set(account, &text).is_ok()
            && matches!(self.keychain.get(account), Ok(Some(back)) if back.expose() == text.expose());
        if kept {
            self.file().moved_to_keychain(account)?;
            return Ok(Kept::Keychain);
        }
        self.file().keep(account, &text)?;
        Ok(Kept::File(self.shown.clone()))
    }

    /// The file first: an entry is there only when the keychain refused the newest one, and may still hold an older one.
    /// An entry for another address is never used, whoever put it there.
    fn take(&self, account: &str, site: &Origin) -> Result<Option<Entry>, StoreError> {
        let text = match self.file().entry(account)? {
            Some(text) => text,
            None => match self.keychain.get(account) {
                Ok(Some(text)) => text,
                Ok(None) => return Ok(None),
                // Without this a locked keychain would look like no sign-in at all.
                Err(_) if self.file().is_in_keychain(account)? => return Err(StoreError::Locked),
                Err(_) => return Ok(None),
            },
        };
        let entry: Entry = serde_json::from_str(text.expose()).map_err(|_| StoreError::Damaged)?;
        let whole = entry.v == 1
            && entry.site == site.to_string()
            && is_plain_token(&entry.key)
            && entry.access.as_deref().is_none_or(is_plain_token);
        if whole { Ok(Some(entry)) } else { Err(StoreError::Damaged) }
    }

    fn remove(&self, account: &str) -> Result<(), StoreError> {
        // A keychain that fails and was never given anything is none: nothing is left there.
        let gone = self.keychain.delete(account).is_ok() || !self.file().is_in_keychain(account)?;
        self.file().remove(account, gone)?;
        if gone { Ok(()) } else { Err(StoreError::Locked) }
    }
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials").field("program", &self.program).field("path", &self.shown).finish_non_exhaustive()
    }
}
