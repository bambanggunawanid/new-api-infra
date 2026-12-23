//! The moment somebody is let in.

use blance_common::{Id, Ms, Network, UserId, Usr};
use blance_shapes::Notice;
use blance_store::names::SignInMethod;
use blance_store::outbox::{self, To};
use blance_store::{StoreError, Tx};
use http::HeaderMap;
use serde_json::json;

use super::attempts;
use super::events::{self, kind};
use super::known::Known;
use super::session::{self, EndReason, SessionSecret};
use super::{browser, cookie};
use crate::AccountState;

/// The session that this browser holds already. It ends when somebody signs in with it again.
pub(super) fn old_session(headers: &HeaderMap) -> Option<SessionSecret> {
    cookie::read(headers, cookie::SESSION).and_then(session::read_secret)
}

/// Somebody who has proved who they are, checked in this same transaction.
pub(super) struct Entering {
    pub user: UserId,
    pub method: SignInMethod,
    pub net: Network,
    pub known: Option<Known>,
    pub old: Option<SessionSecret>,
}

/// A session that has just begun.
pub(super) struct Entered {
    pub secret: SessionSecret,
    pub known: Known,
    pub is_reopened: bool,
    /// The counters of wrong passwords that end with this sign-in, for [`Accounts::forget_attempts`](crate::Accounts).
    pub ended: Vec<String>,
}

/// Begins the session, and with it everything that belongs to a sign-in.
pub(super) fn enter(tx: &Tx, entering: &Entering) -> Result<Entered, StoreError> {
    let Entering { user, method, net, known, old } = entering;
    let (user, now) = (*user, tx.now());
    if let Some(old) = old
        && let Some(found) = session::find(tx, old)?
    {
        session::end(tx, &found.id, EndReason::SignedOut)?;
    }
    let (id, state, before): (Id<Usr>, String, Option<Ms>) = tx
        .prepare_cached("SELECT public_id, state, last_sign_in_at FROM users WHERE id = ?1")?
        .query_row([user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let is_reopened = state == AccountState::Closing.as_str();
    tx.prepare_cached(
        "UPDATE users SET last_sign_in_at = ?2,
                state = CASE state WHEN 'closing' THEN 'active' ELSE state END,
                state_reason = CASE state WHEN 'closing' THEN NULL ELSE state_reason END,
                state_at = CASE state WHEN 'closing' THEN ?2 ELSE state_at END,
                close_after = NULL
         WHERE id = ?1",
    )?
    .execute((user, now))?;
    let (session, secret) = session::start(tx, user, *method, net)?;
    events::event(tx, user, kind::SIGNED_IN, Some(net), &json!({ "method": method }))?;
    if is_reopened {
        events::event(tx, user, kind::REOPENED, Some(net), &json!({}))?;
    }
    let mut ended = Vec::new();
    if known.is_none() {
        // The right password from a new place ends the count of the wrong ones.
        ended = attempts::forget(tx, user)?;
        if before.is_some() {
            let notice =
                Notice::NewSignIn { at: now, place: events::place(net), browser: browser::name(&net.user_agent) };
            outbox::push(tx, To::Customer(user), &notice, &format!("new_sign_in:{}", session.as_str()))?;
        }
    }
    Ok(Entered { secret, known: known.clone().unwrap_or_else(|| Known::new(id)), is_reopened, ended })
}
