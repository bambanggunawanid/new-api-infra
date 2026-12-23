//! "Confirm it's you": the password, or a code when the second factor is on. Good for 15 minutes, and for 12 hours for
//! steps that only widen what a key may spend.

use std::time::Duration;

use blance_common::Secret;
use blance_store::names::Subject;
use blance_store::{StoreError, Tx};

use super::factor::{self, Checked};
use super::hashing::{Busy, Line, Typed, Verdict};
use super::person::Person;
use super::session;
use super::sign_in::minutes;
use super::throttle;
use super::visit::session_cookie;
use crate::{Accounts, Visit};

/// What the page asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmWith {
    Password,
    /// A code of the app, or a recovery code: a stolen password is not enough when the second factor is on.
    Code,
}

/// Why it was not confirmed.
#[derive(Debug, thiserror::Error)]
pub enum ConfirmError {
    #[error("That password is wrong.")]
    WrongPassword,
    #[error("That code is not right. Wait for the next one in your app, or use a recovery code.")]
    WrongCode,
    #[error("Too many attempts. Try again in {}.", minutes(*.0))]
    Wait(Duration),
    #[error("Codes from the app no longer work here, because too many were wrong. Use a recovery code.")]
    OnlyRecovery,
    #[error("The service is busy. Try again in a moment.")]
    Busy,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl From<Busy> for ConfirmError {
    fn from(_: Busy) -> Self {
        Self::Busy
    }
}

impl Accounts {
    /// Which field the page shows.
    pub async fn confirm_with(&self, visit: &Visit) -> Result<ConfirmWith, StoreError> {
        let user = visit.customer.user;
        let on = self.store.read(move |c| factor::is_on(c, Subject::User, user.0)).await?;
        Ok(if on { ConfirmWith::Code } else { ConfirmWith::Password })
    }

    /// Checks what was typed. Returns the visit as it is from now on: confirmed, with a new secret in
    /// [`Visit::set_cookies`]. Use it for the step that follows in the same request.
    pub async fn confirm(&self, visit: &Visit, typed: &Secret<String>) -> Result<Visit, ConfirmError> {
        if self.confirm_with(visit).await? == ConfirmWith::Code {
            return self.confirm_by_code(visit, typed).await;
        }
        let user = visit.customer.user;
        let bucket = format!("confirm:{}", user.0);
        let _seat = self.people.seats.take(&bucket).ok_or(ConfirmError::Busy)?;
        // Right answers count too: this line goes before signing in, and nobody may keep it full.
        let place = self.people.throttles.take(&bucket, throttle::CONFIRM, self.store.now());
        let place = place.map_err(ConfirmError::Wait)?;
        let stored =
            self.store.read(move |c| Ok::<_, StoreError>(Person::of(c, user)?.and_then(|p| p.password))).await?;
        let verdict = self.people.hashing.check(Line::Confirming, stored, Typed::new(typed.expose())).await;
        if verdict.is_err() {
            self.people.throttles.give_back([place]);
        }
        if verdict? == Verdict::Wrong {
            return Err(ConfirmError::WrongPassword);
        }
        let old = visit.clone();
        Ok(self.store.write(move |tx| renew(tx, old)).await?)
    }

    async fn confirm_by_code(&self, visit: &Visit, typed: &Secret<String>) -> Result<Visit, ConfirmError> {
        let (old, typed) = (visit.clone(), typed.clone());
        let checked = self
            .store
            .write(move |tx| {
                let (user, session) = (old.customer.user, old.session.clone());
                // A wrong code is counted: it leaves as a value, so that the count is kept.
                Ok::<_, StoreError>(match factor::check(tx, Subject::User, user.0, typed.expose(), Some(&session.0))? {
                    Checked::Right(_) => Ok(renew(tx, old)?),
                    refused => Err(refused),
                })
            })
            .await?;
        checked.map_err(|refused| match refused {
            Checked::Wait(wait) => ConfirmError::Wait(wait),
            Checked::OnlyRecovery => ConfirmError::OnlyRecovery,
            _ => ConfirmError::WrongCode,
        })
    }
}

/// The same session, confirmed now, with a new secret. Copies of the old one are dead.
fn renew(tx: &Tx, visit: Visit) -> Result<Visit, StoreError> {
    let secret = session::replace(tx, &visit.session)?;
    Ok(Visit { auth_at: tx.now(), set_cookies: vec![session_cookie(&secret)], ..visit })
}
