//! Signing in with name or address and password. The code of the second factor is the next page: `sign_in_code`.
//!
//! A stranger learns nothing: the same work is done, the same words are said and the same counters are kept whether an
//! account exists or not.

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Network, Secret};
use blance_store::StoreError;
use blance_store::names::SignInMethod;
use http::HeaderMap;
use tokio::time::Instant;

use super::cookie::{self, SetCookie};
use super::enter::{Entered, Entering, enter, old_session};
use super::hashing::{Busy, Line, Typed, Verdict};
use super::known::Known;
use super::person::Person;
use super::session::SessionSecret;
use super::stranger::{self, Begun, Stranger};
use super::visit::session_cookie;
use super::{attempts, forms, rules, sign_in_code};
use crate::Accounts;

/// What was typed on the sign-in page.
#[derive(Clone, Debug, Default)]
pub struct SignIn {
    /// User name or e-mail address.
    pub name: String,
    pub password: Secret<String>,
    /// `cf-turnstile-response`; empty when the page had no check.
    pub check: String,
    /// The page that asked for the sign-in; empty: Home.
    pub return_to: String,
}

/// The visitor is let in, or halfway in.
#[derive(Clone, Debug)]
pub struct SignedIn {
    /// The answer must set these.
    pub set_cookies: Vec<SetCookie>,
    /// Where to send the browser: 303.
    pub to: String,
    /// The account was about to be erased, and is open again. The next page says so.
    pub is_reopened: bool,
}

/// Why nobody was signed in. The text is for the page.
#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("Enter your username or e-mail.")]
    NoName,
    #[error("Enter your password.")]
    NoPassword,
    // PAR-019: one sentence for a wrong password and for an unknown name.
    #[error("The username or password is wrong.")]
    Wrong,
    #[error("Too many attempts. Try again in {}, or reset your password.", minutes(*.0))]
    Wait(Duration),
    /// A hundred in a row. Browsers that have signed in before are not concerned.
    #[error("Too many attempts. Reset your password to sign in from this browser.")]
    UntilReset,
    /// Show the bot check, and keep the name.
    #[error("Confirm that you are a person, then sign in.")]
    CheckNeeded,
    #[error("The check did not finish. Try again.")]
    CheckFailed,
    // The next two only after a right password.
    #[error("This account is on hold. Contact support.")]
    OnHold,
    #[error("Choose a new password before you sign in. Use \"Forgot password\" to get a link by e-mail.")]
    MustReset,
    #[error("Sign-in is busy. Try again in a moment.")]
    Busy,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl From<Busy> for SignInError {
    fn from(_: Busy) -> Self {
        Self::Busy
    }
}

impl SignInError {
    /// The status of the page.
    pub const fn status(&self) -> u16 {
        match self {
            Self::Wait(_) | Self::UntilReset => 429,
            Self::Busy => 503,
            Self::Store(_) => 500,
            Self::OnHold => 403,
            _ => 422,
        }
    }
}

/// `12 minutes`, never less than one.
pub(crate) fn minutes(wait: Duration) -> String {
    match wait.as_secs().div_ceil(60).max(1) {
        1 => "1 minute".to_owned(),
        many => format!("{many} minutes"),
    }
}

impl Accounts {
    /// Signs in with name and password. Call [`Accounts::check_stranger_form`] first; it gives the stranger.
    pub async fn sign_in(
        self: &Arc<Self>,
        form: SignIn,
        stranger: &Stranger,
        headers: &HeaderMap,
        net: &Network,
    ) -> Result<SignedIn, SignInError> {
        let began = Instant::now();
        let name = rules::typed_name(&form.name);
        if name.is_empty() {
            return Err(SignInError::NoName);
        }
        if form.password.expose().is_empty() {
            return Err(SignInError::NoPassword);
        }
        let asked = name.clone();
        let (person, key, saved) = self
            .store
            .read(move |c| {
                let key = attempts::name_key(c, &asked);
                let saved = attempts::saved(c, &key)?;
                Ok::<_, StoreError>((Person::named(c, &asked)?, key, saved))
            })
            .await?;
        let known = Known::read(headers, &self.store.vault())
            .filter(|known| person.as_ref().is_some_and(|person| person.id == known.customer));
        let mut attempt = self.begin_attempt(&key, &saved, known, &form.check, net).await?;
        let wish = Wish {
            password: Typed::new(form.password.expose()),
            return_to: forms::return_to(&form.return_to),
            stranger,
            known: attempt.known.clone(),
            old: old_session(headers),
            net,
        };
        let result = self.try_password(person, wish).await;
        if matches!(result, Err(SignInError::Wrong)) {
            self.note_wrong(name, key, &attempt).await;
            // The attempt keeps its seat until the answer, so that nobody can measure when the work was done.
            tokio::time::sleep_until(began + self.people.config.answer_after).await;
        } else {
            self.uncount(&mut attempt);
        }
        result
    }

    async fn try_password(self: &Arc<Self>, person: Option<Person>, wish: Wish<'_>) -> Result<SignedIn, SignInError> {
        let stored = person.as_ref().and_then(|person| person.password.clone());
        let verdict = self.people.hashing.check(Line::Customers, stored, wish.password.clone()).await?;
        // `person` is empty when nobody has the name. The rest is the same for both.
        let person = person.filter(|_| verdict != Verdict::Wrong).ok_or(SignInError::Wrong)?;
        let secret = stranger::new_secret();
        let cookie = wish.stranger.begin(Begun::SignIn, secret.clone());
        let (seen, return_to) = (person.clone(), wish.return_to.clone());
        let (net, known, old) = (wish.net.clone(), wish.known, wish.old);
        let entered = self
            .store
            .write(move |tx| {
                let person = seen.again(tx)?;
                if person.has_code {
                    sign_in_code::ask_for_code(tx, person.user, return_to, &secret)?;
                    return Ok::<_, SignInError>(None);
                }
                let entering = Entering { user: person.user, method: SignInMethod::Password, net, known, old };
                Ok(Some(enter(tx, &entering)?))
            })
            .await?;
        if verdict == Verdict::RightButOld {
            let accounts = self.clone();
            self.people.after(async move { accounts.renew_hash(person, wish.password).await }).await;
        }
        Ok(match entered {
            Some(entered) => self.let_in(&entered, wish.return_to),
            None => SignedIn { set_cookies: vec![cookie], to: "/login/code".to_owned(), is_reopened: false },
        })
    }

    async fn renew_hash(&self, person: Person, password: Typed) {
        let Ok(hash) = self.people.hashing.hash(Line::Customers, password).await else { return };
        if let Err(error) = self.store.write(move |tx| person.renew_hash(tx, &hash)).await {
            tracing::warn!(%error, "an old password hash was not renewed");
        }
    }

    /// The cookies of a browser that is let in.
    pub(super) fn let_in(&self, entered: &Entered, return_to: Option<String>) -> SignedIn {
        self.forget_attempts(&entered.ended);
        let known = entered.known.set_cookie(&self.store.vault());
        SignedIn {
            set_cookies: vec![session_cookie(&entered.secret), known, cookie::clear(cookie::STRANGER)],
            to: return_to.unwrap_or_else(|| "/app".to_owned()),
            is_reopened: entered.is_reopened,
        }
    }
}

/// Everything about an attempt that is needed after the password has been checked.
struct Wish<'a> {
    password: Typed,
    return_to: Option<String>,
    stranger: &'a Stranger,
    known: Option<Known>,
    old: Option<SessionSecret>,
    net: &'a Network,
}
