//! When the app and the recovery codes are both lost, support can ask for the removal of the second factor. That takes 72
//! hours, and a mail at the start and one after 48 hours hold a link that stops it: a mailbox or a friendly voice on the
//! phone is never enough to get in.

use std::time::Duration;

use blance_common::{Ms, Origin, Secret, UserId};
use blance_shapes::{Notice, Private};
use blance_store::names::Subject;
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use blance_vault::{Domain, same};
use data_encoding::BASE64URL_NOPAD;
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::events::{self, kind};
use super::factor::{FactorError, is_on, remove};
use super::lookup::For;
use super::session::{self, EndReason};
use super::stranger::{Begun, Stranger};
use crate::Accounts;

/// The page behind the link that keeps the second factor.
pub const KEEP_PATH: &str = "/login/keep-codes";
/// How long support has to wait before a lost second factor is removed.
const REMOVAL: Duration = Duration::from_secs(72 * 60 * 60);
/// So long before the end the second mail goes out.
const REMINDER: Duration = Duration::from_secs(24 * 60 * 60);

/// Support begins the removal of a customer's second factor. Returns when it will happen. The caller has checked the
/// operator's own code and writes the line in the operators' log in the same transaction.
pub(crate) fn begin_code_removal(tx: &Tx, site: &Origin, user: UserId, by: &str) -> Result<Ms, FactorError> {
    if !is_on(tx, Subject::User, user.0)? {
        return Err(FactorError::NotOn);
    }
    let on = tx.now().plus(REMOVAL);
    tx.prepare_cached("UPDATE totp SET reset_after = ?2, reset_by = ?3 WHERE subject = 'user' AND subject_id = ?1")?
        .execute((user, on, by))?;
    events::event(tx, user, kind::TOTP_REMOVAL_ASKED, None, &json!({"on": on}))?;
    tell_of_removal(tx, site, user, on, 1)?;
    Ok(on)
}

/// One of the two mails with the link that stops the removal. Both hold the same link.
fn tell_of_removal(tx: &Tx, site: &Origin, user: UserId, on: Ms, number: u8) -> Result<(), StoreError> {
    let secret = stop_secret(tx, user, on)?;
    tx.prepare_cached("UPDATE totp SET reset_stop_hash = ?2 WHERE subject = 'user' AND subject_id = ?1")?
        .execute((user, For::KeepCodes.hash(tx, &secret)))?;
    let link = site.at(&format!("{KEEP_PATH}?t={}", secret.expose()));
    let notice = Notice::TotpRemoval { on, stop_link: Private(link) };
    outbox::push(tx, To::Customer(user), &notice, &format!("totp_removal:{}:{}:{number}", user.0, on.get()))?;
    Ok(())
}

/// The removal does not happen: the customer stopped it with the link in a mail, or an operator took it back. `false`: none
/// was running.
pub(crate) fn stop_code_removal(tx: &Tx, user: UserId) -> Result<bool, StoreError> {
    let sql = "UPDATE totp SET reset_after = NULL, reset_by = NULL, reset_stop_hash = NULL
               WHERE subject = 'user' AND subject_id = ?1 AND reset_after IS NOT NULL";
    let is_stopped = tx.prepare_cached(sql)?.execute([user])? == 1;
    if is_stopped {
        events::event(tx, user, kind::TOTP_REMOVAL_STOPPED, None, &json!({}))?;
    }
    Ok(is_stopped)
}

/// The customer whose second factor this link keeps, while its removal is running.
pub(super) fn keeps(c: &Conn, secret: &Secret<String>) -> Result<Option<UserId>, StoreError> {
    let sql = "SELECT subject_id FROM totp WHERE reset_stop_hash = ?1 AND subject = 'user'";
    let mut look = c.prepare_cached(sql)?;
    For::KeepCodes.find(c, secret, |hash| Ok(look.query_row([hash], |r| r.get(0)).optional()?))
}

impl Accounts {
    /// The customer opened the link in one of those mails and pressed the button: the second factor stays.
    pub async fn keep_codes(&self, stranger: &Stranger) -> Result<(), FactorError> {
        let secret = stranger.secret(Begun::KeepCode).cloned().ok_or(FactorError::DeadLink)?;
        self.store
            .write(move |tx| {
                stop_code_removal(tx, keeps(tx, &secret)?.ok_or(FactorError::DeadLink)?)?;
                Ok(())
            })
            .await
    }

    /// Sends the second mails and removes what has waited long enough. A job does it every minute.
    pub(crate) async fn remove_lost_codes(&self) -> Result<(), StoreError> {
        let sql = "SELECT subject_id, reset_after FROM totp WHERE subject = 'user' AND reset_after <= ?1 LIMIT 500";
        let soon = self.store.now().plus(REMINDER);
        let waiting: Vec<(UserId, Ms)> = self
            .store
            .read(move |c| {
                let mut statement = c.prepare_cached(sql)?;
                let rows = statement.query_map([soon], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok::<_, StoreError>(rows.collect::<Result<_, _>>()?)
            })
            .await?;
        for (user, on) in waiting {
            let site = self.config.site.clone();
            self.store
                .write(move |tx| {
                    let sql = "SELECT EXISTS (SELECT 1 FROM totp WHERE subject = 'user' AND subject_id = ?1 AND reset_after = ?2)";
                    if !tx.prepare_cached(sql)?.query_row((user, on), |r| r.get::<_, bool>(0))? {
                        return Ok(());
                    }
                    if on > tx.now() {
                        return tell_of_removal(tx, &site, user, on, 2);
                    }
                    remove(tx, Subject::User, user.0)?;
                    session::end_all(tx, user, None, EndReason::SecondFactor)?;
                    events::event(tx, user, kind::TOTP_OFF, None, &json!({ "by": "support" }))?;
                    let dedupe = format!("totp_off:{}:{}", user.0, on.get());
                    outbox::push(tx, To::Customer(user), &Notice::TotpOff { at: tx.now() }, &dedupe)?;
                    Ok::<_, StoreError>(())
                })
                .await?;
        }
        Ok(())
    }
}

/// The secret of the link in both mails. It is worked out, not stored: the second mail can say it again although the
/// database knows only its hash. When our key has changed between the mails, the older key still gives the same one.
fn stop_secret(tx: &Tx, user: UserId, on: Ms) -> Result<Secret<String>, StoreError> {
    let sql = "SELECT reset_stop_hash FROM totp WHERE subject = 'user' AND subject_id = ?1";
    let stored: Option<Vec<u8>> = tx.prepare_cached(sql)?.query_row([user], |r| r.get(0))?;
    let text = format!("stop-removal|{}|{}", user.0, on.get());
    let vault = tx.vault();
    let mut newest = None;
    for mac in vault.macs(Domain::OneTimeCode, text.as_bytes()) {
        // Letters and digits only, as every secret in a link.
        let letters = BASE64URL_NOPAD.encode(&mac).replace(|c: char| !c.is_ascii_alphanumeric(), "0");
        let secret = Secret::new(letters);
        let is_sent = |hash: [u8; 32]| Ok(stored.as_ref().filter(|stored| same(&hash, stored)).map(drop));
        if For::KeepCodes.find(tx, &secret, is_sent)?.is_some() {
            return Ok(secret);
        }
        newest.get_or_insert(secret);
    }
    newest.ok_or(StoreError::NotFound("a key for links"))
}
