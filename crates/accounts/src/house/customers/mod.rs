//! Customers as the operators see and change them (PAR-133 to PAR-140). An operator finds a customer by public id, never
//! sees a key or a password, and cannot change address or password of an account that has been used.

mod access;
mod account;
mod credit;
mod keys;

use blance_common::{Id, UserId, Usr};
use blance_store::names::AccountState;
use blance_store::{Conn, Tx};
use rusqlite::OptionalExtension as _;

pub use crate::people::PasswordLink;
pub use account::{Change, Limits, NewAccount};
pub use credit::CreditGiven;
pub(crate) use keys::block;

use super::OpsError;
use super::operators::Acting;

/// The customer an action is about.
pub(crate) struct Subject {
    pub user: UserId,
    pub id: String,
    pub state: AccountState,
}

impl Subject {
    pub(crate) fn find(c: &Conn, id: Id<Usr>) -> Result<Self, OpsError> {
        let sql = "SELECT id, state FROM users WHERE public_id = ?1";
        let found = c.prepare_cached(sql)?.query_row([id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let (user, state) = found.ok_or(OpsError::NotFound("The customer"))?;
        Ok(Self { user, id: id.to_string(), state })
    }

    /// An erased account is only a number in the books: nothing about it changes any more.
    pub(crate) fn alive(self) -> Result<Self, OpsError> {
        if self.state == AccountState::Erased {
            return Err(OpsError::refused("This account was erased."));
        }
        Ok(self)
    }

    pub(crate) fn log(
        &self,
        tx: &Tx,
        acting: &Acting,
        action: &str,
        what: super::operators::Told,
    ) -> Result<(), OpsError> {
        acting.log(tx, action, ("customer", &self.id), what)
    }
}
