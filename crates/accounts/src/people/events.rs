//! Security events: what happened to an account, for its owner and for support. Kept 90 days.

use blance_common::{Country, Ms, Network, UserId};
use blance_store::{Conn, StoreError, Tx};
use serde_json::Value;

use super::{browser, countries};
use crate::{Accounts, Customer};

/// The events of this half. Keys, devices and Telegram write their own.
pub(crate) mod kind {
    pub(crate) const SIGNED_UP: &str = "signed_up";
    pub(crate) const SIGNED_IN: &str = "signed_in";
    pub(crate) const SIGN_IN_ATTACK: &str = "sign_in_attack";
    pub(crate) const WRONG_CODES: &str = "wrong_codes";
    pub(crate) const SESSION_REUSED: &str = "session_reused";
    pub(crate) const SESSIONS_ENDED: &str = "sessions_ended";
    pub(crate) const PASSWORD_CHANGED: &str = "password_changed";
    pub(crate) const PASSWORD_RESET: &str = "password_reset";
    pub(crate) const EMAIL_CHANGED: &str = "email_changed";
    pub(crate) const EMAIL_RESTORED: &str = "email_restored";
    pub(crate) const TOTP_ON: &str = "totp_on";
    pub(crate) const TOTP_OFF: &str = "totp_off";
    pub(crate) const TOTP_REMOVAL_ASKED: &str = "totp_removal_asked";
    pub(crate) const TOTP_REMOVAL_STOPPED: &str = "totp_removal_stopped";
    pub(crate) const RECOVERY_CODE_USED: &str = "recovery_code_used";
    pub(crate) const RECOVERY_CODES_MADE: &str = "recovery_codes_made";
    pub(crate) const EXPORT_MADE: &str = "export_made";
    pub(crate) const CLOSING: &str = "account_closing";
    pub(crate) const REOPENED: &str = "account_reopened";
}

/// What a person reads. A kind of another part of the crate, or of a newer server, is shown with its own words.
pub fn words(kind: &str) -> String {
    let words = match kind {
        kind::SIGNED_UP => "Account created",
        kind::SIGNED_IN => "Signed in",
        kind::SIGN_IN_ATTACK => "Many wrong passwords",
        kind::WRONG_CODES => "Right password, wrong codes",
        kind::SESSION_REUSED => "A copied session was ended",
        kind::SESSIONS_ENDED => "Other sessions signed out",
        kind::PASSWORD_CHANGED => "Password changed",
        kind::PASSWORD_RESET => "New password by a link",
        kind::EMAIL_CHANGED => "E-mail address changed",
        kind::EMAIL_RESTORED => "Old e-mail address restored",
        kind::TOTP_ON => "Two-factor sign-in turned on",
        kind::TOTP_OFF => "Two-factor sign-in turned off",
        kind::TOTP_REMOVAL_ASKED => "Support was asked to turn off two-factor sign-in",
        kind::TOTP_REMOVAL_STOPPED => "Two-factor sign-in stays on",
        kind::RECOVERY_CODE_USED => "Recovery code used",
        kind::RECOVERY_CODES_MADE => "New recovery codes made",
        kind::EXPORT_MADE => "Data exported",
        kind::CLOSING => "Account closed",
        kind::REOPENED => "Account opened again",
        other => {
            let mut text = other.replace('_', " ");
            if let Some(first) = text.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            return text;
        }
    };
    words.to_owned()
}

/// Writes an event in the transaction that causes it. `detail` holds ids, amounts and words, never a secret or an address.
pub(crate) fn event(
    tx: &Tx,
    user: UserId,
    kind: &str,
    net: Option<&Network>,
    detail: &Value,
) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO security_events (user_id, at, kind, ip, country, user_agent, detail)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute((
        user,
        tx.now(),
        kind,
        net.map(|net| net.ip.to_string()),
        net.and_then(|net| net.country),
        net.map(|net| net.user_agent.as_str()),
        detail.to_string(),
    ))?;
    Ok(())
}

/// `Indonesia, 203.0.113.7`: where something came from, for mails.
pub(crate) fn place(net: &Network) -> String {
    match net.country {
        Some(country) => format!("{}, {}", countries::name(country), net.ip),
        None => net.ip.to_string(),
    }
}

/// One line on the page "Account".
#[derive(Clone, Debug)]
pub struct SecurityEvent {
    pub at: Ms,
    pub kind: String,
    pub words: String,
    pub ip: Option<String>,
    pub country: Option<Country>,
    pub browser: String,
}

impl Accounts {
    /// The newest events of an account.
    pub async fn security_events(&self, customer: &Customer, most: u32) -> Result<Vec<SecurityEvent>, StoreError> {
        let user = customer.user;
        self.store.read(move |c| newest(c, user, most.min(200))).await
    }
}

fn newest(c: &Conn, user: UserId, most: u32) -> Result<Vec<SecurityEvent>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT at, kind, ip, country, user_agent FROM security_events WHERE user_id = ?1 ORDER BY at DESC, id DESC LIMIT ?2",
    )?;
    let read = |r: &rusqlite::Row<'_>| {
        let kind: String = r.get(1)?;
        let agent: Option<String> = r.get(4)?;
        Ok(SecurityEvent {
            at: r.get(0)?,
            words: words(&kind),
            kind,
            ip: r.get(2)?,
            country: r.get(3)?,
            browser: browser::name(&agent.unwrap_or_default()),
        })
    };
    let events = statement.query_map((user, most), read)?.collect::<Result<_, _>>()?;
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_events_are_still_readable() {
        assert_eq!(words("signed_in"), "Signed in");
        assert_eq!(words("key_cap_raised"), "Key cap raised");
        assert_eq!(words(""), "");
    }
}
