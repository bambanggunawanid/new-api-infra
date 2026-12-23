//! Choosing a password: while signed in, or with a link from a mail or from an operator.

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Ms, Network, Origin, Secret, UserId};
use blance_shapes::{Notice, Private};
use blance_store::names::ResetPurpose;
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::{Domain, Purpose};
use data_encoding::HEXLOWER;
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::attempts;
use super::breach::Leak;
use super::cookie::{self, SetCookie};
use super::events::{self, kind};
use super::factor::{self, CONFIRMED_MINUTES};
use super::hashing::{Busy, Line, Typed};
use super::lookup::For;
use super::mail::MailState;
use super::person::seal_password;
use super::rules::{self, OPERATOR_PASSWORD_LEAST, PASSWORD_LEAST, PasswordProblem};
use super::session::{self, EndReason};
use super::stranger::{self, Begun, Stranger};
use super::throttle::{self, Throttles};
use super::turnstile::{Action, Check};
use super::visit::session_cookie;
use super::{address, forms, lost_codes};
use crate::house::programs;
use crate::{Accounts, Visit};

/// PAR-027: the page after "Forgot password", whether or not there is such an account.
pub const FORGOT_SAID: &str = "If that address has an account, a reset link is on its way.";
const RESET_MINUTES: u32 = 30;
/// The link that an operator hands to a new customer.
const FIRST_PASSWORD: Duration = Duration::from_secs(72 * 60 * 60);

/// Why a new password was not taken.
#[derive(Debug, thiserror::Error)]
pub enum PasswordError {
    #[error(transparent)]
    Rule(#[from] PasswordProblem),
    /// Show the field for the password or a code, call [`Accounts::confirm`], and try again.
    #[error("Confirm it's you first.")]
    ConfirmFirst,
    /// The link was used, is too old, or a newer one was sent.
    #[error("This link no longer works. Ask for a new one.")]
    DeadLink,
    #[error("The service is busy. Try again in a moment.")]
    Busy,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl From<Busy> for PasswordError {
    fn from(_: Busy) -> Self {
        Self::Busy
    }
}

impl From<rusqlite::Error> for PasswordError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// Why no link was asked for. None of these says whether the address has an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ForgotError {
    /// No mail can be sent. The page names the address of support instead.
    #[error("We cannot send reset links at the moment.")]
    NoMail,
    #[error("Enter a full e-mail address, such as name@example.com.")]
    Address,
    #[error("The check did not finish. Try again.")]
    CheckFailed,
    #[error("The bot check is not available right now. Try again in a few minutes.")]
    CheckAway,
    #[error("Something went wrong on our side. Try again.")]
    Failed,
}

/// What the page behind a link shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetPage {
    pub purpose: ResetPurpose,
    /// Whose password it is.
    pub username: String,
}

impl Accounts {
    /// Checks a new password against the rules and the list of leaked ones, and hashes it.
    pub(crate) async fn new_password(
        &self,
        line: Line,
        typed: &Secret<String>,
        username: &str,
        email: &str,
    ) -> Result<Secret<String>, PasswordError> {
        let typed = Typed::new(typed.expose());
        let least = if line == Line::Operators { OPERATOR_PASSWORD_LEAST } else { PASSWORD_LEAST };
        rules::password(&typed, least, username, email, &self.store.settings().brand.name)?;
        if let Some(list) = &self.people.breach_list
            && list.ask(&typed).await == Leak::Known
        {
            return Err(PasswordProblem::Leaked.into());
        }
        Ok(self.people.hashing.hash(line, typed).await?)
    }

    /// Changes the password of a signed-in customer. All other browsers are signed out, and with `also_programs` the
    /// command line, the desktop app and personal tokens too. API keys keep working. Returns the cookies to set.
    pub async fn change_password(
        &self,
        visit: &Visit,
        new: &Secret<String>,
        also_programs: bool,
    ) -> Result<Vec<SetCookie>, PasswordError> {
        if !visit.confirmed(self.store.now(), CONFIRMED_MINUTES) {
            return Err(PasswordError::ConfirmFirst);
        }
        let user = visit.customer.user;
        let email = self.store.read(move |c| email_of(c, user)).await?;
        let email = email.map(|email| email.expose().clone()).unwrap_or_default();
        let hash = self.new_password(Line::Customers, new, &visit.customer.username, &email).await?;
        let visit = visit.clone();
        self.store
            .write(move |tx| {
                set_password(tx, user, &hash, kind::PASSWORD_CHANGED, Some(&visit.network))?;
                session::end_all(tx, user, Some(&visit.session), EndReason::Password)?;
                if also_programs {
                    programs::end_all(tx, user, "password changed")?;
                }
                Ok(vec![session_cookie(&session::replace(tx, &visit.session)?)])
            })
            .await
    }

    /// Asks for a link by mail. Say [`FORGOT_SAID`]: this comes back before anybody has looked who has the address.
    pub async fn forgot(self: &Arc<Self>, email: &str, check: &str, net: &Network) -> Result<(), ForgotError> {
        match self.mail_state().await {
            Ok(MailState::Working) => {}
            Ok(MailState::Off | MailState::Failing(_)) => return Err(ForgotError::NoMail),
            Err(_) => return Err(ForgotError::Failed),
        }
        let email = rules::email(email).ok_or(ForgotError::Address)?;
        if let Some(turnstile) = &self.people.turnstile {
            match turnstile.check(check, Action::Forgot, net).await {
                Check::Passed => {}
                Check::Refused => return Err(ForgotError::CheckFailed),
                Check::NoAnswer => return Err(ForgotError::CheckAway),
            }
        }
        if !may_send(&self.people.throttles, &net.net(), &email, self.store.now()) {
            return Ok(());
        }
        let (accounts, ip) = (self.clone(), net.ip.to_string());
        let work = async move {
            let site = accounts.config.site.clone();
            let sent = accounts.store.write(move |tx| {
                let Some(user) = who_has(tx, &email)? else { return Ok(()) };
                let secret = make_link(tx, user, ResetPurpose::Reset, &ip, minutes(RESET_MINUTES))?;
                let link = Private(reset_link(&site, &secret).expose().clone());
                let notice = Notice::PasswordReset { link, minutes: RESET_MINUTES };
                let number = HEXLOWER.encode(&For::Reset.hash(tx, &secret)[..8]);
                let dedupe = format!("password_reset:{}:{number}", user.0);
                outbox::push(tx, To::Address { user: Some(user), email: &email }, &notice, &dedupe)?;
                Ok::<_, StoreError>(())
            });
            if let Err(error) = sent.await {
                tracing::error!(%error, "a reset link was not written");
            }
        };
        self.people.after(work).await;
        Ok(())
    }

    /// The browser opened a link with `?t=`. The secret moves into the cookie, and the answer sends the browser to the
    /// same page without it: it must not stay in the address, in the history or in a log. Opening uses nothing up.
    /// `None`: this link does nothing any more, or never did. The browser keeps what it has begun.
    pub async fn open_link(
        &self,
        kind: Begun,
        stranger: &Stranger,
        secret: &str,
    ) -> Result<Option<SetCookie>, StoreError> {
        if secret.len() != stranger::SECRET || !secret.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Ok(None);
        }
        let secret = Secret::new(secret.to_owned());
        let works = self.link_works(kind, secret.clone()).await?;
        Ok(works.then(|| stranger.begin(kind, secret)))
    }

    /// Whether the link that this browser has opened still does something.
    pub async fn has_link(&self, kind: Begun, stranger: &Stranger) -> Result<bool, StoreError> {
        match stranger.secret(kind).cloned() {
            Some(secret) => self.link_works(kind, secret).await,
            None => Ok(false),
        }
    }

    async fn link_works(&self, kind: Begun, secret: Secret<String>) -> Result<bool, StoreError> {
        self.store
            .read(move |c| {
                Ok(match kind {
                    Begun::Reset => read_link(c, &secret)?.is_some(),
                    Begun::Undo => address::undo_works(c, &secret)?,
                    Begun::KeepCode => lost_codes::keeps(c, &secret)?.is_some(),
                    // These begin with a form, never with a link.
                    Begun::SignUp | Begun::SignIn => false,
                })
            })
            .await
    }

    /// Names the opened link inside the form of its page, without giving the secret away. The cookie follows the newest
    /// link, and a link on any website can open another one meanwhile: such a form must not act for another account.
    pub fn link_mark(&self, kind: Begun, stranger: &Stranger) -> String {
        stranger.secret(kind).map_or_else(String::new, |secret| forms::token(&self.store.vault(), &marked(secret)))
    }

    /// Whether the form belongs to the link that this browser opened last.
    pub fn is_same_link(&self, kind: Begun, stranger: &Stranger, mark: &str) -> bool {
        let is_right = |secret| forms::check_token(&self.store.vault(), &marked(secret), mark).is_ok();
        stranger.secret(kind).is_some_and(is_right)
    }

    /// What the reset page shows. `None`: the link no longer works.
    pub async fn reset_page(&self, stranger: &Stranger) -> Result<Option<ResetPage>, StoreError> {
        let Some(secret) = stranger.secret(Begun::Reset).cloned() else { return Ok(None) };
        let link = self.store.read(move |c| read_link(c, &secret)).await?;
        Ok(link.map(|link| ResetPage { purpose: link.purpose, username: link.username }))
    }

    /// Sets the password that was chosen (PAR-028, PAR-296). Everything that was signed in is signed out, but the second factor stays on:
    /// a mailbox alone never removes it. Nobody is signed in by this. Returns the cookies to set.
    pub async fn reset_password(
        &self,
        stranger: &Stranger,
        new: &Secret<String>,
        net: &Network,
    ) -> Result<Vec<SetCookie>, PasswordError> {
        let secret = stranger.secret(Begun::Reset).cloned().ok_or(PasswordError::DeadLink)?;
        let asked = secret.clone();
        let link = self.store.read(move |c| read_link(c, &asked)).await?.ok_or(PasswordError::DeadLink)?;
        let hash = self.new_password(Line::Customers, new, &link.username, &link.email).await?;
        let net = net.clone();
        let ended = self
            .store
            .write(move |tx| {
                // Used up or replaced while the password was hashed?
                let Link { user, purpose, .. } = read_link(tx, &secret)?.ok_or(PasswordError::DeadLink)?;
                set_password(tx, user, &hash, kind::PASSWORD_RESET, Some(&net))?;
                session::end_all(tx, user, None, EndReason::Password)?;
                factor::end_pauses(tx, user)?;
                if purpose == ResetPurpose::Reset {
                    programs::end_all(tx, user, "password reset")?;
                }
                Ok::<_, PasswordError>(attempts::forget(tx, user)?)
            })
            .await?;
        self.forget_attempts(&ended);
        Ok(vec![stranger.end(Begun::Reset), cookie::clear(cookie::SESSION)])
    }
}

/// Never the name of a session or of a visitor, whose tokens are made in the same way.
fn marked(secret: &Secret<String>) -> String {
    format!("link|{}", secret.expose())
}

fn minutes(minutes: u32) -> Duration {
    Duration::from_secs(u64::from(minutes) * 60)
}

/// Stores the password, writes the event and tells the owner.
fn set_password(
    tx: &Tx,
    user: UserId,
    hash: &Secret<String>,
    kind: &str,
    net: Option<&Network>,
) -> Result<(), StoreError> {
    let sealed = seal_password(tx, user, hash)?;
    tx.prepare_cached("UPDATE users SET password_enc = ?2, password_changed_at = ?3, must_reset = 0 WHERE id = ?1")?
        .execute((user, sealed, tx.now()))?;
    // The link that was used, and any other one, is worth nothing now.
    tx.prepare_cached("UPDATE password_resets SET used_at = ?2 WHERE user_id = ?1 AND used_at IS NULL")?
        .execute((user, tx.now()))?;
    events::event(tx, user, kind, net, &json!({}))?;
    let dedupe = format!("password_changed:{}:{}", user.0, tx.now().get());
    outbox::push(tx, To::Customer(user), &Notice::PasswordChanged { at: tx.now() }, &dedupe)?;
    Ok(())
}

/// Whether another link may go out. A network that asks too often gets no counter for the addresses it names, or it could
/// push out those of other people.
fn may_send(throttles: &Throttles, net: &str, email: &str, now: Ms) -> bool {
    throttles.take(&format!("forgot:net:{net}"), throttle::FORGOT_POSTS, now).is_ok()
        && throttles.take(&format!("forgot:to:{email}"), throttle::FORGOT_MAILS, now).is_ok()
}

/// Makes a link; older ones of the same customer stop working.
pub(super) fn make_link(
    tx: &Tx,
    user: UserId,
    purpose: ResetPurpose,
    ip: &str,
    valid: Duration,
) -> Result<Secret<String>, StoreError> {
    let secret = stranger::new_secret();
    tx.prepare_cached("UPDATE password_resets SET used_at = ?2 WHERE user_id = ?1 AND used_at IS NULL")?
        .execute((user, tx.now()))?;
    tx.prepare_cached(
        "INSERT INTO password_resets (secret_hash, user_id, purpose, ip, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute((For::Reset.hash(tx, &secret), user, purpose, ip, tx.now(), tx.now().plus(valid)))?;
    Ok(secret)
}

/// A link that lets a customer whom an operator has made, or who was imported, choose the first password. Show it once:
/// nobody can read it again.
#[derive(Clone, Debug)]
pub struct PasswordLink {
    /// `https://<site>/reset?t=…`
    pub link: Secret<String>,
    pub expires_at: Ms,
}

/// Makes that link; a newer one replaces it. `None`: the account has been used, so its customer asks for a reset on the
/// website, and nobody of the house can choose a password for it (35-security.md 6).
pub(crate) fn first_password_link(tx: &Tx, site: &Origin, user: UserId) -> Result<Option<PasswordLink>, StoreError> {
    let sql = "SELECT password_enc IS NULL AND last_sign_in_at IS NULL AND state <> 'erased' FROM users WHERE id = ?1";
    if !tx.prepare_cached(sql)?.query_row([user], |r| r.get(0))? {
        return Ok(None);
    }
    let secret = make_link(tx, user, ResetPurpose::Set, "", FIRST_PASSWORD)?;
    Ok(Some(PasswordLink { link: reset_link(site, &secret), expires_at: tx.now().plus(FIRST_PASSWORD) }))
}

fn reset_link(site: &Origin, secret: &Secret<String>) -> Secret<String> {
    Secret::new(site.at(&format!("/reset?t={}", secret.expose())))
}

/// A link that still works.
struct Link {
    user: UserId,
    purpose: ResetPurpose,
    username: String,
    email: String,
}

fn read_link(c: &Conn, secret: &Secret<String>) -> Result<Option<Link>, StoreError> {
    let sql = "SELECT u.id, u.username, r.purpose FROM password_resets r JOIN users u ON u.id = r.user_id
               WHERE r.secret_hash = ?1 AND r.used_at IS NULL AND r.expires_at > ?2 AND u.state <> 'erased'";
    let mut statement = c.prepare_cached(sql)?;
    let row: Option<(UserId, String, ResetPurpose)> = For::Reset.find(c, secret, |hash| {
        Ok(statement.query_row((hash, c.now()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?)
    })?;
    let Some((user, username, purpose)) = row else { return Ok(None) };
    let email = email_of(c, user)?.map(|email| email.expose().clone()).unwrap_or_default();
    Ok(Some(Link { user, purpose, username, email }))
}

/// The customer with this confirmed address, unless the account is gone.
fn who_has(c: &Conn, email: &str) -> Result<Option<UserId>, StoreError> {
    let sql = "SELECT id FROM users WHERE email_key = ?1 AND email_verified_at IS NOT NULL AND state <> 'erased'";
    let hash = c.vault().mac(Domain::Email, email.as_bytes());
    Ok(c.prepare_cached(sql)?.query_row([hash], |r| r.get(0)).optional()?)
}

/// The address of a customer, opened.
pub(super) fn email_of(c: &Conn, user: UserId) -> Result<Option<Secret<String>>, StoreError> {
    let sql = "SELECT email_enc FROM users WHERE id = ?1";
    let sealed: Option<Option<Vec<u8>>> = c.prepare_cached(sql)?.query_row([user], |r| r.get(0)).optional()?;
    let place = places::user_email(user);
    sealed.flatten().map(|sealed| c.open_sealed_text(Purpose::Customer, &place, &sealed)).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_network_that_asks_too_often_fills_no_counters_of_others() {
        let (throttles, now) = (Throttles::new(), Ms::new(1_798_009_200_000));
        let sent = (0..100).filter(|n| may_send(&throttles, "203.0.113.1", &format!("x{n}@example.org"), now)).count();
        assert_eq!(sent, 10);
        let count =
            |email: &str| throttles.open().look(&format!("forgot:to:{email}"), throttle::FORGOT_MAILS, now).fails;
        assert_eq!((count("x9@example.org"), count("x10@example.org")), (1, 0));
        let to_budi = (0..5).filter(|n| may_send(&throttles, &format!("198.51.100.{n}"), "budi@example.com", now));
        assert_eq!(to_budi.count(), 3);
    }
}
