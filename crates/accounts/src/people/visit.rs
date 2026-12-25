//! Who a request comes from: the cookie of a session becomes a [`Visit`].

use std::sync::PoisonError;

use blance_common::{Ms, Network};
use blance_shapes::Notice;
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use http::HeaderMap;
use serde_json::json;

use super::cookie::{self, SetCookie};
use super::events::{self, kind};
use super::forms::{self, FormError};
use super::session::{self, EndReason, Found, SessionSecret, Standing};
use super::stranger::Stranger;
use super::throttle;
use crate::{AccountState, Accounts, Customer, SessionId, Visit};

/// Why a page cannot be shown to this browser, or a step not be done.
#[derive(Clone, Debug, thiserror::Error)]
pub enum AuthError {
    /// The cookie belongs to no running session. `clear` removes it; empty when it may just have been replaced.
    #[error("Your session has ended. Sign in again.")]
    Ended { clear: Vec<SetCookie> },
    #[error("You were signed out because this session was used twice. Sign in again.")]
    UsedTwice { clear: Vec<SetCookie> },
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

/// At most so many sessions wait for their time to be written down. More are simply written later.
const MOST_SEEN: usize = 100_000;
/// The time in the row is fresh enough for that long.
const FRESH: std::time::Duration = std::time::Duration::from_secs(60);

impl Accounts {
    /// The signed-in customer of a request. `Ok(None)`: this browser has no session. The answer must carry
    /// [`Visit::set_cookies`].
    ///
    /// Reads only. A write happens when a session gets a new secret, confirms it, or ends.
    pub async fn visit(&self, headers: &HeaderMap, net: &Network) -> Result<Option<Visit>, AuthError> {
        let Some(value) = cookie::read(headers, cookie::SESSION).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let clear = || vec![cookie::clear(cookie::SESSION)];
        let Some(secret) = session::read_secret(value) else { return Err(AuthError::Ended { clear: clear() }) };
        let asked = secret.clone();
        let Some((found, customer)) = self.store.read(move |c| find(c, &asked)).await? else {
            // Perhaps replaced a moment ago by "Confirm it's you" in another tab. The browser has the new cookie then,
            // and this answer must not take it away.
            return Err(AuthError::Ended { clear: Vec::new() });
        };
        let mut set_cookies = Vec::new();
        match found.state {
            Standing::Live => {}
            Standing::Ended => return Err(AuthError::Ended { clear: clear() }),
            Standing::Confirms | Standing::WantsNew | Standing::Expired | Standing::Reused => {
                let is_over = matches!(found.state, Standing::Expired | Standing::Reused);
                let from = net.clone();
                match self.store.write(move |tx| change(tx, &secret, &from)).await {
                    Ok(Changed::Nothing) => {}
                    Ok(Changed::New(secret)) => set_cookies.push(session_cookie(&secret)),
                    Ok(Changed::Over) => return Err(AuthError::Ended { clear: clear() }),
                    Ok(Changed::Reused) => return Err(AuthError::UsedTwice { clear: clear() }),
                    Err(error) if is_over => return Err(error.into()),
                    // The session is good. The new secret can wait for the next page.
                    Err(error) => tracing::warn!(%error, "a session could not get its new secret"),
                }
            }
        }
        // Freezing and closing end the sessions too. This is the second lock on the same door.
        let Some(customer) = customer.filter(|customer| customer.state == AccountState::Active) else {
            return Err(AuthError::Ended { clear: clear() });
        };
        self.note_seen(&found);
        let session = SessionId(found.id);
        Ok(Some(Visit { customer, session, auth_at: found.auth_at, network: net.clone(), set_cookies }))
    }

    /// Whether the session of an open page still runs. Live streams ask this with every sign of life.
    pub async fn is_signed_in(&self, visit: &Visit) -> Result<bool, StoreError> {
        let id = visit.session.clone();
        self.store.read(move |c| session::runs(c, &id)).await
    }

    /// Ends the session. The answer sets these cookies and also sends `Clear-Site-Data: "cookies", "storage"`.
    pub async fn sign_out(&self, visit: &Visit) -> Result<Vec<SetCookie>, StoreError> {
        let id = visit.session.0.clone();
        self.store.write(move |tx| session::end(tx, &id, EndReason::SignedOut)).await?;
        Ok(vec![cookie::clear(cookie::SESSION), cookie::clear(cookie::STRANGER)])
    }

    /// The public key for the bot check on the pages for sign-up, reset and, when asked, sign-in. `None`: there is no check.
    pub fn bot_check_key(&self) -> Option<&str> {
        self.config.turnstile.as_ref().map(|keys| keys.site_key.as_str())
    }

    /// The value of the hidden field `_csrf` on every page of a signed-in customer.
    pub fn form_token(&self, visit: &Visit) -> String {
        forms::token(&self.store.vault(), &visit.session.0)
    }

    /// Checks a form of a signed-in customer: where it comes from, its token, and that forms do not come in masses.
    pub fn check_form(&self, visit: &Visit, headers: &HeaderMap, token: &str) -> Result<(), FormError> {
        forms::check_source(headers, &self.config.site)?;
        forms::check_token(&self.store.vault(), &visit.session.0, token)?;
        let bucket = format!("forms:{}", visit.session.0);
        if self.people.throttles.count(&bucket, throttle::FORMS, self.store.now()).fails > throttle::FORMS.most {
            return Err(FormError::TooMany);
        }
        Ok(())
    }

    /// The value of `_csrf` for a visitor. The page must also set [`Stranger::set_cookie`].
    pub fn stranger_token(&self, stranger: &Stranger) -> String {
        forms::token(&self.store.vault(), &stranger.owner())
    }

    /// Checks a form of a visitor, for example of the sign-in page.
    pub fn check_stranger_form(&self, headers: &HeaderMap, token: &str) -> Result<Stranger, FormError> {
        forms::check_source(headers, &self.config.site)?;
        let stranger = Stranger::read(headers);
        forms::check_token(&self.store.vault(), &stranger.owner(), token)?;
        Ok(stranger)
    }

    fn note_seen(&self, found: &Found) {
        let now = self.store.now();
        if now.since(found.last_seen_at) < FRESH {
            return;
        }
        let mut seen = self.people.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() < MOST_SEEN || seen.contains_key(&found.id) {
            seen.insert(found.id.clone(), now);
        }
    }

    /// Writes down when sessions were last used. A job does it once a minute, and the server once more when it stops.
    pub(crate) async fn write_seen(&self) -> Result<(), StoreError> {
        let seen = std::mem::take(&mut *self.people.seen.lock().unwrap_or_else(PoisonError::into_inner));
        let seen: Vec<(String, Ms)> = seen.into_iter().collect();
        for part in seen.chunks(500) {
            let part = part.to_vec();
            self.store.write(move |tx| session::seen(tx, &part)).await?;
        }
        Ok(())
    }
}

pub(crate) fn session_cookie(secret: &SessionSecret) -> SetCookie {
    cookie::set(cookie::SESSION, secret.expose(), session::ABSOLUTE)
}

fn find(c: &Conn, secret: &SessionSecret) -> Result<Option<(Found, Option<Customer>)>, StoreError> {
    let Some(found) = session::find(c, secret)? else { return Ok(None) };
    let customer = Customer::load(c, found.user)?;
    Ok(Some((found, customer)))
}

enum Changed {
    Nothing,
    New(SessionSecret),
    Over,
    Reused,
}

/// Looks again inside the transaction, because another request may have been faster, and does what is due.
fn change(tx: &Tx, secret: &SessionSecret, net: &Network) -> Result<Changed, StoreError> {
    let Some(found) = session::find(tx, secret)? else { return Ok(Changed::Over) };
    Ok(match found.state {
        Standing::Live => Changed::Nothing,
        Standing::Ended => Changed::Over,
        Standing::Confirms => {
            session::confirm(tx, &found.id)?;
            Changed::Nothing
        }
        Standing::WantsNew => session::offer(tx, &found.id)?.map_or(Changed::Nothing, Changed::New),
        Standing::Expired => {
            session::end(tx, &found.id, EndReason::Expired)?;
            Changed::Over
        }
        Standing::Reused => {
            session::end(tx, &found.id, EndReason::TokenReuse)?;
            events::event(tx, found.user, kind::SESSION_REUSED, Some(net), &json!({}))?;
            let notice = Notice::SessionReused { at: tx.now(), place: events::place(net.ip, net.country) };
            outbox::push(tx, To::Customer(found.user), &notice, &format!("session_reused:{}", found.id))?;
            Changed::Reused
        }
    })
}
