//! The e-mail address of an account: the first one of an imported customer, a change, and the way back.
//!
//! A new address counts only after a code that was sent to it. The old one gets a link that works for 7 days and brings
//! everything back, because whoever takes over an account begins with the address.

use std::time::Duration;

use blance_common::{Ms, Network, Secret, UserId, random_base62};
use blance_shapes::{Notice, Private};
use blance_store::names::{ProofPurpose, ResetPurpose};
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::{Domain, Purpose, same};
use serde_json::json;

use super::cookie::{self, SetCookie};
use super::events::{self, kind};
use super::factor::CONFIRMED_MINUTES;
use super::lookup::For;
use super::mail::{LetterState, MailState, letter_state};
use super::newcomer::{is_barred, is_email_taken};
use super::password::{email_of, make_link};
use super::session::{self, EndReason};
use super::stranger::{self, Begun, Stranger};
use super::{mail_code, rules, throttle};
use crate::house::programs;
use crate::{Accounts, Visit};

const UNDO: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Why the address stays as it is.
#[derive(Debug, thiserror::Error)]
pub enum EmailError {
    /// Show the field for the password or a code, call [`Accounts::confirm`], and try again.
    #[error("Confirm it's you first.")]
    ConfirmFirst,
    #[error("Enter a full e-mail address, such as name@example.com.")]
    Address,
    #[error("This is already the address of your account.")]
    Same,
    #[error("We cannot send mail at the moment. Try again later.")]
    NoMail,
    #[error("You can send a new code in {0} seconds.")]
    TooSoon(u64),
    #[error("Too many codes were sent. Try again in an hour.")]
    TooMany,
    /// No code waits, or it is too old or was tried too often.
    #[error("That code no longer works. Send a new one.")]
    CodeOver,
    #[error("That code is wrong.")]
    WrongCode,
    #[error("This link no longer works.")]
    DeadLink,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for EmailError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// An address that waits for its code.
#[derive(Clone, Debug)]
pub struct EmailWaiting {
    pub email: Secret<String>,
    pub letter: LetterState,
    pub tries_left: u32,
    pub code_until: Ms,
    pub send_again_at: Ms,
}

impl Accounts {
    /// Sends a code to a new address. The same call sends it again after a minute.
    pub async fn change_email(&self, visit: &Visit, email: &str) -> Result<(), EmailError> {
        if self.mail_state().await? != MailState::Working {
            return Err(EmailError::NoMail);
        }
        let email = rules::email(email).ok_or(EmailError::Address)?;
        let (user, session, now) = (visit.customer.user, visit.session.clone(), self.store.now());
        // Also for the first address of an imported customer: it can reset the password, so a copied cookie is not enough.
        // Right after signing in the confirmation is still fresh, and nobody is asked twice.
        if !visit.confirmed(now, CONFIRMED_MINUTES) {
            return Err(EmailError::ConfirmFirst);
        }
        let (proven, waiting) =
            self.store.read(move |c| Ok::<_, StoreError>((proven_email(c, user)?, Proof::waiting(c, user)?))).await?;
        if proven.as_ref().is_some_and(|own| *own.expose() == email) {
            return Err(EmailError::Same);
        }
        if let Some(seconds) = waiting.and_then(|proof| mail_code::too_soon(proof.created_at, now)) {
            return Err(EmailError::TooSoon(seconds));
        }
        let throttles = &self.people.throttles;
        let mine = throttles.count(&format!("codes:by:{}", user.0), throttle::CODE_MAILS, now);
        let there = throttles.count(&format!("codes:{email}"), throttle::CODE_MAILS, now);
        if mine.fails.max(there.fails) > throttle::CODE_MAILS.most {
            return Err(EmailError::TooMany);
        }
        let purpose = if proven.is_some() { ProofPurpose::Change } else { ProofPurpose::Confirm };
        self.store
            .write(move |tx| {
                session::must_run(tx, &session)?;
                ask_for_code(tx, user, purpose, &email)
            })
            .await?;
        Ok(())
    }

    /// The address that waits for its code, if there is one.
    pub async fn email_waiting(&self, visit: &Visit) -> Result<Option<EmailWaiting>, StoreError> {
        let user = visit.customer.user;
        self.store
            .read(move |c| {
                let Some(proof) = Proof::waiting(c, user)? else { return Ok(None) };
                Ok(Some(EmailWaiting {
                    letter: letter_state(c, &proof.dedupe(), proof.created_at)?,
                    tries_left: mail_code::TRIES.saturating_sub(proof.tries),
                    code_until: proof.expires_at,
                    send_again_at: mail_code::again_at(proof.created_at),
                    email: proof.email,
                }))
            })
            .await
    }

    /// The code from the new address: from now on mails go there. The old address gets the link back.
    pub async fn confirm_email(&self, visit: &Visit, typed: &str) -> Result<(), EmailError> {
        if !visit.confirmed(self.store.now(), CONFIRMED_MINUTES) {
            return Err(EmailError::ConfirmFirst);
        }
        let (typed, visit, site) = (mail_code::typed(typed), visit.clone(), self.config.site.clone());
        self.store
            .write(move |tx| {
                session::must_run(tx, &visit.session)?;
                let user = visit.customer.user;
                let proof = Proof::waiting(tx, user)?.filter(|proof| proof.tries < mail_code::TRIES);
                let proof = proof.ok_or(EmailError::CodeOver)?;
                let email = proof.email.expose();
                if !proof.is_right(tx, &typed) || proof.is_taken || is_of_somebody_else(tx, user, email)? {
                    tx.prepare_cached("UPDATE email_proofs SET tries = tries + 1 WHERE id = ?1")?
                        .execute([&proof.id])?;
                    // A value, not an error: the count must be written.
                    return Ok(Err(EmailError::WrongCode));
                }
                tx.prepare_cached("UPDATE email_proofs SET used_at = ?2 WHERE id = ?1")?
                    .execute((&proof.id, tx.now()))?;
                // Whoever has an address that was never proven gets no way into this account.
                let old = proven_email(tx, user)?;
                store_email(tx, user, email)?;
                events::event(tx, user, kind::EMAIL_CHANGED, Some(&visit.network), &json!({}))?;
                if let Some(old) = old {
                    let secret = stranger::new_secret();
                    let id = add_proof(
                        tx,
                        user,
                        ProofPurpose::Undo,
                        old.expose(),
                        false,
                        &For::Undo.hash(tx, &secret),
                        UNDO,
                    )?;
                    let link = Private(site.at(&format!("/email/undo?t={}", secret.expose())));
                    let notice = Notice::EmailChanged { new_masked: rules::masked(email), undo_link: link };
                    outbox::push(
                        tx,
                        To::Address { user: Some(user), email: old.expose() },
                        &notice,
                        &format!("email_changed:{id}"),
                    )?;
                }
                Ok::<_, EmailError>(Ok(()))
            })
            .await?
    }

    /// The address that the link in the browser would bring back, masked. `None`: the link no longer works.
    pub async fn undo_page(&self, stranger: &Stranger) -> Result<Option<String>, StoreError> {
        let Some(secret) = stranger.secret(Begun::Undo).cloned() else { return Ok(None) };
        let proof = self.store.read(move |c| Proof::undo(c, &secret)).await?;
        Ok(proof.map(|proof| rules::masked(proof.email.expose())))
    }

    /// Brings the old address back, ends every sign-in, and asks for a new password: whoever changed the address may know
    /// the old one. Returns the cookies to set; then send the browser to `/reset`, where the password can be chosen at once.
    pub async fn undo_email(&self, stranger: &Stranger, net: &Network) -> Result<Vec<SetCookie>, EmailError> {
        let secret = stranger.secret(Begun::Undo).cloned().ok_or(EmailError::DeadLink)?;
        let net = net.clone();
        let reset = self
            .store
            .write(move |tx| {
                let proof = Proof::undo(tx, &secret)?.ok_or(EmailError::DeadLink)?;
                let user = proof.user;
                // This link and every one that came after it: a later address must not come back either.
                tx.prepare_cached(
                    "UPDATE email_proofs SET used_at = ?2 WHERE user_id = ?1 AND used_at IS NULL AND created_at >= ?3",
                )?
                .execute((user, tx.now(), proof.created_at))?;
                store_email(tx, user, proof.email.expose())?;
                tx.prepare_cached("UPDATE users SET must_reset = 1 WHERE id = ?1")?.execute([user])?;
                session::end_all(tx, user, None, EndReason::EmailRestored)?;
                programs::end_all(tx, user, "e-mail address restored")?;
                events::event(tx, user, kind::EMAIL_RESTORED, Some(&net), &json!({}))?;
                let valid = Duration::from_secs(30 * 60);
                Ok::<_, EmailError>(make_link(tx, user, ResetPurpose::Reset, &net.ip.to_string(), valid)?)
            })
            .await?;
        let stranger = stranger.without(Begun::Undo);
        Ok(vec![stranger.begin(Begun::Reset, reset), cookie::clear(cookie::SESSION)])
    }
}

/// A row of `email_proofs` that can still be used.
struct Proof {
    id: String,
    user: UserId,
    email: Secret<String>,
    is_taken: bool,
    hash: Vec<u8>,
    tries: u32,
    created_at: Ms,
    expires_at: Ms,
}

const PROOF: &str = "SELECT id, user_id, email_enc, taken, secret_hash, tries, created_at, expires_at FROM email_proofs
                     WHERE used_at IS NULL AND expires_at > ?1";

impl Proof {
    fn read(c: &Conn, sql: &str, by: impl rusqlite::ToSql) -> Result<Option<Self>, StoreError> {
        let mut statement = c.prepare_cached(sql)?;
        let mut rows = statement.query((c.now(), by))?;
        let Some(r) = rows.next()? else { return Ok(None) };
        let (id, sealed): (String, Vec<u8>) = (r.get(0)?, r.get(2)?);
        let email = c.open_sealed_text(Purpose::Customer, &places::proof_email(&id), &sealed)?;
        Ok(Some(Self {
            id,
            user: r.get(1)?,
            email,
            is_taken: r.get(3)?,
            hash: r.get(4)?,
            tries: r.get(5)?,
            created_at: r.get(6)?,
            expires_at: r.get(7)?,
        }))
    }

    /// The newest address of a customer that waits for its code.
    fn waiting(c: &Conn, user: UserId) -> Result<Option<Self>, StoreError> {
        let sql =
            format!("{PROOF} AND user_id = ?2 AND purpose IN ('change', 'confirm') ORDER BY created_at DESC LIMIT 1");
        Self::read(c, &sql, user)
    }

    fn undo(c: &Conn, secret: &Secret<String>) -> Result<Option<Self>, StoreError> {
        let sql = format!("{PROOF} AND secret_hash = ?2 AND purpose = 'undo'");
        For::Undo.find(c, secret, |hash| Self::read(c, &sql, hash))
    }

    fn is_right(&self, c: &Conn, typed: &Secret<String>) -> bool {
        let text = code_text(&self.id, typed);
        c.vault().macs(Domain::OneTimeCode, text.expose().as_bytes()).any(|mac| same(&mac, &self.hash))
    }

    fn dedupe(&self) -> String {
        format!("email_code:{}", self.id)
    }
}

/// Whether this link would still bring an address back.
pub(super) fn undo_works(c: &Conn, secret: &Secret<String>) -> Result<bool, StoreError> {
    Ok(Proof::undo(c, secret)?.is_some())
}

fn code_text(id: &str, code: &Secret<String>) -> Secret<String> {
    Secret::new(format!("email|{id}|{}", code.expose()))
}

/// The address of an account, once a code has proven it. An operator who makes an account writes one down that nobody has
/// proven yet.
fn proven_email(c: &Conn, user: UserId) -> Result<Option<Secret<String>>, StoreError> {
    let sql = "SELECT email_verified_at IS NOT NULL FROM users WHERE id = ?1";
    let is_proven: bool = c.prepare_cached(sql)?.query_row([user], |r| r.get(0))?;
    if is_proven { email_of(c, user) } else { Ok(None) }
}

/// Whether this address cannot be given to this account. Its own one, that still waits for its first code, can.
fn is_of_somebody_else(c: &Conn, user: UserId, email: &str) -> Result<bool, StoreError> {
    if email_of(c, user)?.is_some_and(|own| *own.expose() == email) {
        return is_barred(c, email);
    }
    is_email_taken(c, email)
}

/// Writes the proof and queues the mail. An address that belongs to somebody else is treated the same, only that its mail
/// speaks of the account there and that no code is right.
fn ask_for_code(tx: &Tx, user: UserId, purpose: ProofPurpose, email: &str) -> Result<(), StoreError> {
    tx.prepare_cached(
        "DELETE FROM email_proofs WHERE user_id = ?1 AND purpose IN ('change', 'confirm') AND used_at IS NULL",
    )?
    .execute([user])?;
    let is_taken = is_of_somebody_else(tx, user, email)?;
    let (id, code) = (random_base62(22), mail_code::new());
    let hash = tx.vault().mac(Domain::OneTimeCode, code_text(&id, &code).expose().as_bytes());
    add_proof_as(tx, &id, user, purpose, email, is_taken, &hash, mail_code::VALID)?;
    if is_barred(tx, email)? {
        return Ok(());
    }
    let (reader, notice) = if is_taken {
        (None, Notice::SignupHaveAccount {})
    } else {
        (Some(user), Notice::EmailCode { code: Private(code.expose().clone()), minutes: mail_code::MINUTES })
    };
    outbox::push(tx, To::Address { user: reader, email }, &notice, &format!("email_code:{id}"))?;
    Ok(())
}

fn add_proof(
    tx: &Tx,
    user: UserId,
    purpose: ProofPurpose,
    email: &str,
    is_taken: bool,
    hash: &[u8; 32],
    valid: Duration,
) -> Result<String, StoreError> {
    let id = random_base62(22);
    add_proof_as(tx, &id, user, purpose, email, is_taken, hash, valid)?;
    Ok(id)
}

#[allow(clippy::too_many_arguments, reason = "one for each column")]
fn add_proof_as(
    tx: &Tx,
    id: &str,
    user: UserId,
    purpose: ProofPurpose,
    email: &str,
    is_taken: bool,
    hash: &[u8; 32],
    valid: Duration,
) -> Result<(), StoreError> {
    let sealed = tx.seal(Purpose::Customer, &places::proof_email(id), email.as_bytes())?;
    tx.prepare_cached(
        "INSERT INTO email_proofs (id, user_id, purpose, email_enc, email_key, taken, secret_hash, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?
    .execute(rusqlite::params![
        id,
        user,
        purpose,
        sealed,
        tx.vault().mac(Domain::Email, email.as_bytes()),
        is_taken,
        hash,
        tx.now(),
        tx.now().plus(valid),
    ])?;
    Ok(())
}

fn store_email(tx: &Tx, user: UserId, email: &str) -> Result<(), StoreError> {
    let sealed = tx.seal(Purpose::Customer, &places::user_email(user), email.as_bytes())?;
    tx.prepare_cached("UPDATE users SET email_enc = ?2, email_key = ?3, email_verified_at = ?4 WHERE id = ?1")?
        .execute((user, sealed, tx.vault().mac(Domain::Email, email.as_bytes()), tx.now()))?;
    Ok(())
}
