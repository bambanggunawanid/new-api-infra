//! Making an account: a form, then a code by mail. Nothing exists before the code is right.
//!
//! For an address that has an account already the page is the same to the last letter; only the mail says something else.

use std::time::Duration;

use blance_common::{Ms, Network, Secret};
use blance_store::StoreError;
use blance_store::names::{AccountKind, SignInMethod};
use blance_store::switches::Target;
use http::HeaderMap;

use super::cookie::SetCookie;
use super::enter::{Entering, enter, old_session};
use super::hashing::Line;
use super::mail::{LetterState, MailState, letter_state};
use super::newcomer::{is_email_taken, make_customer};
use super::password::PasswordError;
use super::rules::{self, NameProblem};
use super::sign_in::SignedIn;
use super::stranger::{self, Begun, Stranger};
use super::turnstile::{Action, Check};
use super::waiting::{Row, Wish, code_hash, is_name_taken};
use super::{mail_code, throttle};
use crate::Accounts;
use crate::text::tries;

/// How long the row waits.
pub(super) const ROW: Duration = Duration::from_secs(30 * 60);
const SENDS: u32 = 5;

/// Whether the page has a form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignUpDoor {
    Open,
    /// PAR-026: closed by an operator, or because the terms cannot name who runs the service. Offer to write to support.
    Closed,
    /// No mail is configured.
    MailOff,
    /// Mail does not go out at the moment.
    MailFailing,
}

/// What was typed on the sign-up page.
#[derive(Clone, Debug, Default)]
pub struct SignUp {
    pub username: String,
    pub email: String,
    pub password: Secret<String>,
    /// Two letters from [`COUNTRIES`](crate::countries::COUNTRIES).
    pub country: String,
    /// `person` or `company`
    pub account_kind: String,
    /// `yes` or `no`: owned to 50 % or more by people or companies in a country that a model maker does not serve.
    pub restricted_owner: String,
    /// The box for terms and privacy policy.
    pub accepts: bool,
    pub check: String,
}

/// A field of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignUpField {
    Username,
    Email,
    Password,
    Country,
    AccountKind,
    RestrictedOwner,
    Accepts,
    Check,
}

/// Why there is no code to wait for.
#[derive(Debug, thiserror::Error)]
pub enum SignUpError {
    #[error("Sign-up is closed.")]
    Closed(SignUpDoor),
    /// Everything that is wrong, field by field.
    #[error("Check the marked fields.")]
    Fields(Vec<(SignUpField, String)>),
    #[error("The bot check is not available right now. Try again in a few minutes.")]
    CheckAway,
    #[error("Too many new accounts from this network today. Try tomorrow or contact support.")]
    TooManyFromHere,
    #[error("Too many codes were sent to this address. Try again in an hour.")]
    TooManyMails,
    #[error("The service is busy. Try again in a moment.")]
    Busy,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

/// Why the code did not make an account.
#[derive(Debug, thiserror::Error)]
pub enum SignUpCodeError {
    /// Too late, or another browser: back to the form.
    #[error("This sign-up has expired. Fill in the form again.")]
    Over,
    #[error("That code is wrong. {} left.", tries(*.left))]
    Wrong { left: u32 },
    // PAR-023
    #[error("That code is wrong or has expired. Send a new code and try again.")]
    CodeOver,
    /// Somebody else took the name in the meantime: ask for another one, then [`Accounts::sign_up_name`].
    #[error("That username is taken.")]
    NameTaken,
    #[error("Too many new accounts from this network today. Try tomorrow or contact support.")]
    TooManyFromHere,
    #[error("You can send a new code in {0} seconds.")]
    TooSoon(u64),
    #[error("Too many codes were sent. Try again in an hour.")]
    TooManyMails,
    #[error(transparent)]
    Name(NameProblem),
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for SignUpCodeError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// What the page that waits for the code shows.
#[derive(Clone, Debug)]
pub struct SignUpWaiting {
    pub username: String,
    /// As it was typed in this browser, so that a mistake is seen. The page is the same for an address with an account.
    pub email: Secret<String>,
    pub country: String,
    pub account_kind: AccountKind,
    pub restricted_owner: bool,
    pub letter: LetterState,
    pub tries_left: u32,
    pub code_until: Ms,
    /// `None`: no more mails for this sign-up.
    pub send_again_at: Option<Ms>,
}

impl Accounts {
    /// Whether people can sign up now, and why not.
    pub async fn sign_up_door(&self) -> Result<SignUpDoor, StoreError> {
        let settings = self.store.settings();
        let is_stopped = self.store.catalogue().switch(&Target::Signup, self.store.now()).is_some();
        if !settings.signup.open || !settings.operator.is_complete() || is_stopped {
            return Ok(SignUpDoor::Closed);
        }
        Ok(match self.mail_state().await? {
            MailState::Off => SignUpDoor::MailOff,
            MailState::Failing(_) => SignUpDoor::MailFailing,
            MailState::Working => SignUpDoor::Open,
        })
    }

    /// Takes the form and sends a code. Returns the cookie to set; then send the browser to `/signup/verify`.
    pub async fn sign_up(&self, form: SignUp, stranger: &Stranger, net: &Network) -> Result<SetCookie, SignUpError> {
        let door = self.sign_up_door().await?;
        if door != SignUpDoor::Open {
            return Err(SignUpError::Closed(door));
        }
        let (throttles, now) = (&self.people.throttles, self.store.now());
        let here = net.net();
        let posts = throttles.count(&format!("sign_up:posts:{here}"), throttle::SIGNUP_POSTS, now);
        if posts.fails > throttle::SIGNUP_POSTS.most
            || throttles.is_full(&format!("sign_up:accounts:{here}"), throttle::SIGNUP_ACCOUNTS, now)
        {
            return Err(SignUpError::TooManyFromHere);
        }
        let settings = self.store.settings();
        let wish = Wish::read(&form, &settings).map_err(SignUpError::Fields)?;
        self.check_sign_up(&form.check, net).await?;
        let name = wish.username.clone();
        if self.store.read(move |c| is_name_taken(c, &name)).await? {
            return Err(SignUpError::Fields(vec![(SignUpField::Username, NameProblem::Taken.to_string())]));
        }
        let mails = throttles.count(&format!("codes:{}", wish.email), throttle::CODE_MAILS, now);
        if mails.fails > throttle::CODE_MAILS.most {
            return Err(SignUpError::TooManyMails);
        }
        let hash = match self.new_password(Line::Customers, &form.password, &wish.username, &wish.email).await {
            Ok(hash) => hash,
            Err(PasswordError::Store(error)) => return Err(error.into()),
            Err(PasswordError::Rule(problem)) => {
                return Err(SignUpError::Fields(vec![(SignUpField::Password, problem.to_string())]));
            }
            Err(_) => return Err(SignUpError::Busy),
        };
        let secret = stranger::new_secret();
        let cookie = stranger.begin(Begun::SignUp, secret.clone());
        let ip = net.ip.to_string();
        self.store.write(move |tx| wish.keep(tx, &secret, &hash, &ip)).await?;
        Ok(cookie)
    }

    async fn check_sign_up(&self, token: &str, net: &Network) -> Result<(), SignUpError> {
        let Some(turnstile) = &self.people.turnstile else { return Ok(()) };
        match turnstile.check(token, Action::SignUp, net).await {
            Check::Passed => Ok(()),
            Check::NoAnswer => Err(SignUpError::CheckAway),
            Check::Refused => {
                Err(SignUpError::Fields(vec![(SignUpField::Check, "The check did not finish. Try again.".to_owned())]))
            }
        }
    }

    /// What the page for the code shows. `None`: there is no sign-up to finish in this browser.
    pub async fn sign_up_waiting(&self, stranger: &Stranger) -> Result<Option<SignUpWaiting>, StoreError> {
        let Some(secret) = stranger.secret(Begun::SignUp).cloned() else { return Ok(None) };
        self.store
            .read(move |c| {
                let Some(row) = Row::find(c, &secret)? else { return Ok(None) };
                Ok(Some(SignUpWaiting {
                    letter: letter_state(c, &row.dedupe(), row.code_sent_at)?,
                    tries_left: mail_code::TRIES.saturating_sub(row.tries),
                    code_until: row.code_until().min(row.expires_at),
                    send_again_at: (row.sends < SENDS).then(|| mail_code::again_at(row.code_sent_at)),
                    username: row.username,
                    email: row.email,
                    country: row.country,
                    account_kind: row.account_kind,
                    restricted_owner: row.restricted_owner,
                }))
            })
            .await
    }

    /// Sends a new code. The old one stops working.
    pub async fn sign_up_again(&self, stranger: &Stranger) -> Result<(), SignUpCodeError> {
        let secret = stranger.secret(Begun::SignUp).cloned().ok_or(SignUpCodeError::Over)?;
        let asked = secret.clone();
        let row = self.store.read(move |c| Row::find(c, &asked)).await?.ok_or(SignUpCodeError::Over)?;
        let now = self.store.now();
        if let Some(seconds) = mail_code::too_soon(row.code_sent_at, now) {
            return Err(SignUpCodeError::TooSoon(seconds));
        }
        let mails = self.people.throttles.count(&format!("codes:{}", row.email.expose()), throttle::CODE_MAILS, now);
        if row.sends >= SENDS || mails.fails > throttle::CODE_MAILS.most {
            return Err(SignUpCodeError::TooManyMails);
        }
        self.store
            .write(move |tx| {
                let Some(mut row) = Row::find(tx, &secret)? else { return Err(SignUpCodeError::Over) };
                row.sends += 1;
                let code = mail_code::new();
                let changed = tx
                    .prepare_cached(
                        "UPDATE signups SET code_hash = ?2, code_sent_at = ?3, tries = 0, sends = ?4
                         WHERE id = ?1 AND sends = ?4 - 1",
                    )?
                    .execute((&row.id, code_hash(tx, &row.id, &code), tx.now(), row.sends))?;
                if changed == 1 {
                    row.send(tx, &code)?;
                }
                Ok(())
            })
            .await
    }

    /// Another user name, when the first one was taken while the code was on its way.
    pub async fn sign_up_name(&self, stranger: &Stranger, username: &str) -> Result<(), SignUpCodeError> {
        let secret = stranger.secret(Begun::SignUp).cloned().ok_or(SignUpCodeError::Over)?;
        let name = rules::username(username, &self.store.settings().brand.name).map_err(SignUpCodeError::Name)?;
        self.store
            .write(move |tx| {
                let row = Row::find(tx, &secret)?.ok_or(SignUpCodeError::Over)?;
                if is_name_taken(tx, &name)? {
                    return Err(SignUpCodeError::Name(NameProblem::Taken));
                }
                tx.prepare_cached("UPDATE signups SET username = ?2 WHERE id = ?1")?.execute((row.id, name))?;
                Ok(())
            })
            .await
    }

    /// The code from the mail: makes the account and signs it in.
    pub async fn finish_sign_up(
        &self,
        typed: &str,
        stranger: &Stranger,
        headers: &HeaderMap,
        net: &Network,
    ) -> Result<SignedIn, SignUpCodeError> {
        let secret = stranger.secret(Begun::SignUp).cloned().ok_or(SignUpCodeError::Over)?;
        let (throttles, now) = (&self.people.throttles, self.store.now());
        // Taken now and given back when nothing comes of it: many sign-ups that finish at once get no more than one by one.
        let place = throttles.take(&format!("sign_up:accounts:{}", net.net()), throttle::SIGNUP_ACCOUNTS, now);
        let place = place.map_err(|_| SignUpCodeError::TooManyFromHere)?;
        let gift = throttles.take(&format!("sign_up:gifts:{}", net.net()), throttle::SIGNUP_GIFTS, now).ok();
        let may_gift = gift.is_some();
        let (typed, net, old) = (mail_code::typed(typed), net.clone(), old_session(headers));
        let made = self
            .store
            .write(move |tx| {
                let row = Row::find(tx, &secret)?.ok_or(SignUpCodeError::Over)?;
                if row.tries >= mail_code::TRIES || row.code_until() <= tx.now() {
                    return Err(SignUpCodeError::CodeOver);
                }
                // For an address with an account no code is right, and nothing here says so.
                if !row.is_right(tx, &typed) || row.is_taken || is_email_taken(tx, row.email.expose())? {
                    tx.prepare_cached("UPDATE signups SET tries = tries + 1 WHERE id = ?1")?.execute([&row.id])?;
                    // A value, not an error: the count must be written.
                    return Ok(Err(row.tries + 1));
                }
                if is_name_taken(tx, &row.username)? {
                    return Err(SignUpCodeError::NameTaken);
                }
                let (user, is_gift) = make_customer(tx, &row, &net, may_gift)?;
                let entering = Entering { user, method: SignInMethod::Signup, net: net.clone(), known: None, old };
                Ok(Ok((enter(tx, &entering)?, is_gift)))
            })
            .await;
        if !matches!(made, Ok(Ok((_, true)))) {
            throttles.give_back(gift);
        }
        if !matches!(made, Ok(Ok(_))) {
            throttles.give_back([place]);
        }
        let (entered, _) = made?.map_err(|tries| match mail_code::TRIES.saturating_sub(tries) {
            0 => SignUpCodeError::CodeOver,
            left => SignUpCodeError::Wrong { left },
        })?;
        Ok(self.let_in(&entered, None))
    }
}
