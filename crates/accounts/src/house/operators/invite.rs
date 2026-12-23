//! From an invitation to the first session: password, second factor, recovery codes. Nothing else works in between.

use std::time::Duration;

use blance_common::{Ms, OperatorId, Secret, random_base62};
use blance_store::names::OperatorState;
use blance_store::{Conn, StoreError, places};
use blance_vault::{Domain, Purpose};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::act::Told;
use super::sign_in::{SignedIn, Ticket, open_session};
use super::{By, OpsPeer, session, totp};
use crate::house::OpsError;
use crate::{Accounts, Actor, Entry, Operator, Role, audit};

/// An invitation works once and this long.
const LIFE: Duration = Duration::from_secs(30 * 60);

/// A link that was just made. Show it once; nobody can read it again.
#[derive(Clone, Debug)]
pub struct Invitation {
    pub name: String,
    pub link: Secret<String>,
    pub expires_at: Ms,
}

/// The person an open invitation is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub name: String,
    pub role: Role,
}

/// The second factor to be set up.
#[derive(Clone, Debug)]
pub struct NewSecond {
    /// To type by hand.
    pub secret: Secret<String>,
    /// `otpauth://totp/…`: the content of the QR code.
    pub address: Secret<String>,
}

impl Accounts {
    /// Invites an operator, or invites one again who did not finish or was switched off. Owners need a fresh code; the
    /// first owner comes from the host: `blance-server operator invite <name> --role owner`.
    pub async fn invite_operator(&self, by: By, name: String, role: Role) -> Result<Invitation, OpsError> {
        let ops = self.house.config.ops.clone();
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let name = operator_name(&name)?;
            acting.stepped()?;
            let sql = "SELECT id, state FROM operators WHERE name = ?1";
            let known: Option<(OperatorId, OperatorState)> =
                tx.prepare_cached(sql)?.query_row([&name], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let (token, expires_at) = (random_base62(43), tx.now().plus(LIFE));
            let hash = tx.vault().mac(Domain::OneTimeCode, invite_text(&token).as_bytes());
            match known {
                Some((_, OperatorState::Active)) => {
                    return Err(OpsError::wrong("name", "There is an operator with this name already."));
                }
                Some((row, _)) => {
                    // Whoever used the earlier link may be a stranger: everything they have begun ends here.
                    session::end_all(tx, row, None, "invited_again")?;
                    totp::remove(tx, row)?;
                    tx.prepare_cached(
                        "UPDATE operators SET role = ?2, state = 'invited', password_enc = NULL, invite_hash = ?3,
                                invite_expires_at = ?4 WHERE id = ?1",
                    )?
                    .execute((row, role.as_str(), hash, expires_at))?;
                }
                None => {
                    tx.prepare_cached(
                        "INSERT INTO operators (name, role, state, invite_hash, invite_expires_at, created_at)
                         VALUES (?1, ?2, 'invited', ?3, ?4, ?5)",
                    )?
                    .execute((&name, role.as_str(), hash, expires_at, tx.now()))?;
                }
            }
            acting.log(tx, "operator.invited", ("operator", &name), Told::new(json!({"role": role.as_str()})))?;
            let link = Secret::new(ops.at(&format!("/invite?t={token}")));
            Ok(Invitation { name, link, expires_at })
        })
        .await
    }

    /// Whom an invitation is for. `None`: it was used, is too old, or never existed. Looking does not use it up.
    pub async fn open_invite(&self, token: &str) -> Result<Option<Invite>, OpsError> {
        let token = Secret::new(token.to_owned());
        self.store().read(move |c| Ok(invited(c, token.expose())?.map(|(_, invite)| invite))).await
    }

    /// Sets the password and uses the invitation up. The answer opens only the page that sets up the second factor.
    /// `keep_login`: from now on this operator can only come with the login of the private network that they have now.
    pub async fn accept_invite(
        &self,
        token: &str,
        password: Secret<String>,
        peer: &OpsPeer,
        keep_login: bool,
    ) -> Result<Ticket, OpsError> {
        let token = Secret::new(token.to_owned());
        let Some(invite) = self.open_invite(token.expose()).await? else { return Err(OpsError::SignedOut) };
        check_password(&password, &invite.name)?;
        let hashed = self.house.hashing.hash(password).await?;
        let login = peer.login.clone().filter(|_| keep_login);
        self.store()
            .write(move |tx| {
                let (row, _) = invited(tx, token.expose())?.ok_or(OpsError::SignedOut)?;
                let sealed = tx.seal(Purpose::Customer, &places::operator_password(row), hashed.expose().as_bytes())?;
                tx.prepare_cached(
                    "UPDATE operators SET password_enc = ?2, invite_hash = NULL, invite_expires_at = NULL,
                            tailnet_login = ?3 WHERE id = ?1",
                )?
                .execute((row, sealed, login))?;
                Ok(Ticket::make(tx, row, LIFE)?)
            })
            .await
    }

    /// What the page "Set up your second factor" shows. The same until it is confirmed.
    pub async fn second_factor(&self, ticket: &Ticket) -> Result<NewSecond, OpsError> {
        let ticket = ticket.clone();
        self.store()
            .write(move |tx| {
                let row = ticket.operator(tx)?.ok_or(OpsError::SignedOut)?;
                let name: String =
                    tx.prepare_cached("SELECT name FROM operators WHERE id = ?1")?.query_row([row], |r| r.get(0))?;
                let secret = totp::begin(tx, row).map_err(|_| OpsError::SignedOut)?;
                let issuer = format!("{} operators", tx.settings().brand.name);
                let mut address = blance_url("otpauth://totp/")?;
                address.set_path(&format!("/{issuer}:{name}"));
                address.query_pairs_mut().append_pair("secret", secret.expose()).append_pair("issuer", &issuer);
                Ok(NewSecond { secret, address: Secret::new(address.to_string().replace('+', "%20")) })
            })
            .await
    }

    /// The first right code finishes everything: the operator is active and signed in. The recovery codes are shown once.
    pub async fn confirm_second_factor(
        &self,
        ticket: &Ticket,
        code: &str,
        peer: &OpsPeer,
    ) -> Result<(SignedIn, Vec<Secret<String>>), OpsError> {
        let (ticket, code, peer) = (ticket.clone(), Secret::new(code.to_owned()), peer.clone());
        self.store()
            .write(move |tx| {
                let Some(row) = ticket.operator(tx)? else { return Ok(Err(OpsError::SignedOut)) };
                if !totp::confirm(tx, row, code.expose())? {
                    ticket.count_wrong(tx)?;
                    return Ok(Err(OpsError::WrongCode));
                }
                let codes = totp::new_recovery(tx, row)?;
                tx.prepare_cached("UPDATE operators SET state = 'active' WHERE id = ?1 AND state = 'invited'")?
                    .execute([row])?;
                let operator = Operator::load(tx, row)?.ok_or(StoreError::NotFound("the operator"))?;
                ticket.forget(tx)?;
                let (visit, signed_in) = open_session(tx, operator, &peer)?;
                let name = visit.operator.name.clone();
                audit(tx, &Entry::new(Actor::Operator(&visit), "operator.second_factor_set", ("operator", &name)))?;
                Ok(Ok((signed_in, codes)))
            })
            .await
            .unwrap_or_else(|error: StoreError| Err(error.into()))
    }
}

fn blance_url(text: &str) -> Result<url::Url, OpsError> {
    url::Url::parse(text).map_err(|error| StoreError::Io(error.to_string()).into())
}

fn invite_text(token: &str) -> String {
    format!("invite|{token}")
}

fn invited(c: &Conn, token: &str) -> Result<Option<(OperatorId, Invite)>, OpsError> {
    let sql = "SELECT id, name, role FROM operators
               WHERE invite_hash = ?1 AND state = 'invited' AND invite_expires_at > ?2";
    for hash in c.vault().macs(Domain::OneTimeCode, invite_text(token).as_bytes()) {
        let read = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?));
        if let Some((row, name, role)) = c.prepare_cached(sql)?.query_row((hash, c.now()), read).optional()? {
            let role = Role::parse(&role).ok_or_else(|| StoreError::Unreadable("operators.role".to_owned()))?;
            return Ok(Some((row, Invite { name, role })));
        }
    }
    Ok(None)
}

/// Names stand in the ledger and in the log, so they are short and plain.
fn operator_name(text: &str) -> Result<String, OpsError> {
    let name = text.trim().to_lowercase();
    let is_plain =
        name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'));
    if (2..=40).contains(&name.len()) && is_plain {
        return Ok(name);
    }
    Err(OpsError::wrong("name", "Use 2 to 40 small letters, digits, dots, - or _."))
}

/// 15 to 128 characters (accounts.md 7.1): longer than for customers, because this account opens all others.
pub(super) fn check_password(password: &Secret<String>, name: &str) -> Result<(), OpsError> {
    let text = password.expose();
    let wrong = |says| Err(OpsError::wrong("password", says));
    if text.chars().count() < 15 {
        return wrong("Use at least 15 characters.");
    }
    if text.chars().count() > 128 || text.len() > 1_024 {
        return wrong("Use at most 128 characters.");
    }
    let small = text.to_lowercase();
    let without_name = small.replace(&name.to_lowercase(), "");
    let kinds: std::collections::BTreeSet<char> = small.chars().collect();
    if without_name.chars().count() < 8 || kinds.len() < 5 {
        return wrong("This password is too easy to guess. Use several words that do not belong together.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_and_plain() {
        assert_eq!(operator_name(" Rina ").unwrap(), "rina");
        for wrong in ["", "a", "rina dewi", "ri\nna", "ünal", &"x".repeat(41)] {
            assert!(operator_name(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn an_operators_password_has_at_least_15_characters_and_is_not_the_name() {
        let says = |text: &str| check_password(&Secret::new(text.to_owned()), "rina").map_err(|e| e.to_string());
        assert_eq!(says("fourteen chars").unwrap_err(), "Use at least 15 characters.");
        assert!(says(&"x1y2".repeat(33)).unwrap_err().contains("at most 128"));
        assert!(says("rinarinarinarina").is_err() && says("aaaaaaaaaaaaaaaa").is_err());
        assert_eq!(says("tembok hijau kereta malam"), Ok(()));
    }
}
