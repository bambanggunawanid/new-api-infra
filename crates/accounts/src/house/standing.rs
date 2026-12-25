//! Whether somebody may still act, asked again inside the transaction that changes something. A page or a call may have
//! been let in a moment before the customer signed out everywhere: nothing may be opened after that.

use blance_common::UserId;
use blance_store::Conn;
use blance_store::names::AccountState;
use rusqlite::OptionalExtension as _;

use super::KeyError;
use crate::Visit;

pub(crate) fn account_state(c: &Conn, user: UserId) -> Result<AccountState, KeyError> {
    let sql = "SELECT state FROM users WHERE id = ?1";
    c.prepare_cached(sql)?.query_row([user], |r| r.get(0)).optional()?.ok_or(KeyError::NotFound)
}

/// The session behind a page has not ended. Only this crate makes a [`Visit`], from a row that was there; ended rows stay
/// for 90 days, so no row means nothing.
pub(crate) fn signed_in(c: &Conn, visit: &Visit) -> Result<(), KeyError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM sessions WHERE id = ?1 AND ended_at IS NOT NULL)";
    let has_ended: bool = c.prepare_cached(sql)?.query_row([visit.session.as_str()], |r| r.get(0))?;
    if has_ended { Err(KeyError::SignedOut) } else { Ok(()) }
}

/// What letting something new in needs: a session that lives, an active account, and a confirmation younger than `minutes`.
pub(crate) fn may_open(c: &Conn, visit: &Visit, minutes: u64) -> Result<(), KeyError> {
    signed_in(c, visit)?;
    if account_state(c, visit.customer.user)? != AccountState::Active {
        return Err(KeyError::OnHold);
    }
    if visit.confirmed(c.now(), minutes) { Ok(()) } else { Err(KeyError::ConfirmFirst) }
}
