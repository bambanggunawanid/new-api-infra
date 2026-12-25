//! How support helps somebody back into an account, without a way to take one over (35-security.md 6).

use blance_common::{Id, Ms, Usr};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::Subject;
use crate::Accounts;
use crate::house::OpsError;
use crate::house::operators::{By, Told, needed_note};
use crate::people::{FactorError, PasswordLink, begin_code_removal, first_password_link, stop_code_removal};

impl Accounts {
    /// Makes a new link for the first password, while the account has never had one and nobody has signed in. For every
    /// other account the customer asks for a reset on the website.
    pub async fn new_password_link(&self, by: By, id: Id<Usr>, note: String) -> Result<PasswordLink, OpsError> {
        let site = self.config.site.clone();
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?.alive()?;
            let link = first_password_link(tx, &site, subject.user)?.ok_or_else(|| {
                OpsError::refused("This account has a password already. The customer can reset it on the website.")
            })?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            subject.log(tx, acting, "customer.password_link", Told::default().noted(note))?;
            Ok(link)
        })
        .await
    }

    /// Starts the removal of a lost second factor. It happens after 72 hours; mails now and after 48 hours carry a link that
    /// stops it. Needs a fresh code and a note about how the person was recognised. Returns when it will happen.
    pub async fn start_totp_removal(&self, by: By, id: Id<Usr>, note: String) -> Result<Ms, OpsError> {
        let site = self.config.site.clone();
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
            let on = begin_code_removal(tx, &site, subject.user, &acting.name()).map_err(|error| match error {
                FactorError::Store(error) => OpsError::Store(error),
                other => OpsError::refused(other.to_string()),
            })?;
            subject.log(tx, acting, "customer.totp_removal_started", Told::new(json!({"on": on})).noted(note))?;
            Ok(on)
        })
        .await
    }

    /// An operator takes the removal back. That only protects the account, so everybody may.
    pub async fn cancel_totp_removal(&self, by: By, id: Id<Usr>, note: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?;
            if !stop_code_removal(tx, subject.user)? {
                return Err(OpsError::refused("No removal is running for this account."));
            }
            let note = needed_note(tx, Some(subject.user), &note)?;
            subject.log(tx, acting, "customer.totp_removal_stopped", Told::default().noted(note))
        })
        .await
    }
}
