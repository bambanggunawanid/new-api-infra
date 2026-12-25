//! Security events: what happened to an account, for its owner and for support. Kept 90 days.

use blance_common::{Country, Ms, Network, UserId};
use blance_store::{Conn, StoreError, Tx};
use serde_json::Value;

use super::browser;
use crate::countries;
use crate::{Accounts, Customer};

macro_rules! kinds {
    ($($name:ident = $kind:literal, $words:literal)*) => {
        /// `security_events.kind`
        pub(crate) mod kind {
            $(pub(crate) const $name: &str = $kind;)*
        }

        const WORDS: &[(&str, &str)] = &[$((kind::$name, $words)),*];
    };
}

kinds! {
    SIGNED_UP = "signed_up", "Account created"
    SIGNED_IN = "signed_in", "Signed in"
    SIGN_IN_ATTACK = "sign_in_attack", "Many wrong passwords"
    WRONG_CODES = "wrong_codes", "Right password, wrong codes"
    SESSION_REUSED = "session_reused", "A copied session was ended"
    SESSIONS_ENDED = "sessions_ended", "Other sessions signed out"
    PASSWORD_CHANGED = "password_changed", "Password changed"
    PASSWORD_RESET = "password_reset", "New password by a link"
    EMAIL_CHANGED = "email_changed", "E-mail address changed"
    EMAIL_RESTORED = "email_restored", "Old e-mail address restored"
    TOTP_ON = "totp_on", "Two-factor sign-in turned on"
    TOTP_OFF = "totp_off", "Two-factor sign-in turned off"
    TOTP_REMOVAL_ASKED = "totp_removal_asked", "Support was asked to turn off two-factor sign-in"
    TOTP_REMOVAL_STOPPED = "totp_removal_stopped", "Two-factor sign-in stays on"
    RECOVERY_CODE_USED = "recovery_code_used", "Recovery code used"
    RECOVERY_CODES_MADE = "recovery_codes_made", "New recovery codes made"
    EXPORT_MADE = "export_made", "Data exported"
    CLOSING = "account_closing", "Account closed"
    REOPENED = "account_reopened", "Account opened again"
    KEY_MADE = "key_made", "Key created"
    KEY_WIDER = "key_wider", "More allowed for a key"
    KEY_PAUSED = "key_paused", "Key paused"
    KEY_DELETED = "key_deleted", "Key deleted"
    KEY_REVEALED = "key_revealed", "Key shown"
    KEY_BLOCKED = "key_blocked", "Key stopped by our team"
    KEY_UNUSUAL = "key_unusual", "Unusual use of a key"
    DEVICE_ADDED = "device_added", "Program signed in"
    DEVICE_REMOVED = "device_removed", "Program signed out"
    PROGRAM_ENDS_SOON = "program_ends_soon", "A program or token ends soon"
    TOKEN_MADE = "token_made", "Token created"
    TOKEN_REMOVED = "token_removed", "Token ended"
    TELEGRAM_LINKED = "telegram_linked", "Telegram connected"
    TELEGRAM_REMOVED = "telegram_removed", "Telegram disconnected"
}

/// What a person reads. A kind of a newer server is shown with its own words.
pub fn words(kind: &str) -> String {
    if let Some((_, words)) = WORDS.iter().find(|(known, _)| *known == kind) {
        return (*words).to_owned();
    }
    let mut text = kind.replace('_', " ");
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

/// The same with the name of the key, the program or the token: "Program rina-laptop signed in".
fn words_about(kind: &str, name: &str) -> String {
    let words = words(kind);
    if let Some((first, rest)) = words.split_once(' ').filter(|(first, _)| ["Key", "Program", "Token"].contains(first))
    {
        return format!("{first} {name} {rest}");
    }
    match words.strip_suffix("a key") {
        Some(start) => format!("{start}the key {name}"),
        None => words,
    }
}

/// Writes an event in the transaction that causes it. `net` is where the person was; `None` for operators and jobs. `detail` holds ids, amounts and words, never a secret or an address.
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
        net.map(|net| net.user_agent.as_str()).filter(|text| !text.is_empty()),
        detail.to_string(),
    ))?;
    Ok(())
}

/// `Indonesia, 203.0.113.7`: where something came from, for mails.
pub(crate) fn place(ip: impl std::fmt::Display, country: Option<Country>) -> String {
    match country {
        Some(country) => format!("{}, {ip}", countries::name(country)),
        None => ip.to_string(),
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
    /// The program that did it, when no browser was there.
    pub by: Option<String>,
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
        "SELECT at, kind, ip, country, user_agent, coalesce(detail ->> 'name', detail ->> 'key_name'), detail ->> 'by'
         FROM security_events WHERE user_id = ?1 ORDER BY at DESC, id DESC LIMIT ?2",
    )?;
    let read = |r: &rusqlite::Row<'_>| {
        let kind: String = r.get(1)?;
        let (agent, name): (Option<String>, Option<String>) = (r.get(4)?, r.get(5)?);
        Ok(SecurityEvent {
            at: r.get(0)?,
            words: name.filter(|name| !name.is_empty()).map_or_else(|| words(&kind), |name| words_about(&kind, &name)),
            kind,
            ip: r.get(2)?,
            country: r.get(3)?,
            browser: browser::name(&agent.unwrap_or_default()),
            by: r.get(6)?,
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
        assert_eq!((words("signed_in"), words("key_made")), ("Signed in".to_owned(), "Key created".to_owned()));
        assert_eq!(words("key_cap_raised"), "Key cap raised");
        assert_eq!(words(""), "");
    }

    #[test]
    fn an_event_names_what_it_is_about() {
        assert_eq!(words_about("device_added", "rina-laptop"), "Program rina-laptop signed in");
        assert_eq!(words_about("key_wider", "my-app"), "More allowed for the key my-app");
        assert_eq!(words_about("signed_in", "x"), "Signed in");
    }
}
