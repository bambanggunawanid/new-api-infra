//! Whose name was typed, and whether they may be let in.

use blance_common::{Id, Ms, Secret, UserId, Usr};
use blance_store::names::Subject;
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::{Domain, Purpose};
use rusqlite::OptionalExtension as _;

use super::factor;
use super::sign_in::SignInError;
use crate::AccountState;

/// What the database knows about somebody who signs in.
#[derive(Clone)]
pub(super) struct Person {
    pub user: UserId,
    pub id: Id<Usr>,
    pub password: Option<Secret<String>>,
    pub has_code: bool,
    /// The password as it stands in the row: a renewal of the hash replaces this one and no other.
    sealed: Option<Vec<u8>>,
    password_changed_at: Option<Ms>,
    state: AccountState,
    /// An operator had put the account on hold before it began to close.
    is_held: bool,
    must_reset: bool,
}

impl Person {
    /// The person with this name or address, written as [`rules::typed_name`](super::rules::typed_name) does it.
    pub fn named(c: &Conn, name: &str) -> Result<Option<Self>, StoreError> {
        if name.contains('@') {
            return Self::find(c, "email_key = ?1", c.vault().mac(Domain::Email, name.as_bytes()));
        }
        Self::find(c, "username = ?1", name)
    }

    pub fn of(c: &Conn, user: UserId) -> Result<Option<Self>, StoreError> {
        Self::find(c, "id = ?1", user)
    }

    fn find(c: &Conn, condition: &str, by: impl rusqlite::ToSql) -> Result<Option<Self>, StoreError> {
        let sql = format!(
            "SELECT id, public_id, state, password_enc, must_reset, password_changed_at, on_hold IS NOT NULL
             FROM users WHERE {condition}"
        );
        let row = c.prepare_cached(&sql)?.query_row([by], |r| {
            let state: String = r.get(2)?;
            let person = Self {
                user: r.get(0)?,
                id: r.get(1)?,
                password: None,
                has_code: false,
                sealed: r.get(3)?,
                password_changed_at: r.get(5)?,
                state: AccountState::Erased,
                is_held: r.get(6)?,
                must_reset: r.get(4)?,
            };
            Ok((person, state))
        });
        let Some((person, state)) = row.optional()? else { return Ok(None) };
        let place = places::user_password(person.user);
        let open = |sealed: &Vec<u8>| c.open_sealed_text(Purpose::Customer, &place, sealed);
        Ok(Some(Self {
            password: person.sealed.as_ref().map(open).transpose()?,
            has_code: factor::is_on(c, Subject::User, person.user.0)?,
            state: AccountState::parse(&state).ok_or_else(|| StoreError::Unreadable("users.state".to_owned()))?,
            ..person
        }))
    }

    /// Whether somebody with the right password may be let in.
    pub fn may_enter(&self) -> Result<(), SignInError> {
        match self.state {
            AccountState::Active => {}
            AccountState::Closing if !self.is_held => {}
            AccountState::Erased => return Err(SignInError::Wrong),
            _ => return Err(SignInError::OnHold),
        }
        if self.must_reset { Err(SignInError::MustReset) } else { Ok(()) }
    }

    /// The same person as they are now, inside the transaction that lets them in. Hashing takes a while, and in that time
    /// the owner may have chosen another password.
    pub fn again(&self, tx: &Tx) -> Result<Self, SignInError> {
        let now = Self::of(tx, self.user)?.filter(|now| now.password_changed_at == self.password_changed_at);
        let now = now.ok_or(SignInError::Wrong)?;
        now.may_enter()?;
        Ok(now)
    }

    /// Keeps the same password in the way of today. Does nothing when another one has been chosen since.
    pub fn renew_hash(&self, tx: &Tx, hash: &Secret<String>) -> Result<(), StoreError> {
        let sealed = seal_password(tx, self.user, hash)?;
        tx.prepare_cached("UPDATE users SET password_enc = ?2 WHERE id = ?1 AND password_enc = ?3")?.execute((
            self.user,
            sealed,
            &self.sealed,
        ))?;
        Ok(())
    }
}

/// A password hash as it is stored.
pub(super) fn seal_password(tx: &Tx, user: UserId, hash: &Secret<String>) -> Result<Vec<u8>, StoreError> {
    tx.seal(Purpose::Customer, &places::user_password(user), hash.expose().as_bytes())
}
