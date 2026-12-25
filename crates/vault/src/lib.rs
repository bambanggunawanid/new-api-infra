//! Secrets at rest.
//!
//! ```text
//! master key (in core.env, never in the database, never in a backup)
//!   └─ wrapping key ── opens ──► data keys (table data_keys, one or more per purpose)
//!        customer, provider, audit   seal values so that they open only in their own place
//!        lookup                      HMAC keys for tokens and keys; can be rotated, old ones are still tried
//!        identity                    HMAC keys for values that must stay the same for ever; never rotated
//! ```
//!
//! No I/O: the caller loads and stores the rows.

mod crypt;
mod master;
mod vault;

pub use master::{Master, Masters};
pub use vault::{DataKey, Domain, Purpose, Vault, same};

/// Why something could not be opened.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VaultError {
    /// Wrong key, wrong place or changed bytes. One error for all three on purpose.
    #[error("the value does not open")]
    Closed,
    #[error("data key {0} is not known here")]
    UnknownKey(i64),
    #[error("the value is not in the sealed format")]
    Format,
    #[error("no active data key for the purpose {0}")]
    NoActiveKey(&'static str),
    /// The text names the fingerprint, so an owner can find the right paper copy.
    #[error(
        "the master key does not fit this database: version {version} is needed, and the one given has the fingerprint {given}"
    )]
    WrongMaster { version: i64, given: String },
}
