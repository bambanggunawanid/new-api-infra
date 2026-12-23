//! The second step of a sign-in: a code of the app or a recovery code.

use std::time::Duration;

use blance_common::{Network, Secret, UserId};
use blance_shapes::Notice;
use blance_store::names::Subject;
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use http::HeaderMap;
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::attempts::once_a_day;
use super::enter::{Entered, Entering, enter, old_session};
use super::events::{self, kind};
use super::factor::{self, Checked};
use super::known::Known;
use super::lookup::For;
use super::person::Person;
use super::session::SessionSecret;
use super::sign_in::SignedIn;
use super::stranger::{Begun, Stranger};
use super::throttle;
use crate::Accounts;
use crate::text::{minutes, tries};

/// How long the page for the code waits, and how many codes may be tried on it.
const VALID: Duration = Duration::from_secs(5 * 60);
const TRIES: u32 = 5;

/// Why the code did not let anybody in.
#[derive(Debug, thiserror::Error)]
pub enum CodeError {
    /// Too late, or another browser: back to the password.
    #[error("This sign-in has expired. Enter your password again.")]
    Over,
    #[error("That code is not right. Wait for the next one in your app, or use a recovery code. {} left.", tries(*.left))]
    Wrong { left: u32 },
    /// That was the last try: back to the password.
    #[error(
        "Five codes were wrong. Enter your password again. If the codes keep failing, check that the clock of your phone \
         is right, or use a recovery code."
    )]
    NoneLeft,
    #[error("Too many wrong codes. Try again in {}, or use a recovery code.", minutes(*.0))]
    Wait(Duration),
    #[error("Codes from the app no longer work here, because too many were wrong. Use a recovery code.")]
    OnlyRecovery,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for CodeError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// Begins the wait for a code. The caller has checked the password in this same transaction.
pub(super) fn ask_for_code(
    tx: &Tx,
    user: UserId,
    return_to: Option<String>,
    secret: &Secret<String>,
) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO sign_in_challenges (secret_hash, subject, subject_id, return_to, created_at, expires_at)
         VALUES (?1, 'user', ?2, ?3, ?4, ?5)",
    )?
    .execute((For::Challenge.hash(tx, secret), user, return_to, tx.now(), tx.now().plus(VALID)))?;
    Ok(())
}

/// A sign-in that waits for its code. The row goes with the password it began with: see `session::end_all`.
struct Challenge {
    hash: [u8; 32],
    user: UserId,
    tries: u32,
    return_to: Option<String>,
}

impl Challenge {
    fn find(c: &Conn, secret: &Secret<String>) -> Result<Option<Self>, StoreError> {
        let mut statement = c.prepare_cached(
            "SELECT subject_id, tries, return_to FROM sign_in_challenges
             WHERE secret_hash = ?1 AND subject = 'user' AND expires_at > ?2 AND tries < ?3",
        )?;
        For::Challenge.find(c, secret, |hash| {
            let read =
                |r: &rusqlite::Row<'_>| Ok(Self { hash, user: r.get(0)?, tries: r.get(1)?, return_to: r.get(2)? });
            Ok(statement.query_row((hash, c.now(), TRIES), read).optional()?)
        })
    }
}

/// The browser that sends a code.
struct Sender {
    known: Option<Known>,
    old: Option<SessionSecret>,
    net: Network,
}

impl Accounts {
    /// The second step: a code of the app or a recovery code.
    pub async fn sign_in_code(
        &self,
        typed: &str,
        stranger: &Stranger,
        headers: &HeaderMap,
        net: &Network,
    ) -> Result<SignedIn, CodeError> {
        let secret = stranger.secret(Begun::SignIn).cloned().ok_or(CodeError::Over)?;
        let typed = Secret::new(typed.to_owned());
        let known = Known::read(headers, &self.store.vault());
        let sender = Sender { known, old: old_session(headers), net: net.clone() };
        // A refusal is counted, so it must be written too: it leaves the transaction as a value, not as an error.
        let (entered, return_to) = self.store.write(move |tx| try_code(tx, &secret, &typed, sender)).await??;
        Ok(self.let_in(&entered, return_to))
    }
}

type Tried = Result<(Entered, Option<String>), CodeError>;

fn try_code(tx: &Tx, secret: &Secret<String>, typed: &Secret<String>, sender: Sender) -> Result<Tried, CodeError> {
    let challenge = Challenge::find(tx, secret)?.ok_or(CodeError::Over)?;
    let user = challenge.user;
    let person = Person::of(tx, user)?.filter(|person| person.may_enter().is_ok()).ok_or(CodeError::Over)?;
    let known = sender.known.filter(|known| known.customer == person.id);
    let from = known.as_ref().map(|known| known.browser.as_str());
    let refused = match factor::check(tx, Subject::User, user.0, typed.expose(), from)? {
        Checked::Right(method) => {
            tx.prepare_cached("DELETE FROM sign_in_challenges WHERE secret_hash = ?1")?.execute([challenge.hash])?;
            let entering = Entering { user, method, net: sender.net, known, old: sender.old };
            return Ok(Ok((enter(tx, &entering)?, challenge.return_to)));
        }
        Checked::Wait(wait) => CodeError::Wait(wait),
        Checked::OnlyRecovery => CodeError::OnlyRecovery,
        Checked::Wrong { this_hour } => {
            if known.is_none() && this_hour == throttle::CODES_TOLD {
                warn_owner(tx, user, &sender.net, this_hour)?;
            }
            match TRIES.saturating_sub(challenge.tries + 1) {
                0 => CodeError::NoneLeft,
                left => CodeError::Wrong { left },
            }
        }
    };
    tx.prepare_cached("UPDATE sign_in_challenges SET tries = tries + 1 WHERE secret_hash = ?1")?
        .execute([challenge.hash])?;
    Ok(Err(refused))
}

/// Whoever comes this far knows the password.
fn warn_owner(tx: &Tx, user: UserId, net: &Network, tries: u32) -> Result<(), StoreError> {
    if outbox::push(tx, To::Customer(user), &Notice::WrongCodes { tries }, &once_a_day(tx, kind::WRONG_CODES, user))?
        > 0
    {
        events::event(tx, user, kind::WRONG_CODES, Some(net), &json!({ "tries": tries }))?;
    }
    Ok(())
}
