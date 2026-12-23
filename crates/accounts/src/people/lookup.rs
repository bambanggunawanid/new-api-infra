//! Finding a row by the hash of a secret: a session, a link, a half-finished sign-in, of customers and of operators.

use blance_common::Secret;
use blance_store::{Conn, StoreError, Tx};
use blance_vault::{Domain, Vault};

/// Asks `find` for the row with each hash that this secret may have been stored under: made with the active key, with an
/// older one, or with one that another server has just made. A link in a mail has to outlive a change of our keys.
pub(crate) fn by_hash<T>(
    c: &Conn,
    domain: Domain,
    text: &Secret<String>,
    mut find: impl FnMut([u8; 32]) -> Result<Option<T>, StoreError>,
) -> Result<Option<T>, StoreError> {
    let mut with = |vault: &Vault| {
        for hash in vault.macs(domain, text.expose().as_bytes()) {
            if let Some(found) = find(hash)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    };
    let vault = c.vault();
    if let Some(found) = with(&vault)? {
        return Ok(Some(found));
    }
    c.newer_vault(&vault)?.map_or(Ok(None), |vault| with(&vault))
}

/// What a secret of this browser or from a link is for. The word is hashed with it, so none passes for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum For {
    Reset,
    Undo,
    /// A sign-in that waits for its code.
    Challenge,
    KeepCodes,
    SignUp,
    /// An operator who has typed the password, or accepted an invitation, and has no session yet.
    Ticket,
    Invite,
}

impl For {
    fn text(self, secret: &Secret<String>) -> Secret<String> {
        let word = match self {
            Self::Reset => "reset",
            Self::Undo => "undo",
            Self::Challenge => "challenge",
            Self::KeepCodes => "keep",
            Self::SignUp => "sign_up",
            Self::Ticket => "operator-ticket",
            Self::Invite => "invite",
        };
        Secret::new(format!("{word}|{}", secret.expose()))
    }

    /// What is stored.
    pub fn hash(self, tx: &Tx, secret: &Secret<String>) -> [u8; 32] {
        tx.vault().mac(Domain::OneTimeCode, self.text(secret).expose().as_bytes())
    }

    /// [`by_hash`] for such a secret.
    pub fn find<T>(
        self,
        c: &Conn,
        secret: &Secret<String>,
        find: impl FnMut([u8; 32]) -> Result<Option<T>, StoreError>,
    ) -> Result<Option<T>, StoreError> {
        by_hash(c, Domain::OneTimeCode, &self.text(secret), find)
    }
}
