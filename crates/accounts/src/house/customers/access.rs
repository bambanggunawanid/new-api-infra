//! How support helps somebody back into an account, without a way to take one over (35-security.md 6).

use std::time::Duration;

use blance_common::{Id, Ms, Origin, Secret, UserId, Usr, random_base62};
use blance_shapes::{Notice, Private};
use blance_store::outbox::{self, To};
use blance_store::{StoreError, Tx};
use blance_vault::Domain;
use data_encoding::BASE64URL_NOPAD;
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::Subject;
use crate::Accounts;
use crate::house::OpsError;
use crate::house::events::{event, kind};
use crate::house::operators::{By, Told, needed_note};

/// The first password can be set for this long.
const LINK_LIFE: Duration = Duration::from_secs(72 * 60 * 60);
/// Between the request to remove a second factor and its removal.
const REMOVAL_WAIT: Duration = Duration::from_secs(72 * 60 * 60);

/// A link that sets the first password. It works once.
#[derive(Clone, Debug)]
pub struct PasswordLink {
    /// `https://<site>/reset?t=…`
    pub link: Secret<String>,
    pub expires_at: Ms,
}

/// Makes the link. Older ones for the same customer stop working. `password_resets.secret_hash` is
/// `mac(OneTimeCode, reset|<the value of t>)`, as for the links that a customer asks for.
pub(super) fn password_link(tx: &Tx, site: &Origin, user: UserId) -> Result<PasswordLink, OpsError> {
    tx.prepare_cached("DELETE FROM password_resets WHERE user_id = ?1 AND used_at IS NULL")?.execute([user])?;
    let (token, expires_at) = (random_base62(43), tx.now().plus(LINK_LIFE));
    tx.prepare_cached(
        "INSERT INTO password_resets (secret_hash, user_id, purpose, ip, created_at, expires_at)
         VALUES (?1, ?2, 'set', '', ?3, ?4)",
    )?
    .execute((
        tx.vault().mac(Domain::OneTimeCode, format!("reset|{token}").as_bytes()),
        user,
        tx.now(),
        expires_at,
    ))?;
    Ok(PasswordLink { link: Secret::new(site.at(&format!("/reset?t={token}"))), expires_at })
}

/// Notes the removal and sends the first mail with the link that stops it. The second mail and the removal itself are a job
/// of the other half of this crate, and so is the page behind the link; both work out the same link from these facts.
fn begin_removal(tx: &Tx, site: &Origin, user: UserId, by: &str) -> Result<Ms, StoreError> {
    let on = tx.now().plus(REMOVAL_WAIT);
    let text = format!("stop-removal|{}|{}", user.0, on.get());
    let secret: String = BASE64URL_NOPAD
        .encode(&tx.vault().mac(Domain::OneTimeCode, text.as_bytes()))
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '0' })
        .collect();
    let hash = tx.vault().mac(Domain::OneTimeCode, format!("keep|{secret}").as_bytes());
    tx.prepare_cached(
        "UPDATE totp SET reset_after = ?2, reset_by = ?3, reset_stop_hash = ?4 WHERE subject = 'user' AND subject_id = ?1",
    )?
    .execute((user, on, by, hash))?;
    event(tx, user, kind::TOTP_REMOVAL_ASKED, None, &json!({"on": on}))?;
    let stop_link = Private(site.at(&format!("/login/keep-codes?t={secret}")));
    let dedupe = format!("totp_removal:{}:{}:1", user.0, on.get());
    outbox::push(tx, To::Customer(user), &Notice::TotpRemoval { on, stop_link }, &dedupe)?;
    Ok(on)
}

impl Accounts {
    /// Makes a new link for the first password, while the account has never had one and nobody has signed in. For every
    /// other account the customer asks for a reset on the website.
    pub async fn new_password_link(&self, by: By, id: Id<Usr>, note: String) -> Result<PasswordLink, OpsError> {
        let site = self.house.config.site.clone();
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?.alive()?;
            let sql = "SELECT password_enc IS NULL AND last_sign_in_at IS NULL FROM users WHERE id = ?1";
            if !tx.prepare_cached(sql)?.query_row([subject.user], |r| r.get::<_, bool>(0))? {
                return Err(OpsError::refused(
                    "This account has a password already. The customer can reset it on the website.",
                ));
            }
            let note = needed_note(tx, Some(subject.user), &note)?;
            let link = password_link(tx, &site, subject.user)?;
            subject.log(tx, acting, "customer.password_link", Told::default().noted(note))?;
            Ok(link)
        })
        .await
    }

    /// Starts the removal of a lost second factor. It happens after 72 hours; mails now and after 48 hours carry a link that
    /// stops it. Needs a fresh code and a note about how the person was recognised. Returns when it will happen.
    pub async fn start_totp_removal(&self, by: By, id: Id<Usr>, note: String) -> Result<Ms, OpsError> {
        let site = self.house.config.site.clone();
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?.alive()?;
            let sql =
                "SELECT reset_after FROM totp WHERE subject = 'user' AND subject_id = ?1 AND confirmed_at IS NOT NULL";
            let running: Option<Option<Ms>> =
                tx.prepare_cached(sql)?.query_row([subject.user], |r| r.get(0)).optional()?;
            match running {
                None => return Err(OpsError::refused("This account has no second factor.")),
                Some(Some(_)) => return Err(OpsError::refused("The removal has started already.")),
                Some(None) => {}
            }
            // Without an address nobody could stop it, and the real owner would never hear of it.
            let sql = "SELECT email_verified_at IS NOT NULL AND email_enc IS NOT NULL FROM users WHERE id = ?1";
            if !tx.prepare_cached(sql)?.query_row([subject.user], |r| r.get::<_, bool>(0))? {
                return Err(OpsError::refused("This account has no confirmed address, so nobody could be warned."));
            }
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            let on = begin_removal(tx, &site, subject.user, &acting.name())?;
            subject.log(tx, acting, "customer.totp_removal_started", Told::new(json!({"on": on})).noted(note))?;
            Ok(on)
        })
        .await
    }

    /// An operator takes the removal back.
    pub async fn cancel_totp_removal(&self, by: By, id: Id<Usr>, note: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?;
            let sql = "UPDATE totp SET reset_after = NULL, reset_by = NULL, reset_stop_hash = NULL
                       WHERE subject = 'user' AND subject_id = ?1 AND reset_after IS NOT NULL";
            if tx.prepare_cached(sql)?.execute([subject.user])? == 0 {
                return Err(OpsError::refused("No removal is running for this account."));
            }
            event(tx, subject.user, kind::TOTP_REMOVAL_STOPPED, None, &json!({}))?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            subject.log(tx, acting, "customer.totp_removal_stopped", Told::default().noted(note))
        })
        .await
    }
}
