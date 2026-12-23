//! From an invitation to the first session: password, second factor, recovery codes. Nothing else works in between.

use std::time::Duration;

use blance_common::{Ms, OperatorId, Secret};
use blance_store::names::{OperatorState, Subject};
use blance_store::{Conn, StoreError, places};
use blance_vault::Purpose;
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::act::Told;
use super::sign_in::{SignedIn, Ticket, open_session};
use super::{By, OpsPeer, session};
use crate::house::OpsError;
use crate::people::hashing::Line;
use crate::people::lookup::For;
use crate::people::{CodeSetup, FactorError, RecoveryCodes, factor, stranger};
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

impl Accounts {
    /// Invites an operator, or invites one again who did not finish or was switched off. Owners need a fresh code; the
    /// first owner comes from the host: `blance-server operator invite <name> --role owner`.
    pub async fn invite_operator(&self, by: By, name: String, role: Role) -> Result<Invitation, OpsError> {
        let ops = self.config.ops.clone();
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let name = operator_name(&name)?;
            acting.stepped()?;
            let sql = "SELECT id, state FROM operators WHERE name = ?1";
            let known: Option<(OperatorId, OperatorState)> =
                tx.prepare_cached(sql)?.query_row([&name], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let (token, expires_at) = (stranger::new_secret(), tx.now().plus(LIFE));
            let hash = For::Invite.hash(tx, &token);
            match known {
                Some((_, OperatorState::Active)) => {
                    return Err(OpsError::wrong("name", "There is an operator with this name already."));
                }
                Some((row, _)) => {
                    // Whoever used the earlier link may be a stranger: everything they have begun ends here.
                    session::end_all(tx, row, None, "invited_again")?;
                    factor::remove(tx, Subject::Operator, row.0)?;
                    tx.prepare_cached(
                        "UPDATE operators SET role = ?2, state = 'invited', password_enc = NULL, invite_hash = ?3,
                                invite_expires_at = ?4 WHERE id = ?1",
                    )?
                    .execute((row, role, hash, expires_at))?;
                }
                None => {
                    tx.prepare_cached(
                        "INSERT INTO operators (name, role, state, invite_hash, invite_expires_at, created_at)
                         VALUES (?1, ?2, 'invited', ?3, ?4, ?5)",
                    )?
                    .execute((&name, role, hash, expires_at, tx.now()))?;
                }
            }
            acting.log(tx, "operator.invited", ("operator", &name), Told::new(json!({"role": role})))?;
            let link = Secret::new(ops.at(&format!("/invite?t={}", token.expose())));
            Ok(Invitation { name, link, expires_at })
        })
        .await
    }

    /// Whom an invitation is for. `None`: it was used, is too old, or never existed. Looking does not use it up.
    pub async fn open_invite(&self, token: &str) -> Result<Option<Invite>, OpsError> {
        let token = Secret::new(token.to_owned());
        self.store().read(move |c| Ok(invited(c, &token)?.map(|(_, invite)| invite))).await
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
        let hashed = self.new_password(Line::Operators, &password, &invite.name, "").await?;
        let login = peer.login.clone().filter(|_| keep_login);
        self.store()
            .write(move |tx| {
                let (row, _) = invited(tx, &token)?.ok_or(OpsError::SignedOut)?;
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
    pub async fn second_factor(&self, ticket: &Ticket) -> Result<CodeSetup, OpsError> {
        let ticket = ticket.clone();
        self.store()
            .write(move |tx| {
                let row = ticket.operator(tx)?.ok_or(OpsError::SignedOut)?;
                let name: String =
                    tx.prepare_cached("SELECT name FROM operators WHERE id = ?1")?.query_row([row], |r| r.get(0))?;
                if factor::is_on(tx, Subject::Operator, row.0)? {
                    return Err(OpsError::SignedOut);
                }
                let secret = match factor::unfinished(tx, Subject::Operator, row.0)? {
                    Some(secret) => secret,
                    None => factor::begin(tx, Subject::Operator, row.0)?,
                };
                Ok(CodeSetup::new(&secret, &format!("{} operators", tx.settings().brand.name), &name))
            })
            .await
    }

    /// The first right code finishes everything: the operator is active and signed in. The recovery codes are shown once.
    pub async fn confirm_second_factor(
        &self,
        ticket: &Ticket,
        code: &str,
        peer: &OpsPeer,
    ) -> Result<(SignedIn, RecoveryCodes), OpsError> {
        let (ticket, code, peer) = (ticket.clone(), Secret::new(code.to_owned()), peer.clone());
        self.store()
            .write(move |tx| {
                let Some(row) = ticket.operator(tx)? else { return Ok(Err(OpsError::SignedOut)) };
                let codes = match factor::finish(tx, Subject::Operator, row.0, code.expose()) {
                    Ok(codes) => codes,
                    Err(FactorError::Store(error)) => return Err(error),
                    Err(_) => {
                        ticket.count_wrong(tx)?;
                        return Ok(Err(OpsError::WrongCode));
                    }
                };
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

fn invited(c: &Conn, token: &Secret<String>) -> Result<Option<(OperatorId, Invite)>, OpsError> {
    let sql = "SELECT id, name, role FROM operators
               WHERE invite_hash = ?1 AND state = 'invited' AND invite_expires_at > ?2";
    let mut statement = c.prepare_cached(sql)?;
    let found: Option<(OperatorId, String, Role)> = For::Invite.find(c, token, |hash| {
        Ok(statement.query_row((hash, c.now()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?)
    })?;
    Ok(found.map(|(row, name, role)| (row, Invite { name, role })))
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
}
